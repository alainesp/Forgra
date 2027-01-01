use super::*;

#[test]
fn queue_finished_warnings_surface_as_queue_notice_and_survive_projection_refresh() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_panel_warnings(&mut app);
    app.dismissed_warnings.insert(
        WarningSource::QueueNotice,
        "previously dismissed".to_owned(),
    );
    let warning = "Pushed commit abc1234, but failed to close GitHub issue owner/repo#42: boom";
    app.handle_tui_message(TuiMessage::QueueFinished {
        result: Ok(crate::queue::QueueDrainReport {
            processed: 1,
            blocked: None,
            busy: None,
            reworked_task_ids: Vec::new(),
            warnings: vec![warning.to_owned()],
        }),
    });

    assert_eq!(app.queue_notice_warning.as_deref(), Some(warning));
    assert!(
        !app.dismissed_warnings
            .contains_key(&WarningSource::QueueNotice)
    );
    assert_eq!(
        app.status_message.as_deref(),
        Some("queue drained with warnings")
    );
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, 140, 40);
        let text = buffer_to_text(&buffer);
        assert!(text.contains("failed to close GitHub issue"), "{text}");
    }

    // Survives both a synchronous lightweight refresh and a blocker-free QueueProjection publish.
    app.refresh_queue_lightweight();
    assert_eq!(app.queue_notice_warning.as_deref(), Some(warning));
    let generation = app
        .queue_projection
        .begin_refresh()
        .expect("queue projection generation");
    app.handle_tui_message(TuiMessage::Projection(
        super::super::messages::TuiProjectionMessage::Queue {
            generation,
            result: Ok(super::super::projections::QueueProjectionSnapshot::default()),
        },
    ));
    assert_eq!(app.queue_notice_warning.as_deref(), Some(warning));

    // Dismissing hides the notice without UI-thread I/O; a subsequent warning re-surfaces it.
    app.dismiss_warnings(&[super::super::shell::WarningIdentity {
        source: WarningSource::QueueNotice,
        message: warning.to_owned(),
        provider_check: None,
    }]);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, 140, 40);
        let text = buffer_to_text(&buffer);
        assert!(!text.contains("failed to close GitHub issue"), "{text}");
    }
    app.handle_tui_message(TuiMessage::QueueFinished {
        result: Ok(crate::queue::QueueDrainReport {
            processed: 1,
            blocked: None,
            busy: None,
            reworked_task_ids: Vec::new(),
            warnings: vec![warning.to_owned()],
        }),
    });
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, 140, 40);
        let text = buffer_to_text(&buffer);
        assert!(text.contains("failed to close GitHub issue"), "{text}");
    }
}

#[test]
fn clean_tui_owner_drop_does_not_write_synthetic_crash_report() {
    let (_temp, root) = temp_root();
    let first = TuiOwnerLock::acquire(&root, &root)
        .owner
        .expect("first owner");
    drop(first);

    let second = TuiOwnerLock::acquire(&root, &root)
        .owner
        .expect("second owner");
    let crashes = forgra_root(&root).join("crashes");

    assert!(
        !crashes.exists() || fs::read_dir(&crashes).unwrap().next().is_none(),
        "clean owner replacement should not create a synthetic crash report"
    );
    drop(second);
}

