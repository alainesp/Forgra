use super::*;

#[test]
fn running_command_cache_tracks_frames_and_stabilizes_when_terminal() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.set_side_panel_visible(false);
    let (task_key, _tab_id) = seed_active_task_tab(&mut app, "test");
    app.handle_task_event(
        task_key,
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                step_id: "implement".to_owned(),
                event: TranscriptEvent::tool_output(
                    Some("item/commandExecution/outputDelta".to_owned()),
                    Some("command".to_owned()),
                    "first\nsecond",
                )
                .with_item_id(Some("cmd-running".to_owned()))
                .with_command(Some("cargo test".to_owned())),
            },
        ),
    );

    let guarded_render = |app: &mut TuiApp| {
        let _guard = super::super::guarded_fs::forbid_io();
        render_to_text(app, 120, 20)
    };
    let text = guarded_render(&mut app);
    guarded_render(&mut app);
    assert!(text.contains("1 command"), "{text}");
    assert!(!text.contains("first"), "{text}");
    let running = active_task_semantic_cache_snapshot(&app, task_key);
    assert!(running.0.animation_frame.is_some());
    assert_eq!(running.0.icon_mode, app.icon_mode);

    let mut stale_frame_cache = app
        .active_tasks
        .get(&task_key)
        .and_then(|active| active.semantic_transcript.render_cache())
        .unwrap()
        .clone();
    stale_frame_cache.key.animation_frame = Some(usize::MAX);
    app.active_tasks
        .get_mut(&task_key)
        .unwrap()
        .semantic_transcript
        .update_render_cache(stale_frame_cache);
    guarded_render(&mut app);
    let next_frame = active_task_semantic_cache_snapshot(&app, task_key);
    assert_eq!(next_frame.1, running.1);
    assert_ne!(next_frame.0.animation_frame, Some(usize::MAX));

    app.handle_task_event(
        task_key,
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                step_id: "implement".to_owned(),
                event: TranscriptEvent::tool_output(
                    Some("item/completed".to_owned()),
                    Some("command".to_owned()),
                    "",
                )
                .with_item_id(Some("cmd-running".to_owned()))
                .with_command(Some("cargo test".to_owned()))
                .with_status(Some("exit 0".to_owned())),
            },
        ),
    );
    guarded_render(&mut app);
    let terminal = active_task_semantic_cache_snapshot(&app, task_key);
    assert_eq!(terminal.0.animation_frame, None);
    guarded_render(&mut app);
    let reused = active_task_semantic_cache_snapshot(&app, task_key);
    assert_eq!(reused.1, terminal.1);

    app.icon_mode = IconMode::Ascii;
    guarded_render(&mut app);
    let ascii = active_task_semantic_cache_snapshot(&app, task_key);
    assert_eq!(ascii.0.icon_mode, IconMode::Ascii);
    assert_eq!(ascii.1, reused.1 + 1);
}

#[test]
fn visible_codex_running_command_drives_animation_until_terminal() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Codex command animation");
    session.status = CodexSessionStatus::Idle;
    session.semantic_transcript.push(
        TranscriptEvent::tool_output(
            Some("item/commandExecution/outputDelta".to_owned()),
            Some("command".to_owned()),
            "live output",
        )
        .with_item_id(Some("cmd-visible".to_owned()))
        .with_command(Some("cargo test --all".to_owned())),
    );
    session.semantic_transcript_version = 1;
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));
    app.activate_tab_by_id(tab_id);

    let text = render_to_text(&mut app, 80, 18);
    assert!(text.contains("1 command"), "{text}");
    assert!(!text.contains("live output"), "{text}");
    assert!(app.has_visible_running_command_animation());
    let fold_hits = app
        .layout
        .main_content_hits
        .iter()
        .filter(|hit| {
            matches!(
                hit.kind,
                MainContentHitKind::TranscriptFold(FoldId::Group(0))
            )
        })
        .count();
    assert_eq!(fold_hits, 1);

    let session = app.codex_session_tab_mut_by_id(tab_id).unwrap();
    session.semantic_transcript.push(
        TranscriptEvent::tool_output(
            Some("item/completed".to_owned()),
            Some("command".to_owned()),
            "",
        )
        .with_item_id(Some("cmd-visible".to_owned()))
        .with_command(Some("cargo test --all".to_owned()))
        .with_status(Some("exit 0".to_owned())),
    );
    session.semantic_transcript_version += 1;
    render_to_text(&mut app, 80, 18);

    assert!(!app.has_visible_running_command_animation());
}

#[test]
fn footer_omits_missing_values() {
    let (_temp, root) = temp_root();
    write_tui_config(
        &root,
        r#"{"footer":{"fields":["model","harness","run_status"]}}"#,
    );
    let mut app = test_app(root);

    let text = render_to_text(&mut app, 80, 10);
    let footer = text.lines().nth(9).unwrap();

    assert_eq!(footer.trim(), "");
}

#[test]
fn footer_message_uses_priority_order() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);

    app.git_warning = Some("git warning".to_owned());
    assert_eq!(
        app.footer_message().unwrap(),
        ("git warning".to_owned(), FooterTone::Warning)
    );

    app.model_catalog_warning = Some("model warning".to_owned());
    app.model_catalog_local_warning = Some("model warning".to_owned());
    assert_eq!(
        app.footer_message().unwrap(),
        ("model warning".to_owned(), FooterTone::Warning)
    );

    app.config_warning = Some("config warning".to_owned());
    assert_eq!(
        app.footer_message().unwrap(),
        ("config warning".to_owned(), FooterTone::Warning)
    );

    app.status_message = Some("status message".to_owned());
    assert_eq!(
        app.footer_message().unwrap(),
        ("status message".to_owned(), FooterTone::Success)
    );

    app.error_message = Some("error message".to_owned());
    assert_eq!(
        app.footer_message().unwrap(),
        ("error message".to_owned(), FooterTone::Error)
    );
}

#[test]
fn footer_left_fields_truncate_before_right_fields() {
    let (_temp, root) = temp_root();
    write_tui_config(
        &root,
        r#"{"footer":{"fields":["workspace_path"],"right_fields":["harness_limits"]}}"#,
    );
    let mut app = test_app(root.clone());
    app.harness_limits = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: HarnessLimitStatus::Error {
            message: "boom".to_owned(),
        },
    }];

    let text = render_to_text(&mut app, 24, 10);
    let footer = text.lines().nth(9).unwrap();

    assert!(footer.ends_with("Codex unavailable"));
    assert!(!footer.contains(root.as_str()));
}

#[test]
fn footer_duplicate_left_and_right_fields_render_in_both_zones() {
    let (_temp, root) = temp_root();
    write_tui_config(
        &root,
        r#"{"footer":{"fields":["workspace"],"right_fields":["workspace"]}}"#,
    );
    let mut app = test_app(root.clone());
    let workspace = workspace_name(&root);

    let text = render_to_text(&mut app, 80, 10);
    let footer = text.lines().nth(9).unwrap();

    assert_eq!(footer.matches(&workspace).count(), 2);
    assert!(footer.ends_with(&workspace));
}

#[tokio::test(flavor = "current_thread")]
async fn redraw_recovery_defers_workflow_and_delivery_starts() {
    use super::super::scheduler::ActiveTaskPhase;
    let (_temp, root) = temp_root();
    let (mut app, tx, _) = test_app_with_channels(root.clone());
    let candidate = queued_recent_task(&root, "ask", OffsetDateTime::UNIX_EPOCH);
    write_resume_manifest(&candidate);
    app.recent_tasks = vec![candidate.clone()];
    let key = insert_scheduler_task(&mut app, &candidate, ActiveTaskPhase::Queued);
    app.queue_items = vec![test_queue_item("pending")];
    app.set_display_unavailable(true);
    app.try_start_queued_tasks(&tx);
    app.start_queue_worker_if_needed(&tx);
    assert_eq!(app.active_tasks[&key].phase, ActiveTaskPhase::Queued);
    assert!(!app.queue_worker_active);

    app.set_display_unavailable(false);
    app.try_start_queued_tasks(&tx);
    app.start_queue_worker_if_needed(&tx);
    assert_admission_pending(&app.active_tasks[&key]);
    assert!(app.queue_worker_active);
}