#[tokio::test]
async fn fix_interrupted_repair_is_reported_once_and_missing_source_copy_is_retried()
-> anyhow::Result<()> {
    let (_temp, root) = temp_git_root();
    let (source, _) = write_step_error_task(
        &root,
        "test",
        TaskStatus::Failed,
        &[("implement", Some("failed"))],
    );
    let store = ArtifactStore::open(&root, source)?;
    let m = store.read_metadata()?;
    let origin = crate::diagnostic::Origin::workflow(&m).unwrap();
    let attempt = crate::task_runner::fix::local_attempt(
        &root,
        WorkflowInput {
            user_prompt: "Fix".into(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        },
        &TaskOptions::for_diagnostic(origin),
        &anyhow::anyhow!("Explain unavailable"),
    )?
    .task_id;
    let ask = ArtifactStore::open(&root, attempt)?;
    crate::artifacts::write_json(ask.root().join("fix-source.json"), &(origin, m.updated_at))?;
    crate::artifacts::write_atomic_text(ask.root().join("fix-repair.md"), "saved evidence")?;
    let lock = ask.acquire_execution_lock()?;
    assert_eq!(origin.pending(&root)?, Some(attempt));
    assert_eq!(recover_running_tasks_on_startup(&root)?, 0);
    drop(lock);
    let mut finishes = Vec::new();
    assert_eq!(recover_startup_tasks(&root, &mut finishes, &[])?, 1);
    assert_eq!(finishes[0].task_id, attempt);
    assert_eq!(origin.pending(&root)?, None);
    let report = fs::read_to_string(ask.root().join(crate::task_runner::fix::REPORT))?;
    assert!(report.contains("interrupted") && report.contains("saved evidence"));
    assert!(report.contains("before choosing Resume."));
    assert!(!report.contains("Try Again"));
    let copy = store.root().join(format!("fix-{attempt}.md"));
    assert_eq!(fs::read_to_string(&copy)?, report);
    fs::remove_file(&copy)?;
    crate::task_runner::fix::finish(
        &root,
        attempt,
        origin,
        &root,
        &TaskControl::default(),
        |_| panic!("Unexpected retry"),
        &|_| panic!("Unexpected review"),
    )
    .await?;
    assert_eq!(fs::read_to_string(copy)?, report);
    assert_eq!(recover_running_tasks_on_startup(&root)?, 0);
    Ok(())
}

#[test]
fn fix_legacy_retry_hints_are_hidden_only_in_generated_positions() {
    use super::super::fix::hide_legacy_workflow_retry;

    let interrupted = "Fix was interrupted during repair or verification. The result is uncertain. No request was resent. Review the saved task and any pending approval before choosing Resume or Try Again.";
    let fallback = "Explain was unavailable. The root cause is uncertain. Review the recorded evidence before trying again.";
    for newline in ["\n", "\r\n"] {
        for (actions, expected_actions) in [
            (
                "Shift+F Try Again | Ask follow-up (read-only) | Esc Close",
                "Ask follow-up (read-only) | Esc Close",
            ),
            (
                "Shift+F Try Again | Ask follow-up | Esc Close",
                "Ask follow-up | Esc Close",
            ),
        ] {
            let evidence = format!(
                "## Failure and supporting evidence\n\n{actions}\n{interrupted}\n{fallback}\nTry Again"
            );
            let mut report = format!("{actions}\n\n# Fix investigation for task\n\n{evidence}\n\n## Likely cause and remaining blockers\n\n{fallback}").replace('\n', newline);
            hide_legacy_workflow_retry(&mut report);
            assert_eq!(report, format!("{expected_actions}\n\n# Fix investigation for task\n\n{evidence}\n\n## Likely cause and remaining blockers\n\nExplain was unavailable. The root cause is uncertain. Review the recorded evidence.").replace('\n', newline));
            let mut report = format!("# Fix investigation for task\n\n{interrupted}\n\n{evidence}")
                .replace('\n', newline);
            let expected = report.replacen("Resume or Try Again.", "Resume.", 1);
            hide_legacy_workflow_retry(&mut report);
            assert_eq!(report, expected);
        }
    }
}

#[test]
fn fix_failed_test_evidence_and_new_execution() {
    let (_temp, root) = temp_root();
    let (id, _) = write_step_error_task(
        &root,
        "tests",
        TaskStatus::Failed,
        &[("tests", Some("failed"))],
    );
    let store = ArtifactStore::open(&root, id).unwrap();
    let result = json!({
        "passed": false,
        "summary": "failed",
        "commands": [{
            "command": ["cargo","test","--token","private-value"],
            "success": false,
            "status_code": 101,
            "stderr": "compiler failed"
        }]
    });
    store.write_artifact("tests", &result, &json!({})).unwrap();
    let mut m = store.read_metadata().unwrap();
    let text = crate::diagnostic::evidence(&root, &m, None);
    assert!(
        text.contains("cargo") && text.contains("101") && text.contains("compiler failed"),
        "{text}"
    );
    assert!(!text.contains("private-value") && !text.contains("tests transcript"));
    let previous = crate::diagnostic::Origin::workflow(&m).unwrap();
    m.record_step_execution_start("tests", 2, OffsetDateTime::now_utc());
    assert_ne!(crate::diagnostic::Origin::workflow(&m), Some(previous));
    for status in [
        TaskStatus::Stopped,
        TaskStatus::WaitingForUser,
        TaskStatus::WaitingForDependencies,
        TaskStatus::Completed,
    ] {
        m.status = status;
        assert!(crate::diagnostic::Origin::workflow(&m).is_none());
    }
}

#[test]
fn explicit_empty_label_definitions_clear_defaults() {
    let config = parse_tui_config(r#"{"labels":[]}"#).unwrap();

    assert!(config.labels.is_empty());
}

#[test]
fn configured_role_harnesses_deduplicates_current_profiles() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "codex": { "harness": "codex" },
                "antigravity": { "harness": "antigravity" }
            },
            "roles": {
                "git": "antigravity",
                "plan": "codex",
                "implement": "antigravity"
            }
        }"#,
    );

    let (harnesses, warning) = configured_role_harnesses(&root);

    assert!(warning.is_none());
    assert_eq!(harnesses, [HarnessKind::Antigravity, HarnessKind::Codex]);
}

#[tokio::test]
async fn queued_launch_error_stops_queued_run_and_removes_manifest() {
    let (_temp, root) = temp_root();
    let run = queued_recent_task(&root, "workflow", OffsetDateTime::UNIX_EPOCH);
    let manifest =
        super::super::scheduler::TuiLaunchManifest::resume_workflow(TaskOptions::default());
    super::super::scheduler::write_tui_launch_manifest(&run.task_dir, &manifest).unwrap();

    let result = super::super::scheduler::execute_tui_launch_manifest(
        root.clone(),
        run.metadata.id,
        manifest,
        TaskControl::default(),
    )
    .await;

    assert!(result.is_err());
    let metadata: TaskMetadata = read_json(task_metadata_path(&run.task_dir)).unwrap();
    assert_eq!(metadata.status, TaskStatus::Stopped);
    assert!(!super::super::scheduler::tui_launch_manifest_path(&run.task_dir).exists());
}

#[test]
fn multibyte_hex_color_value_is_rejected_without_panicking() {
    // A six-byte but non-ASCII hex body (e.g. "€€") passes a naive byte-length
    // check yet cannot be sliced on `&hex[0..2]` without splitting a char
    // boundary. Guard against the regression by asserting a clean error here.
    let error = parse_config_color("#\u{20ac}\u{20ac}")
        .unwrap_err()
        .to_string();
    assert!(error.contains("RRGGBB"), "unexpected error: {error}");

    let (_temp, root) = temp_root();
    write_tui_config(&root, "{\"colors\":{\"accent\":\"#\u{20ac}\u{20ac}\"}}");
    let (config, warning) = load_tui_config(&root);
    assert_eq!(config, TuiConfig::invalid_config_fallback());
    assert!(warning.unwrap().contains("invalid color value"));
}

#[test]
fn model_picker_labels_preserve_values_and_check_presets_for_collisions() {
    let model = HarnessModel {
        value: "gpt-5.5".to_owned(),
        display: Some("GPT 5.5".to_owned()),
        is_default: false,
        context_window_tokens: None,
        input_modalities: None,
        efforts: vec![],
        default_effort: None,
        codex_fast: CodexFastCapability::Unknown,
        codex_ultrafast: CodexFastCapability::Unknown,
    };
    let entries = picker_entries_for_models(HarnessKind::Codex, vec![model.clone()], []);
    assert_eq!(
        entries,
        [PickerEntry {
            label: "5.5".to_owned(),
            value: "gpt-5.5".to_owned(),
        }]
    );
    let entries = picker_entries_for_models(
        HarnessKind::Codex,
        vec![model],
        ["GPT 5.5".into(), "gpt-6.3-astra".into(), "gpt-5.5".into()],
    );
    assert_eq!(
        entries.iter().map(|e| e.label.as_str()).collect::<Vec<_>>(),
        ["gpt-5.5", "GPT 5.5", "Astra 6.3"]
    );
    assert_eq!(matching_picker_entry("Astra 6.3", &entries), None);
    assert_eq!(matching_picker_entry("gpt-6.3-astra", &entries), Some(2));
}