#[tokio::test(flavor = "current_thread")]
async fn redraw_recovery_stops_an_already_spawned_worker_before_its_first_claim() {
    let (_temp, root) = temp_git_root();
    let id = enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let store = QueueStore::new(root);
    app.start_queue_worker_if_needed(&tx);
    assert!(app.queue_worker_active);
    // This runtime won't poll the spawned worker until we yield below.
    app.set_display_unavailable(true);
    app.handle_tui_message(rx.recv().await.unwrap());
    assert!(!app.queue_worker_active);
    assert_ne!(app.status_message.as_deref(), Some("queue drained"));
    assert_eq!(
        store.read_item(id).unwrap().status,
        QueueItemStatus::Pending
    );

    app.set_display_unavailable(false);
    app.start_queue_worker_if_needed(&tx);
    assert!(app.queue_worker_active);
    app.handle_tui_message(rx.recv().await.unwrap());
    assert_eq!(
        store.read_item(id).unwrap().status,
        QueueItemStatus::Succeeded
    );
}

#[test]
fn doctor_status_footer_text_covers_pending_ok_missing_and_not_run() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);

    assert_eq!(
        app.footer_field(FooterField::DoctorStatus).unwrap(),
        ("doctor running".to_owned(), FooterTone::Warning)
    );

    app.doctor_pending = false;
    app.doctor_report = Some(doctor_report(true, true));
    assert_eq!(
        app.footer_field(FooterField::DoctorStatus).unwrap(),
        ("doctor ok".to_owned(), FooterTone::Success)
    );

    app.doctor_report = Some(doctor_report(false, false));
    assert_eq!(
        app.footer_field(FooterField::DoctorStatus).unwrap(),
        (
            "doctor missing 1 tools, 1 harnesses".to_owned(),
            FooterTone::Error
        )
    );

    let mut trust_report = doctor_report(true, true);
    trust_report
        .config_trust_warnings
        .push("untrusted Codex config".to_owned());
    app.doctor_report = Some(trust_report);
    assert_eq!(
        app.footer_field(FooterField::DoctorStatus).unwrap(),
        (
            "doctor warning 1 config trust".to_owned(),
            FooterTone::Warning
        )
    );

    app.doctor_report = None;
    assert_eq!(
        app.footer_field(FooterField::DoctorStatus).unwrap(),
        ("doctor not run".to_owned(), FooterTone::Muted)
    );
}

#[test]
fn workflow_graph_layout_compacts_transitive_edges_and_separates_branches() {
    let (_temp, root) = temp_root();
    let app = test_app(root);
    let layout = app.composer_workflow_graph_layout("preview", &workflow_render_test_graph());
    assert_eq!(
        layout.layout.edges,
        vec![
            WorkflowGraphEdge { from: 0, to: 1 },
            WorkflowGraphEdge { from: 1, to: 2 },
        ]
    );
    let layout = app.composer_workflow_graph_layout("preview", &workflow_branching_test_graph());
    let nodes = &layout.layout.nodes;
    assert_eq!(nodes[1].x, nodes[2].x);
    assert_ne!(nodes[1].y, nodes[2].y);
    assert!(nodes[0].x < nodes[1].x && nodes[1].x < nodes[3].x);
}

#[test]
fn auto_open_respects_max_and_layout_fallbacks() {
    let (_temp, root) = temp_root();
    write_tui_config(&root, r#"{"panes":{"max_auto_open":1}}"#);
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 140, 30);

    app.push_tab_auto_panel(MainTabKind::Core(MainView::Doctor));

    assert_eq!(app.pane_tree.leaf_count(), 1);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Doctor))
    ));

    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.push_tab_auto_panel(MainTabKind::Core(MainView::Doctor));
    assert_eq!(app.pane_tree.leaf_count(), 1);

    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.set_shared_composer_expanded(true);
    render_to_text(&mut app, 50, 18);
    app.push_tab_auto_panel(MainTabKind::Core(MainView::Doctor));
    assert_eq!(app.pane_tree.leaf_count(), 1);
}

#[test]
fn working_agent_sessions_schedule_animation_redraws() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.focus_pane = FocusPane::Main;
    app.terminal_focused = false;
    let now = Instant::now();

    assert!(!app.has_working_agent_session_animation());
    assert_eq!(app.next_animation_redraw_at(now), None);

    app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));

    assert!(app.has_working_agent_session_animation());
    assert!(app.next_animation_redraw_at(now).is_some());
}