#[test]
fn model_picker_reserves_automatic_for_clearing_the_override() {
    let entries = picker_entries_for_models(
        HarnessKind::Antigravity,
        vec![],
        ["Gemini 4 Automatic".into(), "Gemini 4 Neon".into()],
    );
    assert_eq!(
        entries
            .iter()
            .map(|entry| (entry.label.as_str(), entry.value.as_str()))
            .collect::<Vec<_>>(),
        [
            ("Automatic", ""),
            ("Gemini 4 Automatic", "Gemini 4 Automatic"),
            ("Neon", "Gemini 4 Neon"),
        ]
    );
}

#[test]
fn auto_open_axis_uses_normalized_capacity() {
    assert_eq!(
        auto_open_axis(Rect {
            x: 0,
            y: 0,
            width: 128,
            height: 16,
        }),
        PaneAxis::Horizontal
    );
    assert_eq!(
        auto_open_axis(Rect {
            x: 0,
            y: 0,
            width: 64,
            height: 40,
        }),
        PaneAxis::Vertical
    );
}

#[test]
fn tui_state_fault_before_persist_preserves_existing_file() {
    let (_temp, root) = temp_root();
    let path = tui_state_path(&root);
    let old_bytes = br#"{"side_panel_visible":true}"#;
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, old_bytes).unwrap();

    let _fault = set_before_persist_fault_hook({
        let path = path.clone();
        move |persist_path| {
            if persist_path == path.as_std_path() {
                anyhow::bail!("injected TUI state persist failure");
            }
            Ok(())
        }
    });

    let error = save_tui_state(
        &root,
        TuiState {
            side_panel_visible: Some(false),
            ..TuiState::default()
        },
    )
    .unwrap_err();
    let error = format!("{error:#}");

    assert!(
        error.contains("injected TUI state persist failure"),
        "{error}"
    );
    assert_eq!(fs::read(path).unwrap(), old_bytes.to_vec());
}

#[tokio::test]
async fn cancelled_codex_checkout_never_initializes_or_opens_logs() {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    let (_tmp, root) = temp_root();
    let owner = crate::codex_process_pool::CodexProcessPool::new()
        .acquire_owner(&root)
        .unwrap();
    let busy = owner.checkout().await.unwrap();
    for before in [true, false] {
        let mut chat = codex_session_stub("waiting");
        chat.cwd = root.clone();
        chat.state_dir = root.clone();
        chat.markdown_log_path = root.join("waiting.md");
        chat.jsonl_log_path = root.join("waiting.jsonl");
        chat.codex_process_owner = Some(owner.clone());
        chat.queued_turns.push_back(codex_launch_options("never"));
        let launch = prepare_next_queued_codex_session_turn(1, &mut chat).unwrap();
        let cancel = launch.cancellation_token.clone();
        let (tx, _rx) = mpsc::unbounded_channel();
        let turn = super::super::codex_session::run_codex_session_turn(launch, tx);
        tokio::pin!(turn);
        if !before {
            tokio::select! {
                biased;
                _ = &mut turn => panic!("checkout should be blocked"),
                _ = tokio::task::yield_now() => {}
            }
        }
        cancel.cancel();
        let result = tokio::time::timeout(Duration::from_secs(1), turn)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(result, CodexSessionEvent::Stopped));
    }
    drop(busy);
    for file in ["requests.jsonl", "waiting.md", "waiting.jsonl"] {
        assert!(!root.join(file).exists());
    }
}