#[test]
fn ascii_icon_mode_uses_ascii_fallbacks() {
    let (_temp, root) = temp_root();
    write_tui_config(&root, r#"{"icons":"ascii"}"#);
    fs::write(root.join("README.md"), "hello\n").unwrap();
    let mut app = test_app(root);
    app.set_side_panel_visible(true);

    let text = render_to_text(&mut app, 100, 20);

    assert!(text.contains("|E "));
    assert!(text.contains("[F] README.md"));
}

#[test]
fn muse_doctor_catalog_publication_and_resize_without_io() {
    let muse = HarnessKind::Muse;
    for doctor_first in [true, false] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root);
        app.open_core_tab(MainView::Doctor);
        app.set_side_panel_visible(false);
        app.model_catalog_pending = true;
        let mut report = onboarding_doctor_report(muse, false);
        report.harnesses[0].path = Some("fake-muse".into());
        let doctor = TuiMessage::DoctorFinished(report);
        let mut catalog = app.model_catalog.clone();
        let entry = catalog.harnesses.entry(muse).or_default();
        entry.models.push(HarnessModel::plain("ember"));
        entry.generation = Some(1);
        let partial = TuiMessage::CatalogPartial(catalog.clone(), vec![], None);
        assert!(doctor.effects().redraw && partial.effects().redraw);
        let render = |app: &mut TuiApp, width| {
            let _guard = super::super::guarded_fs::forbid_io();
            render_to_text(app, width, 45)
        };
        render(&mut app, 140);
        if doctor_first {
            app.handle_tui_message(doctor);
            let text = render(&mut app, 160);
            assert!(text.contains("MSP / no discovered models"), "{text}");
            app.handle_tui_message(partial);
        } else {
            app.handle_tui_message(partial);
            render(&mut app, 160);
            app.handle_tui_message(doctor);
        }
        assert!(app.model_catalog_pending);
        assert_eq!(
            app.footer_field(FooterField::DoctorStatus).unwrap().1,
            FooterTone::Success
        );
        let text = render(&mut app, 150);
        assert!(text.contains("MSP / cached models"), "{text}");
        assert!(!app.notifications.accepted.contains(&muse));
        let mut stale = catalog.clone();
        stale.harnesses.get_mut(&muse).unwrap().generation = Some(0);
        app.handle_tui_message(TuiMessage::CatalogPartial(stale.clone(), vec![muse], None));
        assert!(!app.fresh_catalogs.contains(&muse));
        app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::ModelCatalog(
            CatalogRefresh {
                muse: None,
                catalog: stale,
                fresh: vec![muse],
                warnings: vec!["Muse returned no models.".into()],
                outcomes: Vec::new(),
                local_warnings: Vec::new(),
            },
        )));
        assert!(!app.notifications.accepted.contains(&muse));
        assert!(!app.fresh_catalogs.contains(&muse));
        assert_eq!(app.model_catalog.harness(muse).generation, Some(1));
        assert!(app.model_catalog_warning.is_some());
        app.model_catalog_pending = true;
        app.handle_tui_message(TuiMessage::CatalogPartial(
            catalog.clone(),
            vec![muse],
            None,
        ));
        assert!(app.notifications.accepted.contains(&muse));
        app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::ModelCatalog(
            CatalogRefresh {
                muse: None,
                catalog,
                fresh: vec![muse],
                warnings: vec![],
                outcomes: Vec::new(),
                local_warnings: Vec::new(),
            },
        )));
        assert!(!app.model_catalog_pending && app.model_catalog_warning.is_none());
        assert_eq!(app.notifications.accepted.len(), 1);
        let text = render(&mut app, 160);
        assert!(text.contains("MSP / fresh models"), "{text}");
        assert!(text.contains("authentication and repository trust unconfirmed"));
        assert!(!text.contains("ACP unverified"));
    }
}

#[test]
fn muse_warning_does_not_mark_opencode_discovery_failed() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let kind = HarnessKind::OpenCode;
    app.model_catalog
        .harnesses
        .entry(kind)
        .or_default()
        .opencode_agents = vec!["build".into()];
    app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::ModelCatalog(
        CatalogRefresh {
            muse: None,
            catalog: app.model_catalog.clone(),
            fresh: vec![kind],
            warnings: vec!["Muse returned no models. Showing cached models.".into()],
            outcomes: Vec::new(),
            local_warnings: Vec::new(),
        },
    )));
    app.pick_agent();
    assert!(matches!(
        app.opencode_view,
        Some(super::super::opencode::View::Agent(_, _, _, ref status)) if status == "Fresh"
    ));
}
