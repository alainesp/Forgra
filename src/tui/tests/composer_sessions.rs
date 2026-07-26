use super::*;

#[test]
fn composer_mode_metadata_round_trips_in_popover_order() {
    let modes = ComposerMode::all().collect::<Vec<_>>();
    assert_eq!(
        modes,
        vec![ComposerMode::Workflow, ComposerMode::Interactive]
    );
    for (mode, id, label) in [
        (ComposerMode::Workflow, "workflow", "Workflow"),
        (ComposerMode::Interactive, "interactive", "Interactive"),
    ] {
        assert_eq!(ComposerMode::from_id(id), Some(mode));
        assert_eq!(mode.id(), id);
        assert_eq!(mode.label(), label);
    }
    assert_eq!(ComposerMode::from_id("missing"), None);
}

#[test]
fn composer_focus_cycles_by_mode_order() {
    assert_eq!(
        next_composer_focus_for_mode(ComposerFocus::Target, ComposerMode::Interactive),
        ComposerFocus::Preset
    );
    assert_eq!(
        next_composer_focus_for_mode(ComposerFocus::Preset, ComposerMode::Interactive),
        ComposerFocus::Model
    );
    assert_eq!(
        previous_composer_focus_for_mode(ComposerFocus::Prompt, ComposerMode::Interactive),
        ComposerFocus::Effort
    );
    assert_eq!(
        next_composer_focus_for_mode(ComposerFocus::Target, ComposerMode::Workflow),
        ComposerFocus::Prompt
    );
    assert_eq!(
        previous_composer_focus_for_mode(ComposerFocus::Prompt, ComposerMode::Workflow),
        ComposerFocus::Target
    );
    assert_eq!(
        next_composer_focus_for_mode(ComposerFocus::Model, ComposerMode::Workflow),
        ComposerFocus::Prompt
    );
    assert_eq!(
        previous_composer_focus_for_mode(ComposerFocus::Effort, ComposerMode::Workflow),
        ComposerFocus::Target
    );
}

#[test]
fn interactive_harness_metadata_round_trips() {
    for (harness, kind, command) in [
        (InteractiveHarness::Codex, HarnessKind::Codex, "codex"),
        (InteractiveHarness::Claude, HarnessKind::Claude, "claude"),
        (
            InteractiveHarness::Antigravity,
            HarnessKind::Antigravity,
            "agy",
        ),
        (
            InteractiveHarness::OpenCode,
            HarnessKind::OpenCode,
            "opencode",
        ),
    ] {
        let id = kind.harness_id();
        assert_eq!(InteractiveHarness::from_id(id), Some(harness));
        assert_eq!(harness.id(), id);
        assert_eq!(harness.label(), kind.display_name());
        assert_eq!(harness.harness_kind(), kind);
        assert_eq!(harness.command(), command);
    }
    assert_eq!(
        InteractiveHarness::from_id("agy"),
        Some(InteractiveHarness::Antigravity)
    );
    assert_eq!(InteractiveHarness::from_id("missing"), None);

    for (preset, id, label) in [
        (InteractivePreset::Default, "default", "Default"),
        (InteractivePreset::Plan, "plan", "Plan"),
        (InteractivePreset::Review, "review", "Review"),
    ] {
        assert_eq!(InteractivePreset::from_id(id), Some(preset));
        assert_eq!(preset.id(), id);
        assert_eq!(preset.label(), label);
    }
    assert_eq!(InteractivePreset::from_id("missing"), None);
}

#[test]
fn duplicate_harness_limits_footer_fields_open_from_left_and_right_zones() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.footer_config.fields = vec![FooterField::HarnessLimits];
    app.footer_config.right_fields = vec![FooterField::HarnessLimits];
    app.harness_limits_pending = true;
    render_to_text(&mut app, 120, 12);
    let hits = app
        .layout
        .footer_field_hits
        .iter()
        .filter(|hit| hit.field == FooterField::HarnessLimits)
        .copied()
        .collect::<Vec<_>>();

    assert_eq!(hits.len(), 2);
    for hit in hits {
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ));
        assert_eq!(
            app.harness_limits_overlay.map(|overlay| overlay.anchor),
            Some(hit.area)
        );
    }
}

#[test]
fn reopening_existing_git_diff_preserves_scroll() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("long.txt"), "same-0\nsame-1\nsame-2\nold\n").unwrap();
    commit_all(&root, "add long");
    fs::write(root.join("long.txt"), "same-0\nsame-1\nsame-2\nnew\n").unwrap();
    let mut app = test_app(root);
    let entry = GitChangeEntry {
        path: "long.txt".to_owned(),
        old_path: None,
        status: GitFileStatus::Unstaged,
    };

    app.open_git_diff_tab(entry.clone());
    assert_eq!(active_git_diff_scroll(&app), Some(1));
    set_active_git_diff_scroll(&mut app, 3);
    app.open_git_diff_tab(entry);

    assert_eq!(active_git_diff_scroll(&app), Some(3));
}

#[test]
fn opening_many_git_diff_tabs_keeps_latest_visible_with_compact_labels() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();

    for index in 0..8 {
        let relative = format!("src/long/module_{index}/nested/changed_{index}.rs");
        let path = root.join(&relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, format!("changed {index}\n")).unwrap();
        app.open_git_diff_tab(GitChangeEntry {
            path: relative,
            old_path: None,
            status: GitFileStatus::Untracked,
        });
    }

    let active = app.active_tab_id().unwrap();
    render_to_buffer(&mut app, 64, 20);
    let titles = git_diff_tab_titles(&app);

    assert_eq!(titles.len(), 8);
    assert!(titles.iter().all(|title| !title.starts_with("Diff:")));
    assert!(titles.iter().any(|title| title == "changed_7.rs"));
    assert!(app.layout.tab_hits.iter().any(|hit| hit.id == active));
}

#[test]
fn command_palette_defaults_include_core_and_pane_commands() {
    let (_temp, root) = temp_root();
    fs::write(root.join("README.md"), "hello\n").unwrap();
    write_task(
        &root,
        "older",
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let app = test_app(root);

    let labels = app
        .palette_entries("")
        .into_iter()
        .map(|entry| entry.label)
        .collect::<Vec<_>>();

    assert_eq!(
        labels,
        [
            "Dashboard",
            "Archived Tasks",
            "Charts",
            "Queue",
            "Doctor",
            "Interactive",
            "Settings",
            "Split pane right",
            "Split pane down",
            "Focus pane left",
            "Focus pane right",
            "Focus pane up",
            "Focus pane down",
            "Close pane"
        ]
    );
}

#[test]
fn command_palette_displays_truncated_task_titles_but_matches_full_titles() {
    let (_temp, root) = temp_root();
    let recent_tail = "palette hidden recent tail";
    let recent = dashboard_recent_task(
        &root,
        &format!(
            "Implement a very long recent run title that exceeds sixty display columns {recent_tail}"
        ),
        TaskStatus::Completed,
    );
    let waiting_tail = "palette hidden checkpoint tail";
    let mut waiting_metadata = TaskMetadata::new(
        "waiting",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: format!(
                "Implement a very long checkpoint run title that exceeds sixty display columns {waiting_tail}"
            ),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    waiting_metadata.status = TaskStatus::WaitingForUser;
    waiting_metadata.steps = vec![StepTaskMetadata {
        id: "plan".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::WaitingForUser,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let waiting_store = ArtifactStore::create(&root, &waiting_metadata).unwrap();
    waiting_store
        .write_question(
            "plan",
            &serde_json::json!({
                "task_id": waiting_metadata.id,
                "step_id": "plan",
                "question": "Continue?",
                "presentation": {"kind": "plan_approval", "plan_step": "plan"},
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();
    let waiting = RecentTask {
        metadata: waiting_metadata,
        task_dir: waiting_store.root().to_path_buf(),
    };
    let mut app = test_app(root);
    app.recent_tasks = vec![recent, waiting];

    let recent_entry = app
        .palette_entries(recent_tail)
        .into_iter()
        .find(|entry| matches!(entry.kind, PaletteEntryKind::RecentTask(_)))
        .expect("recent run entry");
    assert!(recent_entry.label.starts_with("Task: "));
    assert!(recent_entry.label.contains('…'));
    assert!(!recent_entry.label.contains(recent_tail));

    let waiting_entry = app
        .palette_entries(waiting_tail)
        .into_iter()
        .find(|entry| matches!(entry.kind, PaletteEntryKind::PlanApproval { .. }))
        .expect("waiting checkpoint entry");
    assert!(waiting_entry.label.starts_with("Plan checkpoint: "));
    assert!(waiting_entry.label.contains('…'));
    assert!(!waiting_entry.label.contains(waiting_tail));

    seed_active_task_tab(&mut app, "active task");
    let active_waiting_entry = app
        .palette_entries(waiting_tail)
        .into_iter()
        .find(|entry| matches!(entry.kind, PaletteEntryKind::PlanApproval { .. }))
        .expect("waiting checkpoint entry");
    assert!(active_waiting_entry.label.starts_with("Plan: "));
    assert!(!active_waiting_entry.label.starts_with("Plan checkpoint: "));
}

#[test]
fn command_palette_matches_and_displays_task_labels() {
    let (_temp, root) = temp_root();
    let mut run = dashboard_recent_task(&root, "labeled run", TaskStatus::Completed);
    run.metadata.labels = vec!["review".to_owned(), "blocked".to_owned()];
    let mut app = test_app(root);
    app.recent_tasks = vec![run];

    let entry = app
        .palette_entries("#blocked")
        .into_iter()
        .find(|entry| matches!(entry.kind, PaletteEntryKind::RecentTask(_)))
        .expect("recent run matched by label");

    assert!(entry.label.contains("#review"));
    assert!(entry.label.contains("#blocked"));
}

#[test]
fn command_palette_routes_settings_and_interactive_picker() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let (app_tx, _) = mpsc::unbounded_channel();

    app.execute_palette_entry(
        PaletteEntry::new("Settings", PaletteEntryKind::Core(MainView::Settings)),
        &app_tx,
    );
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Settings))
    ));

    app.execute_palette_entry(
        PaletteEntry::new(
            "Archived Tasks",
            PaletteEntryKind::Core(MainView::ArchivedTasks),
        ),
        &app_tx,
    );
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::ArchivedTasks))
    ));

    app.execute_palette_entry(
        PaletteEntry::new("Charts", PaletteEntryKind::Core(MainView::Charts)),
        &app_tx,
    );
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Charts))
    ));

    app.execute_palette_entry(
        PaletteEntry::new("Interactive", PaletteEntryKind::Interactive),
        &app_tx,
    );
    assert!(app.interactive_picker.is_some());
}

#[test]
fn mouse_single_click_commits_command_palette_and_interactive_picker() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.command_palette = Some(CommandPalette {
        query: "settings".to_owned(),
        selected: 0,
    });
    render_to_text(&mut app, 120, 28);
    let settings = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::CommandPaletteEntry(0))
    });
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            settings.area.x,
            settings.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.command_palette.is_none());
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Settings))
    ));

    app.interactive_picker = Some(InteractiveHarnessPicker {
        harnesses: vec![AvailableInteractiveHarness {
            harness: InteractiveHarness::OpenCode,
            command_path: root.join("missing-opencode").into_std_path_buf(),
        }],
        selected: 0,
    });
    render_to_text(&mut app, 120, 28);
    let picker = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::InteractivePickerEntry(0))
    });
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            picker.area.x,
            picker.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.starts_with("opencode launch failed:"))
    );
}

#[test]
fn mouse_single_click_commits_composer_and_settings_popovers() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();

    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Mode;
    app.composer.popover = Some(ComposerPopover::Mode { selected: 0 });
    render_to_text(&mut app, 120, 28);
    let mode = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerModeEntry(1))
    });
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            mode.area.x,
            mode.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.mode, ComposerMode::Interactive);
    assert!(app.composer.popover.is_none());

    app.composer.prompt = "/ter".to_owned();
    app.composer.slash_completion = Some(SlashCommandCompletion { selected: 0 });
    render_to_text(&mut app, 120, 28);
    let slash = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerSlashCommand(0))
    });
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            slash.area.x,
            slash.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "/terminal ");
    assert!(app.composer.slash_completion.is_none());

    app.composer.prompt = "/opencode-p".to_owned();
    app.composer.slash_completion = Some(SlashCommandCompletion { selected: 0 });
    render_to_text(&mut app, 120, 28);
    let slash = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerSlashCommand(0))
    });
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            slash.area.x,
            slash.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.mode, ComposerMode::Interactive);
    assert_eq!(
        app.composer.interactive_harness,
        InteractiveHarness::OpenCode
    );
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Plan);
    assert_eq!(app.composer.prompt, "");
    assert!(app.composer.slash_completion.is_none());

    app.open_core_tab(MainView::Settings);
    app.settings.selected_row = 0;
    app.settings.selected_column = SettingsColumn::Harness;
    app.settings.popover = Some(SettingsPopover::Harness { selected: 0 });
    render_to_text(&mut app, 120, 28);
    let harness = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::SettingsHarnessEntry(1))
    });
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            harness.area.x,
            harness.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(forgra_config_path(&root)).unwrap()).unwrap();
    assert_eq!(value["harness_profiles"]["triage"]["harness"], "claude");
    assert!(app.settings.popover.is_none());
}

#[test]
fn outside_click_dismisses_picker_popovers_without_committing_typed_values() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();

    app.command_palette = Some(CommandPalette {
        query: "settings".to_owned(),
        selected: 0,
    });
    render_to_text(&mut app, 120, 28);
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), 0, 0),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.command_palette.is_none());
    assert!(!matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Settings))
    ));

    app.open_core_tab(MainView::Settings);
    app.settings.selected_row = 0;
    app.settings.selected_column = SettingsColumn::Model;
    app.settings.popover = Some(SettingsPopover::Model {
        value: "typed-settings-model".to_owned(),
        selected_entry: None,
    });
    render_to_text(&mut app, 120, 28);
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), 0, 0),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.settings.popover.is_none());
    assert!(fs::read_to_string(forgra_config_path(&root)).is_err());

    app.focus_pane = FocusPane::Composer;
    app.composer.mode = ComposerMode::Interactive;
    app.composer.focus = ComposerFocus::Model;
    app.composer.popover = Some(ComposerPopover::Model {
        value: "typed-composer-model".to_owned(),
        selected_preset: None,
    });
    render_to_text(&mut app, 120, 28);
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), 0, 0),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.composer.popover.is_none());
    assert!(
        app.composer
            .targets
            .get(&InteractiveHarness::Codex)
            .and_then(|target| target.model.as_deref())
            .is_none()
    );

    app.composer.prompt = "/t".to_owned();
    app.composer.slash_completion = Some(SlashCommandCompletion { selected: 0 });
    render_to_text(&mut app, 120, 28);
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), 0, 0),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "/t");
    assert!(app.composer.slash_completion.is_none());

    app.interactive_picker = Some(InteractiveHarnessPicker {
        harnesses: Vec::new(),
        selected: 0,
    });
    render_to_text(&mut app, 120, 28);
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), 0, 0),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.interactive_picker.is_none());
}

#[test]
fn command_palette_includes_changed_git_files() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "changed\n").unwrap();
    let app = test_app(root);

    let entries = app.palette_entries("");

    assert!(entries.iter().any(|entry| matches!(
        &entry.kind,
        PaletteEntryKind::GitChange(change)
            if change.path == "tracked.txt" && change.status == GitFileStatus::Unstaged
    )));
}

#[test]
fn composer_edits_prompt_and_tabs_between_chips() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();

    app.handle_key(
        KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "fi");
    assert_eq!(app.composer.focus, ComposerFocus::Mode);

    app.handle_key(
        KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.focus_pane, FocusPane::Main);
    app.handle_key(ctrl_key('i'), &app_tx, &log_tx).unwrap();
    assert_eq!(app.focus_pane, FocusPane::Composer);
}

#[test]
fn composer_prompt_accepts_modifier_bearing_printable_chars() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();

    for key in [
        KeyEvent::new(
            KeyCode::Char('@'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        ),
        KeyEvent::new(
            KeyCode::Char('{'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        ),
    ] {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    }

    assert_eq!(app.composer.prompt, "@{");
    assert!(app.command_palette.is_none());
}

#[test]
fn composer_prompt_treats_bare_r_as_text_not_refresh() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    write_tui_config(
        &root,
        r#"{"icons":"ascii","theme":"light","footer":{"fields":["workspace_path"]}}"#,
    );

    for ch in "amor".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }

    assert_eq!(app.composer.prompt, "amor");
    assert_eq!(app.icon_mode, IconMode::Unicode);
    assert_ne!(app.palette, ThemePalette::light());
}

#[tokio::test(flavor = "current_thread")]
async fn composer_paste_inserts_multiline_and_waits_for_plain_enter() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();

    let should_quit = handle_terminal_event(
        &mut app,
        &app_tx,
        &log_tx,
        Event::Paste("first\r\nsecond".to_owned()),
    )
    .unwrap();

    assert!(!should_quit);
    assert_eq!(app.composer.prompt, "first\nsecond");
    assert!(app.active_tasks.is_empty());
    assert!(app.command_palette.is_none());
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));
    assert!(
        !app.tabs
            .iter()
            .any(|tab| matches!(tab.kind, MainTabKind::File(_) | MainTabKind::GitDiff(_)))
    );
    let rendered = render_to_text(&mut app, 100, 20);
    assert!(rendered.contains("> first"));
    assert!(rendered.contains("second"));
    assert!(!rendered.contains("lines pasted"));

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.active_tasks.len(), 1);
    assert_eq!(app.composer.prompt, "");
    for active in app.active_tasks.values() {
        active.cancellation_token.cancel();
    }
}

#[tokio::test(flavor = "current_thread")]
async fn large_composer_paste_collapses_until_plain_enter_submits_full_prompt() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();
    let prompt = "first\nsecond\nthird";

    let should_quit = handle_terminal_event(
        &mut app,
        &app_tx,
        &log_tx,
        Event::Paste("first\r\nsecond\r\nthird\n".to_owned()),
    )
    .unwrap();

    assert!(!should_quit);
    assert_eq!(app.composer.prompt, format!("{prompt}\n"));
    assert_eq!(
        app.composer.collapsed_pastes,
        vec![CollapsedPasteBlock {
            start: 0,
            end: format!("{prompt}\n").len(),
            line_count: 3,
        }]
    );
    assert!(app.active_tasks.is_empty());

    let buffer = render_to_buffer(&mut app, 100, 20);
    let marker = text_position(&buffer, "[3 lines pasted]").expect("collapsed paste marker");
    assert_eq!(buffer[marker].fg, app.palette.accent);
    assert!(!buffer_to_text(&buffer).contains("second"));

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.active_tasks.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    let metadata = read_active_task_metadata(active);
    assert_eq!(
        metadata.input.as_ref().unwrap().user_prompt,
        format!("{prompt}\n")
    );
    assert_eq!(app.composer.prompt, "");
    active.cancellation_token.cancel();
}

#[tokio::test(flavor = "current_thread")]
async fn windows_vt_bracketed_paste_inserts_multiline_without_enter_submit() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();
    let mut converter = WindowsVtInputConverter::new();
    let mut should_quit = false;

    for event in converter.parse_bytes(b"\x1b[200~first\nsecond\x1b[201~", false) {
        should_quit |= handle_terminal_event(&mut app, &app_tx, &log_tx, event).unwrap();
    }

    assert!(!should_quit);
    assert_eq!(app.composer.prompt, "first\nsecond");
    assert!(app.active_tasks.is_empty());
    assert!(app.command_palette.is_none());
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.active_tasks.len(), 1);
    for active in app.active_tasks.values() {
        active.cancellation_token.cancel();
    }
}

#[test]
fn windows_vt_bracketed_paste_collapses_large_paste() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let (app_tx, log_tx) = test_channels();
    let mut converter = WindowsVtInputConverter::new();

    for event in converter.parse_bytes(b"\x1b[200~first\nsecond\nthird\x1b[201~", false) {
        handle_terminal_event(&mut app, &app_tx, &log_tx, event).unwrap();
    }

    assert_eq!(app.composer.prompt, "first\nsecond\nthird");
    assert_eq!(app.composer.collapsed_pastes.len(), 1);
    let rendered = render_to_text(&mut app, 100, 20);
    assert!(rendered.contains("[3 lines pasted]"));
    assert!(!rendered.contains("second"));
    assert!(app.active_tasks.is_empty());
}

#[test]
fn windows_vt_bracketed_paste_split_across_reads_stays_one_paste() {
    let mut converter = WindowsVtInputConverter::new();

    let mut emitted = converter.parse_bytes(b"\x1b[200~first\n", true);
    emitted.extend(converter.parse_bytes(b"second\x1b[201~", false));

    assert_eq!(
        emitted
            .iter()
            .filter_map(|event| match event {
                Event::Paste(text) => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>(),
        vec!["first\nsecond"]
    );
}

#[test]
fn windows_vt_sgr_mouse_coordinates_match_hit_test_coordinates() {
    let mut converter = WindowsVtInputConverter::new();

    let events = converter.parse_bytes(b"\x1b[<0;42;12M", false);

    assert_eq!(
        events,
        vec![Event::Mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            41,
            11,
        ))]
    );
}

#[tokio::test(flavor = "current_thread")]
async fn rapid_ordinary_key_paste_newlines_do_not_submit_per_line() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();
    let mut guard = ComposerPlainEnterPasteGuard::default();
    let now = Instant::now();

    for event in ordinary_text_key_events("one\ntwo\nthree") {
        for event in guard.push_event(&app, event, now) {
            handle_terminal_event(&mut app, &app_tx, &log_tx, event).unwrap();
        }
    }

    assert_eq!(app.composer.prompt, "one\ntwo\nthree");
    assert!(app.active_tasks.is_empty());

    let submit_at = now + COMPOSER_PASTE_ENTER_GUARD + Duration::from_millis(1);
    for event in guard.push_event(
        &app,
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        submit_at,
    ) {
        handle_terminal_event(&mut app, &app_tx, &log_tx, event).unwrap();
    }

    assert_eq!(app.active_tasks.len(), 1);
    app.active_tasks
        .values()
        .next()
        .unwrap()
        .cancellation_token
        .cancel();
}

#[tokio::test(flavor = "current_thread")]
async fn raw_paste_split_across_batches_waits_for_later_plain_enter() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();
    let mut guard = ComposerPlainEnterPasteGuard::default();
    let now = Instant::now();

    handle_guarded_terminal_events_at(
        &mut app,
        &app_tx,
        &log_tx,
        ordinary_text_key_events("one\n"),
        &mut guard,
        now,
    );

    assert_eq!(app.composer.prompt, "one");
    assert!(app.active_tasks.is_empty());

    handle_guarded_terminal_events_at(
        &mut app,
        &app_tx,
        &log_tx,
        ordinary_text_key_events("two"),
        &mut guard,
        now + Duration::from_millis(75),
    );

    assert_eq!(app.composer.prompt, "one\ntwo");
    assert!(app.active_tasks.is_empty());

    handle_guarded_terminal_events_at(
        &mut app,
        &app_tx,
        &log_tx,
        vec![Event::Key(KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::NONE,
        ))],
        &mut guard,
        now + Duration::from_millis(75) + COMPOSER_PASTE_ENTER_GUARD + Duration::from_millis(1),
    );

    assert_eq!(app.active_tasks.len(), 1);
    app.active_tasks
        .values()
        .next()
        .unwrap()
        .cancellation_token
        .cancel();
}

#[tokio::test(flavor = "current_thread")]
async fn guarded_plain_enter_replays_as_submit_when_no_more_text_arrives() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();
    let mut guard = ComposerPlainEnterPasteGuard::default();
    let now = Instant::now();

    for event in ordinary_text_key_events("slow") {
        for event in guard.push_event(&app, event, now) {
            handle_terminal_event(&mut app, &app_tx, &log_tx, event).unwrap();
        }
    }
    for event in guard.push_event(
        &app,
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        now,
    ) {
        handle_terminal_event(&mut app, &app_tx, &log_tx, event).unwrap();
    }

    assert!(app.active_tasks.is_empty());
    for event in guard.flush_due_events(now + COMPOSER_PASTE_ENTER_GUARD + Duration::from_millis(1))
    {
        handle_terminal_event(&mut app, &app_tx, &log_tx, event).unwrap();
    }

    assert_eq!(app.active_tasks.len(), 1);
    app.active_tasks
        .values()
        .next()
        .unwrap()
        .cancellation_token
        .cancel();
}

#[test]
fn composer_paste_normalizes_cr_unicode_controls_and_cursor() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.composer.prompt = "ab".to_owned();
    app.composer.cursor = "a".len();

    app.handle_paste("é\r\nsecond\rthird\t\u{7}ok").unwrap();

    assert_eq!(app.composer.prompt, "aé\nsecond\nthird\tokb");
    assert_eq!(app.composer.cursor, "aé\nsecond\nthird\tok".len());
    assert!(app.active_tasks.is_empty());
}

#[test]
fn command_palette_paste_is_single_line_and_does_not_select() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.command_palette = Some(CommandPalette {
        query: "go".to_owned(),
        selected: 3,
    });

    app.handle_paste(" to\r\nsettings\u{7}").unwrap();

    let palette = app.command_palette.as_ref().unwrap();
    assert_eq!(palette.query, "go to settings");
    assert_eq!(palette.selected, 0);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));
}

#[test]
fn composer_model_and_effort_popover_paste_is_single_line_without_committing() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.composer.mode = ComposerMode::Interactive;
    app.composer.popover = Some(ComposerPopover::Model {
        value: "base".to_owned(),
        selected_preset: None,
    });

    app.handle_paste("-model\r\nnext\u{7}").unwrap();

    assert!(matches!(
        &app.composer.popover,
        Some(ComposerPopover::Model { value, selected_preset: None })
            if value == "base-model next"
    ));
    assert!(
        app.composer
            .active_target_config()
            .model
            .as_deref()
            .is_none()
    );

    app.composer.popover = Some(ComposerPopover::Effort {
        value: "very".to_owned(),
        selected_entry: None,
    });

    app.handle_paste("\rhigh").unwrap();

    assert!(matches!(
        &app.composer.popover,
        Some(ComposerPopover::Effort { value, selected_entry: None }) if value == "very high"
    ));
    assert!(
        app.composer
            .active_target_config()
            .effort
            .as_deref()
            .is_none()
    );
}

#[test]
fn composer_image_paste_adds_chips_enforces_cap_and_backspace_removes() {
    set_test_clipboard_image(None);
    take_test_clipboard_text();
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    set_test_clipboard_image(Some(tiny_clipboard_image()));

    app.handle_key(ctrl_key('v'), &app_tx, &log_tx).unwrap();
    app.handle_key(ctrl_key('v'), &app_tx, &log_tx).unwrap();

    assert_eq!(app.composer.image_attachments.len(), 2);
    assert_eq!(app.composer.image_attachments[0].name, "image-1.png");
    assert_eq!(app.composer.image_attachments[1].name, "image-2.png");
    let text = render_to_text(&mut app, 140, 24);
    assert!(text.contains("image-1.png"));
    assert!(text.contains("image-2.png"));
    assert!(text.contains("2x1"));

    app.handle_key(
        KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.image_attachments.len(), 1);

    for _ in 0..4 {
        app.handle_key(ctrl_key('v'), &app_tx, &log_tx).unwrap();
    }
    assert_eq!(app.composer.image_attachments.len(), 5);
    set_clipboard_text("fallback text").unwrap();
    app.error_message = None;
    app.handle_key(ctrl_key('v'), &app_tx, &log_tx).unwrap();
    assert_eq!(app.composer.image_attachments.len(), 5);
    assert!(app.composer.prompt.is_empty());
    assert_eq!(
        app.error_message.as_deref(),
        Some("image attachment limit is 5")
    );
    take_test_clipboard_text();
    set_test_clipboard_image(None);
}

#[test]
fn composer_rejects_oversized_encoded_png_attachment() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();

    app.add_composer_png_attachment(composer_png_attachment(
        "too-large.png",
        1,
        1,
        20 * 1024 * 1024 + 1,
    ))
    .unwrap();

    assert!(app.composer.image_attachments.is_empty());
    assert_eq!(
        app.error_message.as_deref(),
        Some("image attachment PNG is over 20 MB")
    );
}

#[test]
fn composer_paste_shortcut_reports_unsupported_image_without_mutating_composer() {
    set_test_clipboard_image(None);
    set_test_clipboard_unsupported_image(Some(
        "unsupported clipboard image".to_owned(),
    ));
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer.set_prompt("draft".to_owned());
    app.composer.image_attachments.push(composer_png_attachment(
        "existing.png",
        1,
        1,
        4,
    ));

    app.handle_key(ctrl_key('v'), &app_tx, &log_tx).unwrap();

    assert_eq!(app.composer.prompt, "draft");
    assert_eq!(app.composer.image_attachments.len(), 1);
    assert_eq!(app.composer.image_attachments[0].name, "existing.png");
    assert_eq!(
        app.error_message.as_deref(),
        Some("unsupported clipboard image")
    );
    set_test_clipboard_unsupported_image(None);
}

#[test]
fn composer_paste_shortcut_inserts_text_when_clipboard_has_no_image() {
    set_test_clipboard_image(None);
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    set_clipboard_text("pasted\ntext").unwrap();

    app.handle_key(ctrl_key('v'), &app_tx, &log_tx).unwrap();

    assert_eq!(app.composer.prompt, "pasted\ntext");
    take_test_clipboard_text();
}

#[test]
fn composer_paste_shortcut_prefers_image_when_clipboard_also_has_text() {
    set_test_clipboard_image(None);
    take_test_clipboard_text();
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    set_clipboard_text("fallback text").unwrap();
    set_test_clipboard_image(Some(tiny_clipboard_image()));

    app.handle_key(ctrl_key('v'), &app_tx, &log_tx).unwrap();

    assert!(app.composer.prompt.is_empty());
    assert_eq!(app.composer.image_attachments.len(), 1);
    assert_eq!(app.composer.image_attachments[0].name, "image-1.png");
    take_test_clipboard_text();
    set_test_clipboard_image(None);
}

#[test]
fn composer_paste_shortcut_requests_file_mention_candidate_refresh() {
    set_test_clipboard_image(None);
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    set_clipboard_text("@src").unwrap();

    app.handle_key(ctrl_key('v'), &app_tx, &log_tx).unwrap();

    assert_eq!(app.composer.prompt, "@src");
    assert!(app.file_mention_candidate_refresh_pending.is_some());
    take_test_clipboard_text();
}

#[test]
fn composer_paste_shortcut_collapses_large_clipboard_text() {
    set_test_clipboard_image(None);
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    set_clipboard_text("pasted\ntext\nthird").unwrap();

    app.handle_key(ctrl_key('v'), &app_tx, &log_tx).unwrap();

    assert_eq!(app.composer.prompt, "pasted\ntext\nthird");
    assert_eq!(app.composer.collapsed_pastes.len(), 1);
    let rendered = render_to_text(&mut app, 100, 20);
    assert!(rendered.contains("[3 lines pasted]"));
    assert!(!rendered.contains("third"));
    take_test_clipboard_text();
}

#[test]
fn composer_image_only_workflow_submit_retains_attachment_in_task_metadata() {
    set_test_clipboard_image(None);
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();
    let root = workspace.root.clone();
    app.max_active_tasks = 0;
    app.composer.workflow_id = "ask".to_owned();
    set_test_clipboard_image(Some(tiny_clipboard_image()));
    app.handle_key(ctrl_key('v'), &app_tx, &log_tx).unwrap();
    set_test_clipboard_image(None);

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.active_tasks.len(), 1);
    assert!(app.composer.image_attachments.is_empty());
    let active = app.active_tasks.values().next().unwrap();
    let metadata = read_active_task_metadata(active);
    let input = metadata.input.as_ref().unwrap();
    assert_eq!(input.user_prompt, "Inspect the attached image(s).");
    assert_eq!(input.image_attachments.len(), 1);
    let attachment = &input.image_attachments[0];
    assert_eq!(attachment.name, "image-1.png");
    assert_eq!(attachment.mime_type, "image/png");
    assert_eq!(attachment.width, 2);
    assert_eq!(attachment.height, 1);
    assert_eq!(attachment.path.as_str(), "attachments/image-01.png");
    assert!(
        active
            .task_dir
            .as_ref()
            .unwrap()
            .join(attachment.path.as_str())
            .is_file()
    );
    assert_same_path(&metadata.target, &root);
}

#[test]
fn composer_slash_commands_reject_images_for_unsupported_commands() {
    assert!(slash_command_rejects_image_attachments("/audit-codebase"));
    assert!(slash_command_rejects_image_attachments("/for-each"));
    assert!(slash_command_rejects_image_attachments("/git"));
    assert!(slash_command_rejects_image_attachments("/suggest-features"));
    assert!(slash_command_rejects_image_attachments("/terminal"));
    assert!(!slash_command_rejects_image_attachments("/backlog"));
    assert!(!slash_command_rejects_image_attachments("/serial"));
    assert!(!slash_command_rejects_image_attachments("/grill-me"));

    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.add_composer_png_attachment(composer_png_attachment("image.png", 2, 1, 8))
        .unwrap();
    app.composer.prompt = "/git status".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(
        app.error_message.as_deref(),
        Some("/git does not accept image attachments")
    );
    assert_eq!(app.composer.image_attachments.len(), 1);

    app.error_message = None;
    app.composer.prompt = "/audit-codebase".to_owned();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(
        app.error_message.as_deref(),
        Some("/audit-codebase does not accept image attachments")
    );
    assert_eq!(app.composer.image_attachments.len(), 1);

    app.error_message = None;
    app.composer.prompt = "/suggest-features".to_owned();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(
        app.error_message.as_deref(),
        Some("/suggest-features does not accept image attachments")
    );
    assert_eq!(app.composer.image_attachments.len(), 1);

}

#[test]
fn composer_slash_commands_filter_and_complete() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();

    app.handle_key(
        KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let matches = slash_command_matches(&app.composer.prompt, &app.workflows);
    let workflow_slash_count = app.workflows.len();
    assert_eq!(matches.len(), workflow_slash_count + 25);
    assert_eq!(matches[0].name, format!("/{}", app.workflows[0].id));
    assert!(
        app.workflows
            .iter()
            .any(|workflow| workflow.id == crate::workflows::TRIAGE_WORKFLOW_ID)
    );
    let triage = matches
        .iter()
        .find(|command| command.name == "/triage")
        .expect("triage workflow slash command");
    assert!(matches!(
        &triage.kind,
        SlashCommandKind::WorkflowSelector { workflow_id } if workflow_id == "triage"
    ));
    let ask = matches
        .iter()
        .find(|command| command.name == "/ask")
        .expect("ask workflow slash command");
    assert!(matches!(
        &ask.kind,
        SlashCommandKind::WorkflowSelector { workflow_id } if workflow_id == "ask"
    ));
    assert!(!matches.iter().any(|command| command.name == "/research"));
    let interactive_start = workflow_slash_count;
    assert_eq!(matches[interactive_start].name, "/codex");
    assert_eq!(matches[interactive_start + 1].name, "/codex-plan");
    assert_eq!(matches[interactive_start + 6].name, "/antigravity");
    assert_eq!(matches[interactive_start + 8].name, "/antigravity-review");
    assert_eq!(matches[interactive_start + 9].name, "/agy");
    assert_eq!(matches[interactive_start + 11].name, "/agy-review");
    assert_eq!(matches[interactive_start + 14].name, "/opencode-review");
    assert_eq!(matches[interactive_start + 15].name, "/audit-codebase");
    assert!(matches!(
        matches[interactive_start + 15].kind,
        SlashCommandKind::AuditCodebase
    ));
    assert_eq!(matches[interactive_start + 16].name, "/backlog");
    assert_eq!(matches[interactive_start + 17].name, "/exit");
    assert_eq!(matches[interactive_start + 18].name, "/for-each --items");
    assert!(matches!(
        &matches[interactive_start + 18].kind,
        SlashCommandKind::ForEachTemplate {
            template: ForEachTemplateKind::Items
        }
    ));
    assert_eq!(
        matches[interactive_start + 19].name,
        "/for-each --from-prompt"
    );
    assert!(matches!(
        &matches[interactive_start + 19].kind,
        SlashCommandKind::ForEachTemplate {
            template: ForEachTemplateKind::FromPrompt
        }
    ));
    assert!(!matches.iter().any(|command| command.name == "/for-each"));
    assert_eq!(matches[interactive_start + 20].name, "/git");
    assert!(!matches.iter().any(|command| command.name == "/plan-subtasks"));
    assert_eq!(matches[interactive_start + 21].name, "/quit");
    assert_eq!(matches[interactive_start + 22].name, "/serial");
    assert_eq!(matches[interactive_start + 23].name, "/suggest-features");
    assert!(matches!(
        matches[interactive_start + 23].kind,
        SlashCommandKind::SuggestFeatures
    ));
    assert_eq!(matches[interactive_start + 24].name, "/terminal");
    assert_eq!(
        app.composer.slash_completion,
        Some(SlashCommandCompletion { selected: 0 })
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let matches = slash_command_matches(&app.composer.prompt, &app.workflows);
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].name, "/git");

    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "/git ");
    assert!(app.composer.slash_completion.is_none());
}

#[test]
fn composer_slash_command_generic_hints_render_muted_italic() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    open_slash_completion_for_test(&mut app, "/for", 0);

    let buffer = render_to_buffer(&mut app, 160, 20);
    let items_row = row_containing(&buffer, "/for-each --items").expect("items row");
    let from_prompt_row =
        row_containing(&buffer, "/for-each --from-prompt").expect("from-prompt row");
    let items_text = buffer_row_text(&buffer, items_row, 0, buffer.area.width);
    let from_prompt_text = buffer_row_text(&buffer, from_prompt_row, 0, buffer.area.width);

    assert!(items_text.contains("--do 'Do {{item}}'"));
    assert!(items_text.contains("[--serial]"));
    assert!(!items_text.contains("[--parallel]"));
    assert!(from_prompt_text.contains("--do 'Do {{item}}'"));
    assert!(from_prompt_text.contains("[--serial]"));
    assert!(!from_prompt_text.contains("[--parallel]"));

    let hint = text_position_in_row(&buffer, "--do", from_prompt_row).expect("hint text");
    assert_eq!(buffer[hint].fg, app.palette.muted);
    assert!(buffer[hint].modifier.contains(Modifier::ITALIC));
}

#[test]
fn composer_slash_command_history_replaces_generic_hint() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.composer.prompt_history = vec!["/git --queue-commit status".to_owned()];
    open_slash_completion_for_test(&mut app, "/g", 0);

    let buffer = render_to_buffer(&mut app, 160, 20);
    let git_row = row_containing(&buffer, "/git").expect("git row");
    let row = buffer_row_text(&buffer, git_row, 0, buffer.area.width);

    assert!(row.contains("last: --queue-commit"));
    assert!(!row.contains("<git args>"));
}

#[test]
fn composer_slash_command_for_each_history_matches_template_row() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.composer.prompt_history = vec![
        "/for-each --items [one] --do 'Do {{item}}' --parallel".to_owned(),
        "/for-each --from-prompt 'List modules' --do 'Do {{item}}' --max-items 3".to_owned(),
    ];
    open_slash_completion_for_test(&mut app, "/for", 0);

    let buffer = render_to_buffer(&mut app, 160, 20);
    let items_row = row_containing(&buffer, "/for-each --items").expect("items row");
    let from_prompt_row =
        row_containing(&buffer, "/for-each --from-prompt").expect("from-prompt row");
    let items_text = buffer_row_text(&buffer, items_row, 0, buffer.area.width);
    let from_prompt_text = buffer_row_text(&buffer, from_prompt_row, 0, buffer.area.width);

    assert!(items_text.contains("last: --items [one]"));
    assert!(items_text.contains("--parallel"));
    assert!(!items_text.contains("--from-prompt"));
    assert!(from_prompt_text.contains("last: --from-prompt"));
    assert!(!from_prompt_text.contains("--items [one]"));
}

#[test]
fn composer_slash_command_non_option_history_falls_back_to_generic_hint() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.composer.prompt_history = vec!["/git status".to_owned(), "/git ".to_owned()];
    open_slash_completion_for_test(&mut app, "/g", 0);

    let buffer = render_to_buffer(&mut app, 160, 20);
    let git_row = row_containing(&buffer, "/git").expect("git row");
    let row = buffer_row_text(&buffer, git_row, 0, buffer.area.width);

    assert!(row.contains("[--queue-commit]"));
    assert!(!row.contains("last:"));
}

#[test]
fn composer_for_each_slash_completion_inserts_template_and_places_cursor_in_items() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();

    for ch in "/for".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(
        app.composer.prompt,
        "/for-each --items [] --do 'Do {{item}}' "
    );
    assert_eq!(app.composer.cursor, "/for-each --items [".len());
    assert!(app.composer.slash_completion.is_none());
}

#[test]
fn composer_for_each_slash_completion_inserts_from_prompt_template_and_places_cursor_in_quotes() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();

    for ch in "/for".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(
        app.composer.prompt,
        "/for-each --from-prompt '' --do 'Do {{item}}' "
    );
    assert_eq!(app.composer.cursor, "/for-each --from-prompt '".len());
    assert!(app.composer.slash_completion.is_none());
}

#[test]
fn serial_slash_launches_selected_workflow_as_serial_from_interactive_mode() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();
    let root = workspace.root.clone();
    app.max_active_tasks = 0;
    app.composer.mode = ComposerMode::Interactive;
    app.composer.workflow_id = "ask".to_owned();
    app.workflow_git_delivery
        .insert("ask".to_owned(), TaskDeliveryOptions::current_branch(true));
    render_to_text(&mut app, 140, 30);
    app.composer.prompt = "/serial explain this module".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.active_tasks.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    assert_eq!(active.workflow_id, "ask");
    let metadata: TaskMetadata =
        read_json(task_metadata_path(active.task_dir.as_ref().unwrap())).unwrap();
    assert_eq!(metadata.workflow_id, "ask");
    assert_eq!(
        metadata
            .input
            .as_ref()
            .map(|input| input.user_prompt.as_str()),
        Some("explain this module")
    );
    assert_same_path(&metadata.target, &root);
    assert!(metadata.serial);
    assert_eq!(
        metadata.git_delivery,
        Some(TaskDeliveryOptions::current_branch(true))
    );
    assert_eq!(app.composer.prompt, "");
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
}

#[test]
fn serial_slash_empty_prompt_sets_error_and_keeps_prompt() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer.prompt = "/serial   ".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.error_message.as_deref(), Some("task is required"));
    assert_eq!(app.composer.prompt, "/serial   ");
    assert!(app.active_tasks.is_empty());
}

#[test]
fn suggest_features_slash_rejects_interactive_mode_and_keeps_prompt() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer.mode = ComposerMode::Interactive;
    app.composer.prompt = "/suggest-features git workflow".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(
        app.error_message.as_deref(),
        Some("/suggest-features is only available in workflow mode")
    );
    assert_eq!(app.composer.prompt, "/suggest-features git workflow");
    assert!(app.active_tasks.is_empty());
}

#[test]
fn suggest_features_slash_enqueues_hidden_run_with_focus_prompt() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();
    let root = workspace.root.clone();
    app.max_active_tasks = 0;
    app.composer.workflow_id = "ask".to_owned();
    app.composer.prompt = "/suggest-features git client polish".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "");
    assert_eq!(app.active_tasks.len(), 1, "error: {:?}", app.error_message);
    assert_eq!(app.pending_feature_suggestions.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    assert_eq!(
        active.workflow_id,
        crate::workflows::SUGGEST_FEATURES_WORKFLOW_ID
    );
    assert!(active.tab_id.is_none());
    let metadata = read_active_task_metadata(active);
    assert_eq!(
        metadata.workflow_id,
        crate::workflows::SUGGEST_FEATURES_WORKFLOW_ID
    );
    assert!(metadata.favorite);
    assert_same_path(&metadata.target, &root);
    let input = metadata.input.as_ref().unwrap();
    assert_eq!(input.user_prompt, "git client polish");
    assert!(input.image_attachments.is_empty());
    let suggest = &input.input.as_ref().unwrap()["suggest_features"];
    assert_eq!(suggest["selected_workflow_id"], json!("ask"));
    assert_eq!(suggest["focus_prompt"], json!("git client polish"));
    let recent = RecentTask {
        metadata: metadata.clone(),
        task_dir: active.task_dir.as_ref().unwrap().clone(),
    };
    assert_eq!(task_display_name(&recent), "git client polish");
    assert_eq!(active_task_display_name(active, None), "git client polish");
    assert_eq!(
        active_task_display_name(active, Some(&recent)),
        "git client polish"
    );
}

#[test]
fn suggest_features_slash_enqueues_hidden_run_with_no_focus_prompt() {
    assert_blank_suggest_features_launch("/suggest-features");
}

#[test]
fn suggest_features_slash_enqueues_hidden_run_with_whitespace_focus_prompt() {
    assert_blank_suggest_features_launch("/suggest-features    \t  ");
}

#[test]
fn audit_codebase_command_parses_flags_and_focus() {
    let dependency = uuid::Uuid::parse_str("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa").unwrap();

    let command = parse_audit_codebase_command(&format!(
        "--depends-on {dependency} --deep --max-modules 3 --min-severity high --yes queue apply"
    ))
    .unwrap();

    assert_eq!(command.depends_on, vec![dependency]);
    assert!(command.deep);
    assert_eq!(command.max_modules, 3);
    assert!(command.yes);
    assert_eq!(command.findings_action, AuditFindingsAction::Dialog);
    assert_eq!(command.min_severity, Some(AuditSeverity::High));
    assert_eq!(command.focus, "queue apply");
    assert_eq!(
        parse_audit_codebase_command("--findings-action backlog queue apply")
            .unwrap()
            .findings_action,
        AuditFindingsAction::Backlog
    );
    assert_eq!(
        parse_audit_codebase_command("--findings-action queue-now queue apply")
            .unwrap()
            .findings_action,
        AuditFindingsAction::QueueNow
    );
    assert!(parse_audit_codebase_command("--findings-action").is_err());
    assert!(
        parse_audit_codebase_command("--findings-action backlog --findings-action dialog").is_err()
    );
    assert!(parse_audit_codebase_command("--findings-action nope").is_err());
    assert_eq!(
        parse_audit_codebase_command("--min-severity warning")
            .unwrap()
            .min_severity,
        Some(AuditSeverity::Medium)
    );
    assert!(parse_audit_codebase_command("--min-severity").is_err());
    assert!(parse_audit_codebase_command("--min-severity high --min-severity low").is_err());
    assert!(parse_audit_codebase_command("--min-severity severe").is_err());
    assert!(parse_audit_codebase_command("--max-modules 0").is_err());
    assert!(parse_audit_codebase_command("--no-summary").is_err());
    assert!(parse_audit_codebase_command("--unknown").is_err());
}

#[test]
fn audit_codebase_slash_rejects_interactive_mode() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();
    app.composer.mode = ComposerMode::Interactive;
    app.composer.prompt = "/audit-codebase queue apply".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(
        app.error_message.as_deref(),
        Some("/audit-codebase is only available in workflow mode")
    );
    assert_eq!(app.composer.prompt, "/audit-codebase queue apply");
    assert!(app.active_tasks.is_empty());
}

#[test]
fn audit_codebase_slash_enqueues_hidden_extractor_with_ask_options() {
    let (_temp, root) = temp_git_root();
    let (dependency, _) = write_completed_ask_task(&root, "ask", "Dependency", "# Done");
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.composer.workflow_id = "plan_implement_review".to_owned();
    app.workflow_overrides
        .entry("ask".to_owned())
        .or_default()
        .insert(
            "ask".to_owned(),
            WorkflowNodeOverride {
                model: Some("gpt-audit".to_owned()),
                ..WorkflowNodeOverride::default()
            },
        );
    app.composer.prompt = format!(
        "/audit-codebase --depends-on {dependency} --deep --max-modules 3 --findings-action queue-now --min-severity warning --yes queue apply"
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "");
    assert_eq!(app.active_tasks.len(), 1, "error: {:?}", app.error_message);
    assert_eq!(app.pending_audit_codebase_extractors.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    assert_eq!(
        active.workflow_id,
        crate::workflows::AUDIT_CODEBASE_MODULES_WORKFLOW_ID
    );
    assert!(active.tab_id.is_none());
    let metadata = read_active_task_metadata(active);
    assert_eq!(
        metadata.workflow_id,
        crate::workflows::AUDIT_CODEBASE_MODULES_WORKFLOW_ID
    );
    assert_eq!(metadata.title, AUDIT_CODEBASE_MODULES_TITLE);
    assert_eq!(metadata.depends_on, vec![dependency]);
    assert_same_path(&metadata.target, &root);
    let input = metadata.input.as_ref().unwrap();
    assert_eq!(input.user_prompt, "queue apply");
    assert!(input.image_attachments.is_empty());
    let audit = &input.input.as_ref().unwrap()["audit_codebase"];
    assert_eq!(audit["focus"], json!("queue apply"));
    assert_eq!(audit["deep"], json!(true));
    assert_eq!(audit["max_modules"], json!(3));
    assert_eq!(audit["findings_action"], json!("queue-now"));
    assert_eq!(audit["min_severity"], json!("medium"));
    assert_eq!(
        audit["selected_workflow_id"],
        json!("plan_implement_review")
    );
    let request = app
        .pending_audit_codebase_extractors
        .values()
        .next()
        .unwrap();
    assert_eq!(request.options.depends_on(), &[dependency]);
    assert!(request.deep);
    assert_eq!(request.max_modules, 3);
    assert!(request.yes);
    assert_eq!(request.findings_action, AuditFindingsAction::QueueNow);
    assert_eq!(request.min_severity, Some(AuditSeverity::Medium));
    assert_eq!(request.selected_workflow_id, "plan_implement_review");
    assert_eq!(
        request.selected_workflow_options.depends_on(),
        &[dependency]
    );
    assert_eq!(
        request
            .options
            .harness_override_for_step("ask")
            .and_then(|override_config| override_config.model.as_deref()),
        Some("gpt-audit")
    );
    let manifest =
        super::scheduler::read_tui_launch_manifest(active.task_dir.as_ref().expect("run dir"))
            .unwrap();
    let restored_request = manifest
        .audit_codebase_request()
        .expect("audit request in manifest");
    assert_eq!(restored_request.focus, "queue apply");
    assert_eq!(restored_request.options.depends_on(), &[dependency]);
    assert_eq!(
        restored_request.findings_action,
        AuditFindingsAction::QueueNow
    );
    assert_eq!(
        restored_request.min_severity,
        Some(AuditSeverity::Medium)
    );
    assert_eq!(
        restored_request.selected_workflow_id,
        "plan_implement_review"
    );
    assert_eq!(
        restored_request.selected_workflow_options.depends_on(),
        &[dependency]
    );
    assert!(
        manifest
            .workflow_options()
            .unwrap()
            .harness_override_for_step("ask")
            .is_none()
    );
}

#[test]
fn audit_codebase_slash_empty_focus_names_hidden_extractor_module_detection() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();
    let root = workspace.root.clone();
    app.max_active_tasks = 0;
    app.composer.workflow_id = "plan_implement_review".to_owned();
    app.composer.prompt = "/audit-codebase".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "");
    assert_eq!(app.active_tasks.len(), 1, "error: {:?}", app.error_message);
    assert_eq!(app.pending_audit_codebase_extractors.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    let metadata = read_active_task_metadata(active);
    assert_eq!(metadata.title, AUDIT_CODEBASE_MODULES_TITLE);
    assert_eq!(
        metadata.workflow_id,
        crate::workflows::AUDIT_CODEBASE_MODULES_WORKFLOW_ID
    );
    assert_same_path(&metadata.target, &root);
    let input = metadata.input.as_ref().unwrap();
    assert_eq!(input.user_prompt, "");
    let audit = &input.input.as_ref().unwrap()["audit_codebase"];
    assert_eq!(audit["focus"], json!(""));
    assert_eq!(audit["findings_action"], json!("dialog"));
    assert_eq!(
        audit["selected_workflow_id"],
        json!("plan_implement_review")
    );
}

#[test]
fn restored_audit_codebase_extractor_preserves_request_and_stays_quiet() {
    let (_temp, root) = temp_git_root();
    let (task_id, task_dir) = write_completed_audit_codebase_modules_task(
        &root,
        "queue apply",
        json!({ "modules": [audit_module_json("Queue", ["src/queue.rs"])] }),
    );
    let mut metadata: TaskMetadata = read_json(task_metadata_path(&task_dir)).unwrap();
    metadata.status = TaskStatus::Queued;
    write_json(task_metadata_path(&task_dir), &metadata).unwrap();
    let request = AuditCodebaseExtractorRequest {
        target: root.clone(),
        options: TaskOptions::with_step_harness_overrides([(
            "ask".to_owned(),
            StepHarnessOverride {
                model: Some("gpt-restored-audit".to_owned()),
                ..StepHarnessOverride::default()
            },
        )]),
        focus: "queue apply".to_owned(),
        deep: true,
        max_modules: 4,
        yes: false,
        findings_action: AuditFindingsAction::Dialog,
        min_severity: Some(AuditSeverity::Medium),
        selected_workflow_id: "plan_implement_review".to_owned(),
        selected_workflow_options: TaskOptions::default(),
    };
    let input = WorkflowInput {
        user_prompt: "queue apply".to_owned(),
        target: root.clone(),
        input: Some(json!({
            "audit_codebase": {
                "focus": "queue apply",
                "deep": true,
                "max_modules": 4,
                "selected_workflow_id": "plan_implement_review",
            }
        })),
        image_attachments: Vec::new(),
    };
    let manifest = super::scheduler::TuiLaunchManifest::start_workflow(
        crate::workflows::AUDIT_CODEBASE_MODULES_WORKFLOW_ID.to_owned(),
        input,
        1,
        TaskOptions::default(),
    )
    .with_audit_codebase_request(request);
    super::scheduler::write_tui_launch_manifest(&task_dir, &manifest).unwrap();

    let (mut app, app_tx, _) = test_app_with_channels(root);
    app.max_active_tasks = 0;
    app.restore_queued_tasks(&app_tx);

    assert_eq!(app.active_tasks.len(), 1);
    assert_eq!(app.pending_audit_codebase_extractors.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    assert!(active.tab_id.is_none());
    assert_eq!(
        app.pending_audit_codebase_extractors
            .get(&task_id)
            .and_then(|request| request
                .options
                .harness_override_for_step("ask")
                .and_then(|override_config| override_config.model.as_deref())),
        Some("gpt-restored-audit")
    );
    assert_eq!(
        app.pending_audit_codebase_extractors
            .get(&task_id)
            .and_then(|request| request.min_severity),
        Some(AuditSeverity::Medium)
    );
}

#[test]
fn completed_audit_codebase_extractor_creates_normal_tasks_and_summary() {
    let (_temp, root) = temp_git_root();
    let (dependency, _) = write_completed_ask_task(&root, "ask", "Dependency", "# Done");
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.workflow_overrides
        .entry("ask".to_owned())
        .or_default()
        .insert(
            "ask".to_owned(),
            WorkflowNodeOverride {
                model: Some("gpt-audit-visible".to_owned()),
                ..WorkflowNodeOverride::default()
            },
        );
    let options = app.workflow_options("ask").with_depends_on([dependency]);
    let (task_id, task_dir) = write_completed_audit_codebase_modules_task(
        &root,
        "queue apply",
        json!({
            "modules": [
                audit_module_json("Queue", ["src/queue.rs"]),
                audit_module_json("TUI", ["src/tui"])
            ]
        }),
    );
    let selected_workflow_options = TaskOptions::default().with_depends_on([dependency]);
    app.pending_audit_codebase_extractors.insert(
        task_id,
        AuditCodebaseExtractorRequest {
            target: root.clone(),
            options,
            focus: "queue apply".to_owned(),
            deep: false,
            max_modules: 4,
            yes: false,
            findings_action: AuditFindingsAction::Backlog,
            min_severity: Some(AuditSeverity::High),
            selected_workflow_id: "plan_implement_review".to_owned(),
            selected_workflow_options,
        },
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);

    assert!(app.pending_audit_codebase_extractors.is_empty());
    assert!(app.completion_result_dialogs.is_empty());
    assert_eq!(app.active_tasks.len(), 12);
    assert!(
        app.active_tasks
            .values()
            .all(|active| active.tab_id.is_none())
    );

    let mut child_tasks = app
        .active_tasks
        .values()
        .map(read_active_task_metadata)
        .filter(|metadata| {
            metadata.workflow_id == "ask"
                && metadata
                    .input
                    .as_ref()
                    .and_then(|input| input.input.as_ref())
                    .and_then(|input| input["audit_codebase"]["kind"].as_str())
                    .is_some_and(|kind| matches!(kind, "inventory" | "audit"))
        })
        .collect::<Vec<_>>();
    child_tasks.sort_by_key(|metadata| {
        metadata.input.as_ref().unwrap().input.as_ref().unwrap()["audit_codebase"]["kind"]
            .as_str()
            .unwrap()
            .to_owned()
    });
    assert_eq!(child_tasks.len(), 11);
    assert!(
        child_tasks
            .iter()
            .all(|metadata| metadata.parent_subtask.is_none())
    );
    assert!(
        child_tasks
            .iter()
            .all(|metadata| matches!(&metadata.kind, TaskKind::Workflow))
    );
    assert!(child_tasks.iter().all(|metadata| !metadata.serial));
    assert!(child_tasks.iter().all(|metadata| !metadata.favorite));
    assert!(
        child_tasks
            .iter()
            .all(|metadata| metadata.depends_on == vec![dependency])
    );
    assert!(
        child_tasks
            .iter()
            .all(|metadata| metadata.workflow_id == "ask")
    );
    assert!(child_tasks.iter().any(|metadata| {
        metadata.input.as_ref().unwrap().input.as_ref().unwrap()["audit_codebase"]["kind"]
            == json!("inventory")
    }));
    assert!(child_tasks.iter().any(|metadata| {
        metadata
            .input
            .as_ref()
            .unwrap()
            .user_prompt
            .contains("security bugs/trust boundaries")
    }));
    assert!(child_tasks.iter().all(|metadata| {
        !metadata
            .input
            .as_ref()
            .unwrap()
            .user_prompt
            .contains("Minimum severity:")
    }));
    assert!(
        app.recent_tasks
            .iter()
            .all(|recent| !matches!(recent.metadata.kind, TaskKind::SubtaskGroup { .. }))
    );

    let summary = app
        .active_tasks
        .values()
        .map(read_active_task_metadata)
        .find(|metadata| {
            metadata.parent_subtask.is_none()
                && metadata
                    .input
                    .as_ref()
                    .and_then(|input| input.input.as_ref())
                    .is_some_and(|input| input["audit_codebase"]["kind"] == json!("summary"))
        })
        .expect("summary task");
    let child_ids = child_tasks
        .iter()
        .map(|metadata| metadata.id)
        .collect::<BTreeSet<_>>();
    assert_eq!(
        summary.depends_on.iter().copied().collect::<BTreeSet<_>>(),
        child_ids
            .into_iter()
            .chain([dependency])
            .collect::<BTreeSet<_>>()
    );
    assert_eq!(
        summary.workflow_id,
        crate::workflows::AUDIT_CODEBASE_SUMMARY_WORKFLOW_ID
    );
    assert!(summary.favorite);
    assert!(summary.parent_subtask.is_none());
    let summary_prompt = &summary.input.as_ref().unwrap().user_prompt;
    assert!(summary_prompt.contains("Return structured JSON"));
    assert!(summary_prompt.contains("latest `output.md`"));
    assert!(summary_prompt.contains("Minimum severity: high"));
    assert!(summary_prompt.contains(
        "Return all supported findings so the user can inspect them"
    ));
    assert!(summary_prompt.contains(
        "high threshold is runtime-owned and applies only to batch Backlog/Queue eligibility"
    ));
    let summary_audit = &summary.input.as_ref().unwrap().input.as_ref().unwrap()["audit_codebase"];
    assert_eq!(
        summary_audit["selected_workflow_id"],
        json!("plan_implement_review")
    );
    assert_eq!(summary_audit["findings_action"], json!("backlog"));
    assert_eq!(summary_audit["min_severity"], json!("high"));
    assert_eq!(
        summary_audit["selected_task_options"]["depends_on"],
        json!([dependency.to_string()])
    );
    assert!(
        summary
            .graph
            .as_ref()
            .unwrap()
            .step(crate::workflows::AUDIT_CODEBASE_SUMMARY_STEP_ID)
            .unwrap()
            .harness_role
            == Some(HarnessRole::WorkflowPlan)
    );

    for active in app.active_tasks.values() {
        let manifest =
            super::scheduler::read_tui_launch_manifest(active.task_dir.as_ref().expect("run dir"))
                .unwrap();
        assert!(
            manifest
                .workflow_options()
                .unwrap()
                .harness_override_for_step("ask")
                .and_then(|override_config| override_config.model.as_deref())
                == Some("gpt-audit-visible")
        );
    }
}

#[test]
fn completed_deep_audit_codebase_extractor_creates_refiners_and_pairs_audits() {
    let (_temp, root) = temp_git_root();
    let (dependency, _) = write_completed_ask_task(&root, "ask", "Dependency", "# Done");
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.workflow_overrides
        .entry("ask".to_owned())
        .or_default()
        .insert(
            "ask".to_owned(),
            WorkflowNodeOverride {
                model: Some("gpt-audit-visible".to_owned()),
                ..WorkflowNodeOverride::default()
            },
        );
    let options = app.workflow_options("ask").with_depends_on([dependency]);
    let (task_id, task_dir) = write_completed_audit_codebase_modules_task(
        &root,
        "queue apply",
        json!({
            "modules": [
                audit_module_json("Queue", ["src/queue.rs"])
            ]
        }),
    );
    app.pending_audit_codebase_extractors.insert(
        task_id,
        AuditCodebaseExtractorRequest {
            target: root.clone(),
            options,
            focus: "queue apply".to_owned(),
            deep: true,
            max_modules: 4,
            yes: false,
            findings_action: AuditFindingsAction::Dialog,
            min_severity: None,
            selected_workflow_id: "plan_implement_review".to_owned(),
            selected_workflow_options: TaskOptions::default().with_depends_on([dependency]),
        },
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);

    assert!(app.pending_audit_codebase_extractors.is_empty());
    assert!(app.completion_result_dialogs.is_empty());
    assert_eq!(app.active_tasks.len(), 16);
    assert!(
        app.active_tasks
            .values()
            .all(|active| active.tab_id.is_none())
    );

    let runs = app
        .active_tasks
        .values()
        .map(|active| {
            (
                read_active_task_metadata(active),
                active.task_dir.as_ref().unwrap().clone(),
            )
        })
        .collect::<Vec<_>>();
    let audit_kind = |metadata: &TaskMetadata| {
        metadata
            .input
            .as_ref()
            .and_then(|input| input.input.as_ref())
            .and_then(|input| input.get("audit_codebase"))
            .and_then(|audit| audit.get("kind"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    };
    let inventory_tasks = runs
        .iter()
        .filter(|(metadata, _)| audit_kind(metadata).as_deref() == Some("inventory"))
        .collect::<Vec<_>>();
    let refiner_tasks = runs
        .iter()
        .filter(|(metadata, _)| audit_kind(metadata).as_deref() == Some("prompt_refinement"))
        .collect::<Vec<_>>();
    let audit_tasks = runs
        .iter()
        .filter(|(metadata, _)| audit_kind(metadata).as_deref() == Some("audit"))
        .collect::<Vec<_>>();

    assert_eq!(inventory_tasks.len(), 1);
    assert_eq!(refiner_tasks.len(), 7);
    assert_eq!(audit_tasks.len(), 7);
    assert!(refiner_tasks.iter().all(|(metadata, _)| {
        metadata.workflow_id == crate::workflows::AUDIT_CODEBASE_PROMPT_WORKFLOW_ID
            && metadata.parent_subtask.is_none()
            && !metadata.serial
            && metadata.depends_on == vec![dependency]
    }));
    assert!(audit_tasks.iter().all(|(metadata, _)| {
        metadata.workflow_id == "ask" && metadata.parent_subtask.is_none() && !metadata.serial
    }));

    let refiner_ids = refiner_tasks
        .iter()
        .map(|(metadata, _)| metadata.id)
        .collect::<BTreeSet<_>>();
    let refiner_by_pair = refiner_tasks
        .iter()
        .map(|(metadata, task_dir)| {
            let audit = &metadata.input.as_ref().unwrap().input.as_ref().unwrap()["audit_codebase"];
            let key = (
                audit["module"].as_str().unwrap().to_owned(),
                audit["category"].as_str().unwrap().to_owned(),
            );
            (key, (metadata.id, task_dir.clone()))
        })
        .collect::<BTreeMap<_, _>>();
    for (metadata, task_dir) in &refiner_tasks {
        let manifest = super::scheduler::read_tui_launch_manifest(task_dir).unwrap();
        assert!(
            manifest
                .workflow_options()
                .unwrap()
                .harness_override_for_step("ask")
                .is_none()
        );
        assert!(
            metadata
                .graph
                .as_ref()
                .unwrap()
                .step(crate::workflows::AUDIT_CODEBASE_PROMPT_STEP_ID)
                .unwrap()
                .harness_role
                == Some(HarnessRole::WorkflowPlan)
        );
    }

    for (metadata, task_dir) in &audit_tasks {
        let audit = &metadata.input.as_ref().unwrap().input.as_ref().unwrap()["audit_codebase"];
        let key = (
            audit["module"].as_str().unwrap().to_owned(),
            audit["category"].as_str().unwrap().to_owned(),
        );
        let (refiner_id, refiner_dir) = refiner_by_pair.get(&key).expect("paired refiner");
        assert_eq!(
            audit["prompt_refinement_task_id"],
            json!(refiner_id.to_string())
        );
        let actual_refinement_artifact =
            PathBuf::from(audit["prompt_refinement_artifact"].as_str().unwrap());
        let expected_refinement_artifact = refiner_dir
            .join("artifacts")
            .join("audit_codebase_prompt.json")
            .into_std_path_buf();
        assert_eq!(actual_refinement_artifact, expected_refinement_artifact);
        assert_eq!(
            metadata.depends_on.iter().copied().collect::<BTreeSet<_>>(),
            [dependency, *refiner_id]
                .into_iter()
                .collect::<BTreeSet<_>>()
        );
        let prompt = &metadata.input.as_ref().unwrap().user_prompt;
        assert!(prompt.contains("artifacts"));
        assert!(prompt.contains("audit_codebase_prompt.json"));
        assert!(prompt.contains("improved_prompt"));
        assert!(prompt.contains("primary search prompt"));

        let manifest = super::scheduler::read_tui_launch_manifest(task_dir).unwrap();
        assert_eq!(
            manifest
                .workflow_options()
                .unwrap()
                .harness_override_for_step("ask")
                .and_then(|override_config| override_config.model.as_deref()),
            Some("gpt-audit-visible")
        );
    }

    let summary = runs
        .iter()
        .find(|(metadata, _)| audit_kind(metadata).as_deref() == Some("summary"))
        .expect("summary task");
    let inventory_ids = inventory_tasks
        .iter()
        .map(|(metadata, _)| metadata.id)
        .collect::<BTreeSet<_>>();
    let audit_ids = audit_tasks
        .iter()
        .map(|(metadata, _)| metadata.id)
        .collect::<BTreeSet<_>>();
    assert_eq!(
        summary
            .0
            .depends_on
            .iter()
            .copied()
            .collect::<BTreeSet<_>>(),
        inventory_ids
            .iter()
            .copied()
            .chain(audit_ids.iter().copied())
            .chain([dependency])
            .collect::<BTreeSet<_>>()
    );
    assert!(
        summary
            .0
            .depends_on
            .iter()
            .all(|task_id| !refiner_ids.contains(task_id))
    );
    let summary_audit =
        &summary.0.input.as_ref().unwrap().input.as_ref().unwrap()["audit_codebase"];
    assert_eq!(
        uuid_set_from_json_array(&summary_audit["child_task_ids"]),
        inventory_ids
            .iter()
            .copied()
            .chain(audit_ids.iter().copied())
            .collect::<BTreeSet<_>>()
    );
    assert_eq!(
        uuid_set_from_json_array(&summary_audit["audit_task_ids"]),
        audit_ids
    );
    assert_eq!(
        uuid_set_from_json_array(&summary_audit["prompt_refinement_task_ids"]),
        refiner_ids
    );
}

#[test]
fn audit_codebase_large_fanout_requires_confirmation_without_yes() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx: _app_tx,
        log_tx: _log_tx,
    } = ChannelAppFixture::git();
    let root = workspace.root.clone();
    app.max_active_tasks = 0;
    let (task_id, task_dir) = write_completed_audit_codebase_modules_task(
        &root,
        "everything",
        json!({
            "modules": (0..8)
                .map(|index| audit_module_json(format!("Module {index}"), [format!("src/module_{index}")]))
                .collect::<Vec<_>>()
        }),
    );
    app.pending_audit_codebase_extractors.insert(
        task_id,
        AuditCodebaseExtractorRequest {
            target: root,
            options: TaskOptions::default(),
            focus: "everything".to_owned(),
            deep: true,
            max_modules: 8,
            yes: false,
            findings_action: AuditFindingsAction::Dialog,
            min_severity: None,
            selected_workflow_id: "plan_implement_review".to_owned(),
            selected_workflow_options: TaskOptions::default(),
        },
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);

    assert!(app.active_tasks.is_empty());
    assert!(matches!(
        app.confirmation.as_ref(),
        Some((_, ConfirmAction::RunAuditCodebaseFanout { .. }))
    ));
    assert!(app.confirmation.as_ref().unwrap().0.contains("114 task(s)"));
    assert!(
        app.confirmation
            .as_ref()
            .unwrap()
            .0
            .contains("56 prompt-refinement task(s)")
    );
}

#[test]
fn audit_codebase_deep_fanout_allows_exact_confirmation_threshold() {
    let (_temp, root) = temp_utf8_dir();
    let request = AuditCodebaseExtractorRequest {
        target: root,
        options: TaskOptions::default(),
        focus: "everything".to_owned(),
        deep: true,
        max_modules: 8,
        yes: false,
        findings_action: AuditFindingsAction::Dialog,
        min_severity: None,
        selected_workflow_id: "plan_implement_review".to_owned(),
        selected_workflow_options: TaskOptions::default(),
    };
    let modules = |count: usize| {
        (0..count)
            .map(|index| AuditCodebaseModuleReview {
                name: format!("Module {index}"),
                description: format!("Module {index} subsystem"),
                paths: vec![format!("src/module_{index}")],
                rationale: format!("Module {index} owns a distinct audit boundary."),
                module_index: index,
            })
            .collect::<Vec<_>>()
    };
    let exact_batch = AuditCodebaseBatch {
        extractor_task_id: uuid::Uuid::new_v4(),
        request: request.clone(),
        modules: modules(7),
        categories: audit_codebase_categories(true),
    };
    let over_batch = AuditCodebaseBatch {
        extractor_task_id: uuid::Uuid::new_v4(),
        request,
        modules: modules(8),
        categories: audit_codebase_categories(true),
    };

    assert_eq!(
        audit_codebase_generated_task_count(&exact_batch),
        AUDIT_CODEBASE_CONFIRM_TASK_THRESHOLD
    );
    assert!(
        audit_codebase_generated_task_count(&exact_batch) <= AUDIT_CODEBASE_CONFIRM_TASK_THRESHOLD
    );
    assert_eq!(audit_codebase_generated_task_count(&over_batch), 114);
    assert!(
        audit_codebase_generated_task_count(&over_batch) > AUDIT_CODEBASE_CONFIRM_TASK_THRESHOLD
    );
    assert!(
        audit_codebase_confirmation_message(&over_batch, 114)
            .contains("56 prompt-refinement task(s)")
    );
}

#[test]
fn completed_audit_codebase_extractor_dedupes_and_truncates_modules_for_display_fanout() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx: _app_tx,
        log_tx: _log_tx,
    } = ChannelAppFixture::git();
    let root = workspace.root.clone();
    app.max_active_tasks = 0;
    let (task_id, task_dir) = write_completed_audit_codebase_modules_task(
        &root,
        "everything",
        json!({
            "modules": [
                audit_module_json("Queue", ["src/queue.rs"]),
                audit_module_json("queue", ["src/queue.rs"]),
                audit_module_json("TUI", ["src/tui"]),
                audit_module_json("Git", ["src/git.rs"])
            ]
        }),
    );
    app.pending_audit_codebase_extractors.insert(
        task_id,
        AuditCodebaseExtractorRequest {
            target: root,
            options: TaskOptions::default(),
            focus: "everything".to_owned(),
            deep: false,
            max_modules: 2,
            yes: false,
            findings_action: AuditFindingsAction::Dialog,
            min_severity: None,
            selected_workflow_id: "plan_implement_review".to_owned(),
            selected_workflow_options: TaskOptions::default(),
        },
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);

    let audit_modules = app
        .active_tasks
        .values()
        .map(read_active_task_metadata)
        .filter_map(|metadata| {
            let audit = metadata
                .input
                .as_ref()?
                .input
                .as_ref()?
                .get("audit_codebase")?;
            (audit.get("kind")?.as_str()? == "audit")
                .then(|| audit.get("module")?.as_str().map(str::to_owned))
                .flatten()
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(
        audit_modules,
        ["Queue".to_owned(), "TUI".to_owned()]
            .into_iter()
            .collect::<BTreeSet<_>>()
    );
    assert_eq!(app.active_tasks.len(), 12);
}

#[test]
fn completed_audit_codebase_legacy_empty_modules_reports_clear_error() {
    let AppFixture { workspace, mut app } = AppFixture::git();
    let root = workspace.root.clone();
    let (task_id, task_dir) =
        write_legacy_audit_codebase_modules_task(&root, "everything", json!({ "modules": [] }));
    app.pending_audit_codebase_extractors.insert(
        task_id,
        AuditCodebaseExtractorRequest {
            target: root,
            options: TaskOptions::default(),
            focus: "everything".to_owned(),
            deep: false,
            max_modules: 4,
            yes: false,
            findings_action: AuditFindingsAction::Dialog,
            min_severity: None,
            selected_workflow_id: "plan_implement_review".to_owned(),
            selected_workflow_options: TaskOptions::default(),
        },
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);

    assert!(app.active_tasks.is_empty());
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("/audit-codebase returned no modules"))
    );
}

#[test]
fn for_each_literal_default_parallel_creates_non_serial_item_tasks_immediately() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();
    let root = workspace.root.clone();
    app.max_active_tasks = 0;
    app.composer.workflow_id = "ask".to_owned();
    app.workflow_git_delivery
        .insert("ask".to_owned(), TaskDeliveryOptions::task_branch(false));
    render_to_text(&mut app, 140, 30);
    app.composer.prompt = "/for-each --items [alpha,beta,gamma] --do 'Review {{item}}'".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.active_tasks.len(), 3);
    assert!(app.pending_for_each_extractors.is_empty());
    assert_eq!(app.composer.prompt, "");
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    let active_tasks = app.active_tasks.values().collect::<Vec<_>>();
    assert!(
        active_tasks
            .iter()
            .all(|active| active.phase == super::scheduler::ActiveTaskPhase::Queued)
    );
    assert!(active_tasks.iter().all(|active| active.tab_id.is_none()));
    assert!(active_tasks.iter().all(|active| active.detached));
    assert_eq!(
        active_tasks
            .iter()
            .map(|active| active.prompt.as_deref())
            .collect::<Vec<_>>(),
        vec![
            Some("Review alpha"),
            Some("Review beta"),
            Some("Review gamma")
        ]
    );

    let metadata = active_tasks
        .iter()
        .map(|active| read_active_task_metadata(active))
        .collect::<Vec<_>>();
    for (index, (metadata, item)) in metadata.iter().zip(["alpha", "beta", "gamma"]).enumerate() {
        let expected_prompt = format!("Review {item}");
        assert_eq!(metadata.status, TaskStatus::Queued);
        assert_eq!(metadata.workflow_id, "ask");
        assert_same_path(&metadata.target, &root);
        assert!(!metadata.serial);
        assert_eq!(
            metadata.git_delivery,
            Some(TaskDeliveryOptions::task_branch(false))
        );
        assert_eq!(
            metadata
                .input
                .as_ref()
                .map(|input| input.user_prompt.as_str()),
            Some(expected_prompt.as_str())
        );
        let for_each = &metadata.input.as_ref().unwrap().input.as_ref().unwrap()["for_each"];
        assert_eq!(for_each["item"], json!(item));
        assert_eq!(for_each["item_index"], json!(index));
        assert_eq!(for_each["item_number"], json!(index + 1));
        assert_eq!(for_each["item_count"], json!(3));
        assert_eq!(for_each["source"], json!("literal"));
        assert_eq!(for_each["serial"], json!(false));
        assert!(for_each.get("parallel").is_none());
        assert_eq!(for_each["prompt_template"], json!("Review {{item}}"));
    }
}

#[test]
fn for_each_serial_creates_serial_item_tasks() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();
    app.max_active_tasks = 0;
    app.composer.workflow_id = "ask".to_owned();
    app.composer.prompt = "/for-each --items [one,two] --do 'Check {{item}}' --serial".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.active_tasks.len(), 2);
    let metadata = app
        .active_tasks
        .values()
        .map(read_active_task_metadata)
        .collect::<Vec<_>>();
    assert!(metadata.iter().all(|metadata| metadata.serial));
    assert!(metadata.iter().all(
        |metadata| metadata.input.as_ref().unwrap().input.as_ref().unwrap()["for_each"]["serial"]
            == json!(true)
    ));
}

#[test]
fn for_each_parallel_compatibility_creates_non_serial_item_tasks() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();
    app.max_active_tasks = 0;
    app.composer.workflow_id = "ask".to_owned();
    app.composer.prompt = "/for-each --items [one,two] --do 'Check {{item}}' --parallel".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.active_tasks.len(), 2);
    let metadata = app
        .active_tasks
        .values()
        .map(read_active_task_metadata)
        .collect::<Vec<_>>();
    assert!(metadata.iter().all(|metadata| !metadata.serial));
    assert_eq!(
        metadata
            .iter()
            .map(|metadata| metadata.input.as_ref().unwrap().user_prompt.as_str())
            .collect::<Vec<_>>(),
        vec!["Check one", "Check two"]
    );
    assert!(metadata.iter().all(
        |metadata| metadata.input.as_ref().unwrap().input.as_ref().unwrap()["for_each"]["serial"]
            == json!(false)
    ));
    assert!(metadata.iter().all(|metadata| {
        metadata.input.as_ref().unwrap().input.as_ref().unwrap()["for_each"]
            .get("parallel")
            .is_none()
    }));
}

#[test]
fn for_each_from_prompt_extractor_is_non_serial_and_items_default_parallel() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();
    app.max_active_tasks = 0;
    app.composer.workflow_id = "ask".to_owned();
    render_to_text(&mut app, 140, 30);
    app.composer.prompt = concat!(
        "/for-each --from-prompt 'List doc targets' ",
        "--do 'Document {{item}}'"
    )
    .to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.active_tasks.len(), 1);
    assert_eq!(app.pending_for_each_extractors.len(), 1);
    assert_eq!(app.composer.prompt, "");
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    let extractor = app.active_tasks.values().next().unwrap();
    let extractor_task_id = extractor.task_id.unwrap();
    let extractor_metadata = read_active_task_metadata(extractor);
    assert_eq!(
        extractor_metadata.workflow_id,
        crate::workflows::FOR_EACH_EXTRACTOR_WORKFLOW_ID
    );
    assert!(!extractor_metadata.serial);
    let extractor_for_each = &extractor_metadata
        .input
        .as_ref()
        .unwrap()
        .input
        .as_ref()
        .unwrap()["for_each"];
    assert_eq!(extractor_for_each["serial"], json!(false));
    assert!(extractor_for_each.get("parallel").is_none());
    let store = ArtifactStore::find_from(&app.state_dir, extractor_task_id).unwrap();
    let mut extractor_metadata = store.read_metadata().unwrap();
    extractor_metadata.record_step_execution_start(
        crate::workflows::FOR_EACH_EXTRACTOR_STEP_ID,
        1,
        OffsetDateTime::now_utc(),
    );
    store.replace_metadata(&extractor_metadata).unwrap();
    write_json(
        store.artifact_path(crate::workflows::FOR_EACH_EXTRACTOR_STEP_ID),
        &json!({ "items": ["api", "cli"] }),
    )
    .unwrap();
    app.active_tasks.clear();

    app.handle_for_each_terminal_run(extractor_task_id, TaskStatus::Completed)
        .unwrap();

    assert!(app.pending_for_each_extractors.is_empty());
    assert_eq!(app.active_tasks.len(), 2);
    let metadata = app
        .active_tasks
        .values()
        .map(read_active_task_metadata)
        .collect::<Vec<_>>();
    assert!(metadata.iter().all(|metadata| !metadata.serial));
    assert_eq!(
        metadata
            .iter()
            .map(|metadata| metadata.input.as_ref().unwrap().user_prompt.as_str())
            .collect::<Vec<_>>(),
        vec!["Document api", "Document cli"]
    );
    for metadata in &metadata {
        let for_each = &metadata.input.as_ref().unwrap().input.as_ref().unwrap()["for_each"];
        assert_eq!(for_each["source"], json!("from_prompt"));
        assert_eq!(for_each["source_prompt"], json!("List doc targets"));
        assert_eq!(for_each["serial"], json!(false));
        assert!(for_each.get("parallel").is_none());
    }
}

#[test]
fn completed_suggest_features_valid_output_sorts_and_skips_generic_dialog() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx: _app_tx,
        log_tx: _log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let features = [
        ("Sixty", "Helpful flow.", 60, "Common signal."),
        ("Ninety", "Nine out of ten.", 90, "Common signal."),
        ("Thirty", "Nice to have.", 30, "Common signal."),
        ("Eighty", "High value.", 80, "Common signal."),
        ("Ten", "Tiny improvement.", 10, "Common signal."),
        ("Fifty", "Solid improvement.", 50, "Common signal."),
        ("Twenty", "Small improvement.", 20, "Common signal."),
        ("Seventy", "Useful polish.", 70, "Common signal."),
        ("Forty", "Lower priority.", 40, "Common signal."),
        ("Top", "Highest score.", 95, "Strong signal."),
    ]
    .into_iter()
    .map(|(title, reason, importance, popularity_signal)| {
        json!({
            "title": title,
            "reason": reason,
            "importance": importance,
            "popularity_signal": popularity_signal
        })
    })
    .collect::<Vec<_>>();
    let (task_id, task_dir) = write_completed_feature_suggestions_task(
        &root,
        json!({
            "web_research_status": "web research succeeded",
            "features": features
        }),
    );
    app.pending_feature_suggestions.insert(task_id);
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);

    assert!(app.pending_feature_suggestions.is_empty());
    assert!(app.completion_result_dialogs.is_empty());
    assert_eq!(app.feature_suggestions_dialogs.len(), 1);
    let dialog = app.feature_suggestions_dialogs.front().unwrap();
    assert_eq!(dialog.features.len(), 10);
    assert!(
        dialog
            .features
            .iter()
            .all(|item| (1..=100).contains(&item.suggestion.importance))
    );
    assert_eq!(
        dialog
            .features
            .iter()
            .map(|item| item.suggestion.title.as_str())
            .collect::<Vec<_>>(),
        vec![
            "Top", "Ninety", "Eighty", "Seventy", "Sixty", "Fifty", "Forty", "Thirty", "Twenty",
            "Ten"
        ]
    );
    assert_eq!(dialog.features[0].suggestion.importance, 95);
    assert_eq!(dialog.features[0].suggestion.reason, "Highest score.");
    assert_eq!(
        dialog.features[0].suggestion.popularity_signal,
        "Strong signal."
    );
}

#[test]
fn completed_suggest_features_legacy_importance_values_clamped_for_display() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx: _app_tx,
        log_tx: _log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let features = [
        ("Overflow", "Highest score.", 120, "Strong signal."),
        ("Ninety", "Nine out of ten.", 90, "Common signal."),
        ("Eighty", "High value.", 80, "Common signal."),
        ("Seventy", "Useful polish.", 70, "Common signal."),
        ("Sixty", "Helpful flow.", 60, "Common signal."),
        ("Fifty", "Solid improvement.", 50, "Common signal."),
        ("Forty", "Lower priority.", 40, "Common signal."),
        ("Thirty", "Nice to have.", 30, "Common signal."),
        ("Zero", "Too low.", 0, "Common signal."),
        ("Negative", "Too low.", -12, "Common signal."),
    ]
    .into_iter()
    .map(|(title, reason, importance, popularity_signal)| {
        json!({
            "title": title,
            "reason": reason,
            "importance": importance,
            "popularity_signal": popularity_signal
        })
    })
    .collect::<Vec<_>>();
    let (task_id, task_dir) = write_legacy_feature_suggestions_task(
        &root,
        json!({
            "web_research_status": "legacy artifact",
            "features": features
        }),
    );
    app.pending_feature_suggestions.insert(task_id);
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);

    let dialog = app.feature_suggestions_dialogs.front().unwrap();
    assert_eq!(dialog.features[0].suggestion.title, "Overflow");
    assert_eq!(dialog.features[0].suggestion.importance, 100);
    assert_eq!(dialog.features[8].suggestion.title, "Negative");
    assert_eq!(dialog.features[8].suggestion.importance, 1);
    assert_eq!(dialog.features[9].suggestion.title, "Zero");
    assert_eq!(dialog.features[9].suggestion.importance, 1);
}

#[test]
fn completed_suggest_features_sorts_then_dedupes_duplicate_titles_for_display() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx: _app_tx,
        log_tx: _log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let features = [
        ("Queue Insights", "Higher duplicate.", 95, "Strong signal."),
        ("queue insights", "Lower duplicate.", 80, "Common signal."),
        ("Review Notes", "Useful.", 75, "Common signal."),
        ("Workspace Restore", "Useful.", 70, "Common signal."),
        ("Backlog Filters", "Useful.", 65, "Common signal."),
        ("Patch Preview", "Useful.", 60, "Common signal."),
        ("Terminal Profiles", "Useful.", 55, "Common signal."),
        ("Cost Forecasts", "Useful.", 50, "Common signal."),
        ("Audit Presets", "Useful.", 45, "Common signal."),
        ("Queue Labels", "Useful.", 40, "Common signal."),
    ]
    .into_iter()
    .map(|(title, reason, importance, popularity_signal)| {
        json!({
            "title": title,
            "reason": reason,
            "importance": importance,
            "popularity_signal": popularity_signal
        })
    })
    .collect::<Vec<_>>();
    let (task_id, task_dir) = write_completed_feature_suggestions_task(
        &root,
        json!({
            "web_research_status": "web research succeeded",
            "features": features
        }),
    );
    app.pending_feature_suggestions.insert(task_id);
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);

    let dialog = app.feature_suggestions_dialogs.front().unwrap();
    assert_eq!(dialog.features.len(), 9);
    assert_eq!(dialog.features[0].suggestion.title, "Queue Insights");
    assert_eq!(dialog.features[0].suggestion.importance, 95);
    assert!(
        !dialog
            .features
            .iter()
            .any(|item| item.suggestion.reason == "Lower duplicate.")
    );
}

#[test]
fn completed_suggest_features_legacy_empty_output_reports_no_suggestions() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let (task_id, task_dir) = write_legacy_feature_suggestions_task(
        &root,
        json!({
            "web_research_status": "user declined fallback",
            "features": []
        }),
    );
    app.pending_feature_suggestions.insert(task_id);
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);

    assert!(app.feature_suggestions_dialogs.is_empty());
    assert_eq!(
        app.status_message.as_deref(),
        Some("no feature suggestions were produced")
    );
}

#[test]
fn completed_suggest_features_corrupt_blank_title_reports_clear_error() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let (task_id, task_dir) = write_legacy_feature_suggestions_task(
        &root,
        json!({
            "web_research_status": "web unavailable",
            "features": [
                {
                    "title": "",
                    "reason": "Missing title should be rejected.",
                    "importance": 1,
                    "popularity_signal": "Unavailable."
                }
            ]
        }),
    );
    app.pending_feature_suggestions.insert(task_id);
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);

    assert!(app.feature_suggestions_dialogs.is_empty());
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("blank title or reason"))
    );
}

#[test]
fn composer_exit_slash_exits_immediately_without_live_state() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();

    for ch in "/exit".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(should_quit);
    assert_eq!(app.composer.prompt, "");
    assert_eq!(
        app.composer.prompt_history.last().map(String::as_str),
        Some("/exit")
    );
    assert!(app.composer.slash_completion.is_none());
    assert!(app.confirmation.is_none());
}

#[test]
fn composer_quit_slash_ignores_trailing_text_and_exits() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer.set_prompt("/quit trailing text".to_owned());

    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(should_quit);
    assert_eq!(app.composer.prompt, "");
    assert_eq!(
        app.composer.prompt_history.last().map(String::as_str),
        Some("/quit trailing text")
    );
    assert!(app.confirmation.is_none());
}

#[test]
fn composer_exit_slash_with_active_task_prompts_abort_all_and_clears_prompt() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    seed_active_task_tab(&mut app, "active task");
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    app.composer.set_prompt("/exit".to_owned());

    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(!should_quit);
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::QuitAfterAbortAllTasks)
    ));
    assert!(
        app.confirmation
            .as_ref()
            .is_some_and(|(message, _)| message.contains("and quit"))
    );
    assert_eq!(app.composer.prompt, "");
    assert_eq!(
        app.composer.prompt_history.last().map(String::as_str),
        Some("/exit")
    );
}

#[test]
fn confirming_quit_after_abort_cancels_active_tasks_and_waits() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let (task_key, _) = seed_active_task_tab(&mut app, "active task");
    let running_token = app.active_tasks[&task_key].cancellation_token.clone();
    let queued = queued_recent_task(&root, "queued run", OffsetDateTime::UNIX_EPOCH);
    let queued_key = app.allocate_task_key();
    let queued_task_id = queued.metadata.id;
    let queued_task_dir = queued.task_dir.clone();
    app.active_tasks.insert(
        queued_key,
        ActiveTask::queued(
            queued_task_id,
            queued_task_dir.clone(),
            queued.metadata.workflow_id.clone(),
            None,
            None,
            HarnessTerminalSize::default(),
            true,
        ),
    );

    assert!(!app.request_quit());
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::QuitAfterAbortAllTasks)
    ));
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 100, 24);
    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(!should_quit);
    assert!(running_token.is_cancelled());
    assert!(app.active_tasks.contains_key(&task_key));
    assert!(!app.active_tasks.contains_key(&queued_key));
    assert!(app.pending_quit.is_some());
    assert!(!app.pending_quit_should_exit(Instant::now()));
    let queued_metadata: TaskMetadata = read_json(task_metadata_path(&queued_task_dir)).unwrap();
    assert_eq!(queued_metadata.status, TaskStatus::Stopped);
}

#[test]
fn q_confirmation_with_active_task_aborts_and_waits() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "active task");
    let running_token = app.active_tasks[&task_key].cancellation_token.clone();
    app.focus_pane = FocusPane::Main;

    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(!should_quit);
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::QuitAfterAbortAllTasks)
    ));
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("[!] Confirmation waiting"), "{text}");
    app.handle_key(ctrl_key('d'), &app_tx, &log_tx).unwrap();
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));
    render_to_text(&mut app, 100, 24);
    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(!should_quit);
    assert!(running_token.is_cancelled());
    assert!(app.pending_quit.is_some());
}

#[test]
fn q_from_non_quit_confirmation_with_active_task_prompts_quit_after_abort() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "active task");
    let running_token = app.active_tasks[&task_key].cancellation_token.clone();
    app.confirmation = Some(("Cancel all tasks?".to_owned(), ConfirmAction::AbortAllTasks));
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 100, 24);

    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(!should_quit);
    assert!(!running_token.is_cancelled());
    assert!(app.active_tasks.contains_key(&task_key));
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::QuitAfterAbortAllTasks)
    ));
}

#[test]
fn pending_quit_exits_when_last_active_task_finishes() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let (task_key, _) = seed_active_task_tab(&mut app, "active task");
    let task_id = uuid::Uuid::new_v4();
    write_task_with_id(&root, task_id, "active task", TaskStatus::Stopped);
    let task_dir = task_root(&root, task_id);
    let active = app.active_tasks.get_mut(&task_key).unwrap();
    active.task_id = Some(task_id);
    active.task_dir = Some(task_dir.clone());

    assert!(!app.request_quit());
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 100, 24);
    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    assert!(!should_quit);
    assert!(!app.pending_quit_should_exit(Instant::now()));

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Stopped);

    assert!(app.active_tasks.is_empty());
    assert!(app.pending_quit_should_exit(Instant::now()));
}

#[test]
fn pending_quit_exits_after_abort_timeout() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    seed_active_task_tab(&mut app, "active task");

    assert!(!app.request_quit());
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 100, 24);
    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    assert!(!should_quit);
    let pending = app.pending_quit.expect("pending quit");

    assert!(!app.pending_quit_should_exit(pending.deadline - Duration::from_millis(1)));
    assert!(app.pending_quit_should_exit(pending.deadline));
}

#[test]
fn confirming_quit_after_abort_stops_waiting_active_tasks_synchronously() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let task_id = uuid::Uuid::new_v4();
    write_task_with_id(&root, task_id, "waiting task", TaskStatus::WaitingForUser);
    let task_dir = task_root(&root, task_id);
    let (task_key, tab_id) = seed_active_task_tab(&mut app, "waiting task");
    let active = app.active_tasks.get_mut(&task_key).unwrap();
    active.task_id = Some(task_id);
    active.task_dir = Some(task_dir.clone());
    active.terminal.clear_resize_sender();
    active.live_answer_sender = None;

    assert!(!app.request_quit());
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 100, 24);
    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(should_quit);
    assert!(app.active_tasks.is_empty());
    assert!(app.pending_quit.is_none());
    let metadata: TaskMetadata = read_json(task_metadata_path(&task_dir)).unwrap();
    assert_eq!(metadata.status, TaskStatus::Stopped);
    assert!(matches!(
        app.tab_by_id(tab_id).map(|tab| &tab.kind),
        Some(MainTabKind::Task(run)) if run.task_id == task_id
    ));
}

#[test]
fn quit_after_abort_kills_mixed_live_sessions() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let (task_key, _) = seed_active_task_tab(&mut app, "active task");
    let running_token = app.active_tasks[&task_key].cancellation_token.clone();
    app.push_tab(MainTabKind::Process(Box::new(process_stub(
        &root, "terminal",
    ))));
    app.push_tab(MainTabKind::Interactive(Box::new(interactive_stub(
        &root,
        InteractiveHarness::Claude,
    ))));
    let codex_session = codex_session_stub("Codex session");
    let codex_token = codex_session.cancellation_token.clone();
    app.push_tab(MainTabKind::CodexSession(Box::new(codex_session)));

    assert!(!app.request_quit());
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::QuitAfterAbortAllTasks)
    ));
    assert!(app.confirmation.as_ref().is_some_and(|(message, _)| {
        message.contains("kill all live terminal, interactive, and Codex sessions")
    }));
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 100, 24);
    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(!should_quit);
    assert!(running_token.is_cancelled());
    assert!(codex_token.is_cancelled());
    assert_eq!(app.live_process_count(), 0);
    assert_eq!(app.live_interactive_count(), 0);
    assert_eq!(app.live_codex_session_count(), 0);
    assert!(app.pending_quit.is_some());
}

#[test]
fn composer_quit_slash_prompts_for_live_terminal_and_interactive_sessions() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.push_tab(MainTabKind::Process(Box::new(process_stub(
        &root, "terminal",
    ))));
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    app.composer.set_prompt("/quit".to_owned());

    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(!should_quit);
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::QuitWithLiveTerminals)
    ));
    assert_eq!(app.composer.prompt, "");
    assert_eq!(
        app.composer.prompt_history.last().map(String::as_str),
        Some("/quit")
    );

    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.push_tab(MainTabKind::Interactive(Box::new(interactive_stub(
        &root,
        InteractiveHarness::Claude,
    ))));
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    app.composer.set_prompt("/quit".to_owned());

    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(!should_quit);
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::QuitWithLiveInteractive)
    ));
    assert_eq!(app.composer.prompt, "");
    assert_eq!(
        app.composer.prompt_history.last().map(String::as_str),
        Some("/quit")
    );
}

#[test]
fn composer_file_mention_token_detection_is_cursor_aware() {
    assert_eq!(
        file_mention_token_at("@src/main.rs", "@src".len()),
        Some(FileMentionToken {
            start: 0,
            end: "@src/main.rs".len(),
            query: "src".to_owned(),
        })
    );
    assert_eq!(
        file_mention_token_at("open @src/main.rs please", "open @src/main".len()),
        Some(FileMentionToken {
            start: "open ".len(),
            end: "open @src/main.rs".len(),
            query: "src/main".to_owned(),
        })
    );
    assert_eq!(
        file_mention_token_at("open @\"docs/My File.md\" please", "open @\"docs/My".len()),
        Some(FileMentionToken {
            start: "open ".len(),
            end: "open @\"docs/My File.md\"".len(),
            query: "docs/My".to_owned(),
        })
    );
    assert!(file_mention_token_at("email me@example.com", "email me@".len()).is_none());
    assert!(file_mention_token_at("foo@bar", "foo@bar".len()).is_none());
    assert!(file_mention_token_at("@{model}", "@{".len()).is_none());
}

#[test]
fn composer_file_mention_completion_triggers_after_supported_boundaries() {
    for prefix in ["", " ", "[", "(", "{", "<", ",", ":", ";", "=", "'", "\""] {
        let prompt = format!("{prefix}@sr");
        let completion = file_mention_completion(&prompt, prompt.len(), 0, || {
            vec![FileMentionCandidate {
                path: "src/main.rs".to_owned(),
                changed: false,
            }]
        });

        assert!(completion.is_some(), "prefix {prefix:?}");
    }

    for prompt in ["me@example.com", "foo@bar", "@{model}"] {
        let completion = file_mention_completion(prompt, prompt.len(), 0, || {
            vec![FileMentionCandidate {
                path: "src/main.rs".to_owned(),
                changed: false,
            }]
        });

        assert!(completion.is_none(), "{prompt}");
    }
}

#[test]
fn composer_file_mention_candidates_use_git_excludes_and_rank_changed_files() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "changed\n").unwrap();
    fs::create_dir_all(root.join("src/nested")).unwrap();
    fs::write(root.join("src/nested/source.rs"), "fn main() {}\n").unwrap();
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("docs/My File.md"), "# doc\n").unwrap();
    fs::write(root.join("paper.pdf"), [0_u8, 159, 146, 150]).unwrap();
    fs::write(root.join("image.png"), [137_u8, 80, 78, 71]).unwrap();
    fs::write(root.join("binary.bin"), [0_u8, 1, 2, 255]).unwrap();
    fs::write(root.join("archive.zip"), [80_u8, 75, 3, 4]).unwrap();
    fs::write(root.join(".gitignore"), "*.log\n").unwrap();
    fs::write(root.join("ignored.log"), "ignored\n").unwrap();
    let status = parse_git_status_porcelain_z(b"## main\0 M tracked.txt\0");

    let candidates = load_file_mention_candidates(&root, &root, &status);
    let paths = candidates
        .iter()
        .map(|candidate| candidate.path.as_str())
        .collect::<Vec<_>>();

    assert_eq!(paths[0], "tracked.txt");
    assert!(paths.contains(&"src/nested/source.rs"));
    assert!(paths.contains(&"docs/My File.md"));
    assert!(paths.contains(&"paper.pdf"));
    assert!(paths.contains(&"image.png"));
    assert!(!paths.contains(&"binary.bin"));
    assert!(!paths.contains(&"archive.zip"));
    assert!(!paths.contains(&"ignored.log"));
}

#[test]
fn composer_file_mention_candidates_filter_symlink_to_outside_file() {
    let (_temp, root) = temp_git_root();
    let (_outside_temp, outside) = temp_root();
    let outside_file = outside.join("secret.rs");
    fs::write(&outside_file, "fn secret() {}\n").unwrap();
    let link = root.join("secret-link.rs");
    if !create_file_symlink_if_supported(&outside_file, &link) {
        return;
    }

    let candidates = load_file_mention_candidates(&root, &root, &GitStatusSnapshot::default());

    assert!(
        !candidates
            .iter()
            .any(|candidate| candidate.path == "secret-link.rs"),
        "{candidates:?}"
    );
}

#[test]
fn composer_file_mention_candidates_keep_symlink_path_for_inside_git_root() {
    let (_temp, root) = temp_git_root();
    let nested = root.join("nested");
    fs::create_dir_all(&nested).unwrap();
    let target = root.join("shared.rs");
    fs::write(&target, "fn shared() {}\n").unwrap();
    let link = nested.join("shared-link.rs");
    if !create_file_symlink_if_supported(&target, &link) {
        return;
    }

    let candidates = load_file_mention_candidates(&nested, &root, &GitStatusSnapshot::default());

    assert!(
        candidates
            .iter()
            .any(|candidate| candidate.path == "shared-link.rs"),
        "{candidates:?}"
    );
}

#[test]
fn composer_file_mention_refresh_filters_cached_candidates_only() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("live-only.txt"), "exists on disk\n").unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);

    for ch in "@live".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }

    let completion = app.composer.file_completion.as_ref().unwrap();
    assert!(completion.matches.is_empty());
    let request_id = app.file_mention_candidate_refresh_pending.unwrap();

    app.handle_tui_message(TuiMessage::FileMentionCandidatesLoaded {
        request_id,
        candidates: vec![FileMentionCandidate {
            path: "live-only.txt".to_owned(),
            changed: false,
        }],
    });

    let completion = app.composer.file_completion.as_ref().unwrap();
    assert_eq!(completion.matches.len(), 1);
    assert_eq!(completion.matches[0].path, "live-only.txt");
}

#[test]
fn composer_file_mention_refresh_tasks_for_later_mention_sessions() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();

    for ch in "@one".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    let first_request_id = app.file_mention_candidate_refresh_pending.unwrap();

    app.handle_tui_message(TuiMessage::FileMentionCandidatesLoaded {
        request_id: first_request_id,
        candidates: vec![FileMentionCandidate {
            path: "one.txt".to_owned(),
            changed: false,
        }],
    });
    assert!(app.file_mention_candidate_refresh_pending.is_none());

    app.handle_key(
        KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('@'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(
        app.file_mention_candidate_refresh_pending,
        Some(first_request_id + 1)
    );
}

#[test]
fn composer_file_mention_refresh_retries_empty_candidate_load() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();

    app.handle_key(
        KeyEvent::new(KeyCode::Char('@'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let first_request_id = app.file_mention_candidate_refresh_pending.unwrap();

    app.handle_tui_message(TuiMessage::FileMentionCandidatesLoaded {
        request_id: first_request_id,
        candidates: Vec::new(),
    });
    assert!(app.file_mention_candidate_refresh_pending.is_none());

    app.handle_key(
        KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(
        app.file_mention_candidate_refresh_pending,
        Some(first_request_id + 1)
    );
}

#[test]
fn stale_file_mention_candidate_refresh_is_ignored() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.composer.set_prompt("@src".to_owned());
    app.file_mention_candidate_refresh_pending = Some(2);

    app.handle_tui_message(TuiMessage::FileMentionCandidatesLoaded {
        request_id: 1,
        candidates: vec![FileMentionCandidate {
            path: "src/main.rs".to_owned(),
            changed: false,
        }],
    });

    assert!(app.file_mention_candidates.is_empty());
    assert_eq!(app.file_mention_candidate_refresh_pending, Some(2));
    assert!(app.composer.file_completion.is_none());
}

#[test]
fn composer_file_mention_completion_filters_and_quotes_acceptance() {
    let (_temp, root) = temp_git_root();
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("docs/My File.md"), "# doc\n").unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    seed_file_mention_candidates(&mut app, &["docs/My File.md"]);

    for ch in "@my".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }

    let completion = app.composer.file_completion.clone().unwrap();
    assert_eq!(completion.matches.len(), 1);
    assert_eq!(completion.matches[0].path, "docs/My File.md");

    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "@\"docs/My File.md\" ");
    assert_eq!(app.composer.cursor, app.composer.prompt.len());
    assert!(app.composer.file_completion.is_none());
}

#[test]
fn composer_file_mention_completion_selects_with_arrows_and_enter() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("choice-a.txt"), "a\n").unwrap();
    fs::write(root.join("choice-b.txt"), "b\n").unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    seed_file_mention_candidates(&mut app, &["choice-a.txt", "choice-b.txt"]);

    for ch in "@choice".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    assert_eq!(app.composer.file_completion.as_ref().unwrap().selected, 0);

    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "@choice-b.txt ");
    assert_eq!(app.composer.cursor, app.composer.prompt.len());
}

#[test]
fn composer_newline_shortcuts_bypass_file_mention_completion_acceptance() {
    for modifiers in [KeyModifiers::SHIFT, KeyModifiers::ALT] {
        let (_temp, root) = temp_git_root();
        fs::write(root.join("choice-a.txt"), "a\n").unwrap();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        seed_file_mention_candidates(&mut app, &["choice-a.txt"]);

        for ch in "@choice".chars() {
            app.handle_key(
                KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
                &app_tx,
                &log_tx,
            )
            .unwrap();
        }
        assert!(app.composer.file_completion.is_some());

        app.handle_key(KeyEvent::new(KeyCode::Enter, modifiers), &app_tx, &log_tx)
            .unwrap();

        assert_eq!(app.composer.prompt, "@choice\n");
        assert!(app.composer.file_completion.is_none());
    }
}

#[test]
fn composer_file_mention_completion_reuses_existing_separator_before_text() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx: _app_tx,
        log_tx: _log_tx,
    } = ChannelAppFixture::git();
    app.composer.set_prompt("@choice next".to_owned());
    app.composer.cursor = "@choice".len();
    app.composer.file_completion =
        file_mention_completion(&app.composer.prompt, app.composer.cursor, 0, || {
            vec![FileMentionCandidate {
                path: "choice-a.txt".to_owned(),
                changed: false,
            }]
        });

    app.accept_file_mention_completion(0);

    assert_eq!(app.composer.prompt, "@choice-a.txt next");
    assert_eq!(app.composer.cursor, "@choice-a.txt ".len());
    assert!(app.composer.file_completion.is_none());
}

#[test]
fn composer_file_mention_acceptance_preserves_suffix_after_caret() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx: _app_tx,
        log_tx: _log_tx,
    } = ChannelAppFixture::new();
    app.composer.set_prompt("open @srplease".to_owned());
    app.composer.cursor = "open @sr".len();
    app.composer.file_completion = Some(FileMentionCompletion {
        selected: 0,
        token_start: 0,
        token_end: app.composer.prompt.len(),
        matches: vec![FileMentionCandidate {
            path: "src/main.rs".to_owned(),
            changed: false,
        }],
    });

    app.accept_file_mention_completion(0);

    assert_eq!(app.composer.prompt, "open @src/main.rs please");
    assert_eq!(app.composer.cursor, "open @src/main.rs ".len());
    assert!(app.composer.file_completion.is_none());
}

#[test]
fn composer_file_mention_acceptance_preserves_list_punctuation_after_caret() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx: _app_tx,
        log_tx: _log_tx,
    } = ChannelAppFixture::new();
    app.composer.set_prompt("review [@sr]".to_owned());
    app.composer.cursor = "review [@sr".len();
    app.composer.file_completion = Some(FileMentionCompletion {
        selected: 0,
        token_start: 0,
        token_end: app.composer.prompt.len(),
        matches: vec![FileMentionCandidate {
            path: "src/main.rs".to_owned(),
            changed: false,
        }],
    });

    app.accept_file_mention_completion(0);

    assert_eq!(app.composer.prompt, "review [@src/main.rs]");
    assert_eq!(app.composer.cursor, "review [@src/main.rs".len());
    assert!(app.composer.file_completion.is_none());
}

#[test]
fn composer_file_mention_backspace_before_at_does_not_panic() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer.set_prompt(" @src/main.rs".to_owned());
    app.composer.cursor = 1;

    app.handle_key(
        KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "@src/main.rs");
    assert_eq!(app.composer.cursor, 0);
    assert!(app.composer.file_completion.is_none());
}

#[test]
fn composer_file_mention_completion_dismisses_with_esc_and_preserves_slash_completion() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();
    seed_file_mention_candidates(&mut app, &["tracked.txt"]);

    app.handle_key(
        KeyEvent::new(KeyCode::Char('@'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.composer.file_completion.is_some());
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.composer.file_completion.is_none());
    assert_eq!(app.focus_pane, FocusPane::Composer);

    app.composer.clear_prompt();
    for ch in "/ter".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    assert!(app.composer.slash_completion.is_some());
    assert!(app.composer.file_completion.is_none());
    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "/terminal ");
}

#[test]
fn composer_file_mentions_render_with_accent_style() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.composer.prompt = "open [@src/main.rs] now".to_owned();
    app.composer.cursor = app.composer.prompt.len();
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;

    let buffer = render_to_buffer(&mut app, 100, 20);
    let prompt_area = rendered_composer_prompt_area(&app);
    let prompt_y = prompt_area.y.saturating_add(1);
    let prompt_x = prompt_area
        .x
        .saturating_add(COMPOSER_PROMPT_PREFIX_WIDTH as u16);
    let normal_x = prompt_x;
    let mention_x = prompt_x.saturating_add("open [".len() as u16);
    let closing_x = prompt_x.saturating_add("open [@src/main.rs".len() as u16);

    assert_eq!(buffer[(mention_x, prompt_y)].fg, app.palette.accent);
    assert_ne!(buffer[(normal_x, prompt_y)].fg, app.palette.accent);
    assert_ne!(buffer[(closing_x, prompt_y)].fg, app.palette.accent);
}

#[test]
fn composer_for_each_prompt_renders_command_specific_syntax_highlighting() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.composer.prompt =
        "/for-each --items [a,b] --do 'Do {{item}}' --serial --max-items 3".to_owned();
    app.composer.cursor = app.composer.prompt.len();
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;

    let buffer = render_to_buffer(&mut app, 140, 24);
    let command = composer_prompt_text_position(&buffer, &app, "/for-each");
    let items = composer_prompt_text_position(&buffer, &app, "--items");
    let list = composer_prompt_text_position(&buffer, &app, "[a,b]");
    let item = composer_prompt_text_position(&buffer, &app, "a,b");
    let do_flag = composer_prompt_text_position(&buffer, &app, "--do");
    let template = composer_prompt_text_position(&buffer, &app, "'Do ");
    let placeholder = composer_prompt_text_position(&buffer, &app, "{{item}}");
    let serial = composer_prompt_text_position(&buffer, &app, "--serial");
    let max_items = composer_prompt_text_position(&buffer, &app, "--max-items");
    let max_value = composer_prompt_text_position(&buffer, &app, "3");

    assert_eq!(buffer[command].fg, app.palette.accent);
    assert!(buffer[command].modifier.contains(Modifier::BOLD));
    assert_eq!(buffer[items].fg, app.palette.warning);
    assert_eq!(buffer[do_flag].fg, app.palette.warning);
    assert_eq!(buffer[serial].fg, app.palette.warning);
    assert_eq!(buffer[max_items].fg, app.palette.warning);
    assert_eq!(buffer[list].fg, app.palette.skipped);
    assert_eq!(buffer[(list.0 + 4, list.1)].fg, app.palette.skipped);
    assert_eq!(buffer[item].fg, app.palette.success);
    assert_eq!(buffer[(item.0 + 1, item.1)].fg, app.palette.skipped);
    assert_eq!(buffer[template].fg, app.palette.success);
    assert_eq!(buffer[placeholder].fg, app.palette.renamed);
    assert_eq!(buffer[max_value].fg, app.palette.warning);
    assert!(!buffer[max_value].modifier.contains(Modifier::BOLD));
}

#[test]
fn composer_for_each_prompt_highlights_parallel_compatibility_flag() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.composer.prompt = "/for-each --items [a,b] --do 'Do {{item}}' --parallel".to_owned();
    app.composer.cursor = app.composer.prompt.len();
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;

    let buffer = render_to_buffer(&mut app, 120, 24);
    let parallel = composer_prompt_text_position(&buffer, &app, "--parallel");

    assert_eq!(buffer[parallel].fg, app.palette.warning);
}

#[test]
fn composer_prompt_render_cache_reuses_and_invalidates_on_prompt_and_width() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.composer.prompt = "/for".to_owned();
    app.composer.cursor = app.composer.prompt.len();

    render_to_buffer(&mut app, 100, 20);
    let first_generation = app
        .composer
        .prompt_render_cache
        .as_ref()
        .unwrap()
        .generation();
    render_to_buffer(&mut app, 100, 20);
    assert_eq!(
        app.composer
            .prompt_render_cache
            .as_ref()
            .unwrap()
            .generation(),
        first_generation
    );

    app.composer.prompt.push_str("-each");
    app.composer.cursor = app.composer.prompt.len();
    render_to_buffer(&mut app, 100, 20);
    let prompt_generation = app
        .composer
        .prompt_render_cache
        .as_ref()
        .unwrap()
        .generation();
    assert!(prompt_generation > first_generation);
    assert_eq!(
        app.composer
            .prompt_render_cache
            .as_ref()
            .unwrap()
            .key()
            .prompt(),
        "/for-each"
    );

    render_to_buffer(&mut app, 120, 20);
    let width_generation = app
        .composer
        .prompt_render_cache
        .as_ref()
        .unwrap()
        .generation();
    assert!(width_generation > prompt_generation);
    assert!(
        app.composer
            .prompt_render_cache
            .as_ref()
            .unwrap()
            .key()
            .prompt_width()
            > 0
    );
}

#[test]
fn composer_prompt_render_cache_invalidates_on_workflows_and_skill_names() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.composer.prompt = "/custom".to_owned();
    app.composer.cursor = app.composer.prompt.len();

    render_to_buffer(&mut app, 100, 20);
    let first_generation = app
        .composer
        .prompt_render_cache
        .as_ref()
        .unwrap()
        .generation();

    app.workflows.push(crate::registry::WorkflowSummary {
        id: "custom".to_owned(),
        description: "custom workflow".to_owned(),
        input_schema: json!({ "type": "object" }),
    });
    render_to_buffer(&mut app, 100, 20);
    let workflow_generation = app
        .composer
        .prompt_render_cache
        .as_ref()
        .unwrap()
        .generation();
    assert!(workflow_generation > first_generation);
    assert!(
        app.composer
            .prompt_render_cache
            .as_ref()
            .unwrap()
            .key()
            .workflow_ids()
            .contains(&"custom".to_owned())
    );

    app.cached_skill_names.push("review-skill".to_owned());
    render_to_buffer(&mut app, 100, 20);
    let skill_generation = app
        .composer
        .prompt_render_cache
        .as_ref()
        .unwrap()
        .generation();
    assert!(skill_generation > workflow_generation);
    assert!(
        app.composer
            .prompt_render_cache
            .as_ref()
            .unwrap()
            .key()
            .skill_names()
            .contains(&"review-skill".to_owned())
    );
}

#[test]
fn composer_generic_slash_prompt_renders_option_highlighting() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.composer.prompt = "/git commit -m 'message'".to_owned();
    app.composer.cursor = app.composer.prompt.len();
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;

    let buffer = render_to_buffer(&mut app, 100, 20);
    let command = composer_prompt_text_position(&buffer, &app, "/git");
    let option = composer_prompt_text_position(&buffer, &app, "-m");
    let message = composer_prompt_text_position(&buffer, &app, "message");

    assert_eq!(buffer[command].fg, app.palette.accent);
    assert!(buffer[command].modifier.contains(Modifier::BOLD));
    assert_eq!(buffer[option].fg, app.palette.warning);
    assert_ne!(buffer[message].fg, app.palette.accent);
    assert_ne!(buffer[message].fg, app.palette.warning);
}

#[test]
fn composer_prompt_does_not_highlight_normal_prose_or_non_leading_slash_text() {
    let (_temp, root) = temp_root();
    for (prompt, needle) in [
        ("Please run tests", "Please"),
        ("Please run /git commit -m message", "/git"),
    ] {
        let mut app = test_app(root.clone());
        app.composer.prompt = prompt.to_owned();
        app.composer.cursor = app.composer.prompt.len();
        app.focus_pane = FocusPane::Composer;
        app.composer.focus = ComposerFocus::Prompt;

        let buffer = render_to_buffer(&mut app, 100, 20);
        let position = composer_prompt_text_position(&buffer, &app, needle);
        assert_ne!(buffer[position].fg, app.palette.warning);
        assert_ne!(buffer[position].fg, app.palette.accent);
        assert!(!buffer[position].modifier.contains(Modifier::BOLD));
    }
}

#[test]
fn composer_for_each_prompt_highlighting_is_tolerant_for_incomplete_input() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.composer.prompt = "/for-each --items [a,b".to_owned();
    app.composer.cursor = app.composer.prompt.len();
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;

    let buffer = render_to_buffer(&mut app, 100, 20);
    let command = composer_prompt_text_position(&buffer, &app, "/for-each");
    let items = composer_prompt_text_position(&buffer, &app, "--items");
    let list = composer_prompt_text_position(&buffer, &app, "[a,b");
    let item = composer_prompt_text_position(&buffer, &app, "a,b");

    assert_eq!(buffer[command].fg, app.palette.accent);
    assert_eq!(buffer[items].fg, app.palette.warning);
    assert_eq!(buffer[list].fg, app.palette.skipped);
    assert_eq!(buffer[item].fg, app.palette.success);
    assert_ne!(buffer[items].fg, app.palette.error);
}

#[test]
fn composer_prompt_highlights_cached_skill_slash_commands() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.cached_skill_names = vec!["grill-me".to_owned()];
    app.composer.prompt = "/grill-me stress this plan".to_owned();
    app.composer.cursor = app.composer.prompt.len();
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;

    let buffer = render_to_buffer(&mut app, 100, 20);
    let command = composer_prompt_text_position(&buffer, &app, "/grill-me");

    assert_eq!(buffer[command].fg, app.palette.accent);
    assert!(buffer[command].modifier.contains(Modifier::BOLD));
}

#[test]
fn composer_slash_workflows_do_not_shadow_static_utilities() {
    let workflows = vec![crate::registry::WorkflowSummary {
        id: "git".to_owned(),
        description: "fake git workflow".to_owned(),
        input_schema: serde_json::json!({}),
    }];

    let matches = slash_command_matches("/git", &workflows);

    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].name, "/git");
    assert_eq!(matches[0].description, "Run git in this workspace");
    assert!(matches!(matches[0].kind, SlashCommandKind::Git));
}

#[test]
fn composer_slash_commands_include_discovered_skills_without_shadowing_utilities() {
    let AppFixture {
        workspace: _workspace,
        app,
    } = AppFixture::new();
    let skills = vec!["grill-me".to_owned(), "git".to_owned()];

    let matches = slash_command_matches_with_skills("/", &app.workflows, &skills);
    assert_eq!(matches.last().unwrap().name, "/grill-me");
    let git = matches
        .iter()
        .find(|command| command.name == "/git")
        .unwrap();
    assert!(matches!(git.kind, SlashCommandKind::Git));

    let matches = slash_command_matches_with_skills("/gr", &app.workflows, &skills);
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].name, "/grill-me");
    assert!(matches!(
        &matches[0].kind,
        SlashCommandKind::Skill { skill } if skill == "grill-me"
    ));
}

#[test]
fn composer_slash_enter_completes_incomplete_command() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer.prompt_history = vec!["previous prompt".to_owned()];

    for ch in "/ter".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "/terminal ");
    assert_eq!(app.composer.prompt_history, vec!["previous prompt"]);
    assert!(
        app.tabs
            .iter()
            .all(|tab| !matches!(tab.kind, MainTabKind::Process(_)))
    );
}

#[test]
fn composer_newline_shortcuts_bypass_slash_completion_acceptance() {
    for modifiers in [KeyModifiers::SHIFT, KeyModifiers::ALT] {
        let ChannelAppFixture {
            workspace: _workspace,
            mut app,
            app_tx,
            log_tx,
        } = ChannelAppFixture::new();

        for ch in ['/', 't'] {
            app.handle_key(
                KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
                &app_tx,
                &log_tx,
            )
            .unwrap();
        }
        assert!(app.composer.slash_completion.is_some());

        app.handle_key(KeyEvent::new(KeyCode::Enter, modifiers), &app_tx, &log_tx)
            .unwrap();

        assert_eq!(app.composer.prompt, "/t\n");
        assert!(app.composer.slash_completion.is_none());
        assert!(app.active_tasks.is_empty());
        assert!(
            app.tabs
                .iter()
                .all(|tab| !matches!(tab.kind, MainTabKind::Process(_)))
        );
    }
}

#[test]
fn composer_slash_selector_tab_completes_but_enter_applies() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer.prompt_history = vec!["previous prompt".to_owned()];

    for ch in "/codex-p".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "/codex-plan ");
    assert_eq!(app.composer.mode, ComposerMode::Workflow);
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Default);
    assert_eq!(app.composer.prompt_history, vec!["previous prompt"]);

    app.composer.prompt = "/codex-r".to_owned();
    app.composer.slash_completion =
        slash_command_completion(&app.composer.prompt, 0, &app.workflows);
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.mode, ComposerMode::Interactive);
    assert_eq!(app.composer.interactive_harness, InteractiveHarness::Codex);
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Review);
    assert_eq!(app.composer.prompt, "");
    assert!(app.composer.slash_completion.is_none());
    assert_eq!(app.composer.prompt_history, vec!["previous prompt"]);
}

#[test]
fn composer_slash_enter_records_fully_typed_selector_command() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();

    for ch in "/codex-review".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.mode, ComposerMode::Interactive);
    assert_eq!(app.composer.interactive_harness, InteractiveHarness::Codex);
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Review);
    assert_eq!(app.composer.prompt, "");
    assert_eq!(app.composer.prompt_history, vec!["/codex-review"]);
}

#[test]
fn composer_slash_enter_records_fully_typed_utility_command() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();

    for ch in "/exit".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt_history, vec!["/exit"]);
    let (state, warning) = load_tui_state(&root);
    assert!(warning.is_none());
    assert_eq!(state.prompt_history, vec!["/exit"]);
}

#[tokio::test(flavor = "current_thread")]
async fn composer_slash_selectors_apply_and_leave_trailing_prompt_for_next_enter() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();
    let workflow_id = app.workflows[0].id.clone();

    app.composer.prompt = format!("/{workflow_id} implement this");
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.mode, ComposerMode::Workflow);
    assert_eq!(app.composer.workflow_id, workflow_id);
    assert_eq!(app.composer.prompt, "implement this");
    assert!(app.confirmation.is_none());

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.confirmation.is_none());
    assert_eq!(app.active_tasks.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    active.cancellation_token.cancel();
    assert_eq!(app.composer.prompt, "");
}

#[tokio::test(flavor = "current_thread")]
async fn composer_ask_slash_uses_selector_then_launches_on_next_enter() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();

    app.composer.prompt = "/ask explain this module".to_owned();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.mode, ComposerMode::Workflow);
    assert_eq!(app.composer.workflow_id, "ask");
    assert_eq!(app.composer.prompt, "explain this module");
    assert!(app.active_tasks.is_empty());

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.active_tasks.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    assert_eq!(active.workflow_id, "ask");
    active.cancellation_token.cancel();
    assert_eq!(app.composer.prompt, "");
}

#[tokio::test(flavor = "current_thread")]
async fn composer_triage_slash_uses_selector_then_launches_on_next_enter() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();

    app.composer.prompt = "/triage classify this".to_owned();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.mode, ComposerMode::Workflow);
    assert_eq!(app.composer.workflow_id, "triage");
    assert_eq!(app.composer.prompt, "classify this");
    assert!(app.active_tasks.is_empty());

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.active_tasks.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    assert_eq!(active.workflow_id, "triage");
    active.cancellation_token.cancel();
    assert_eq!(app.composer.prompt, "");
}

#[tokio::test(flavor = "current_thread")]
async fn composer_research_slash_is_unknown() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();

    app.composer.prompt = "/research compare the options".to_owned();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "/research compare the options");
    assert!(
        app.error_message
            .as_deref()
            .unwrap()
            .contains("unknown slash command")
    );
    assert!(app.active_tasks.is_empty());
}

#[test]
fn composer_interactive_selector_sets_harness_preset_and_keeps_prompt() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();

    app.composer.prompt = "/claude-plan inspect routing".to_owned();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.mode, ComposerMode::Interactive);
    assert_eq!(app.composer.interactive_harness, InteractiveHarness::Claude);
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Plan);
    assert_eq!(app.composer.prompt, "inspect routing");
}

#[test]
fn composer_unknown_slash_command_sets_error_and_keeps_prompt() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();

    for ch in "/nope".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "/nope");
    assert!(
        app.error_message
            .as_deref()
            .unwrap()
            .contains("unknown slash command")
    );
}

#[test]
fn composer_empty_workflow_prompt_sets_error() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.error_message.as_deref(), Some("task is required"));
    assert!(app.confirmation.is_none());
    assert!(app.active_tasks.is_empty());
}

#[test]
fn removed_create_workflow_slash_command_is_unknown() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();

    app.composer.prompt = "/create-workflow task".to_owned();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|error| error.contains("unknown slash command '/create-workflow'"))
    );
    assert_eq!(app.composer.prompt, "/create-workflow task");
    assert!(app.confirmation.is_none());
    assert!(app.active_tasks.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn composer_shift_enter_inserts_newline_and_plain_enter_submits() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();

    for key in [
        KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT),
        KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE),
    ] {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    }

    assert_eq!(app.composer.prompt, "f\ni");
    assert!(app.confirmation.is_none());

    let text = render_to_text(&mut app, 100, 20);
    let prompt_area = rendered_composer_prompt_area(&app);
    let lines = text.lines().collect::<Vec<_>>();
    assert!(lines[prompt_area.y as usize].contains("> f"));
    assert!(lines[prompt_area.y.saturating_add(1) as usize].contains("  i"));

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.confirmation.is_none());
    assert_eq!(app.active_tasks.len(), 1);
    app.active_tasks
        .values()
        .next()
        .unwrap()
        .cancellation_token
        .cancel();
    assert_eq!(app.composer.prompt, "");
}

#[test]
fn composer_alt_enter_inserts_newline_without_submitting() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();

    for key in [
        KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT),
        KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE),
    ] {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    }

    assert_eq!(app.composer.prompt, "f\ni");
    assert!(app.confirmation.is_none());
    assert!(app.active_tasks.is_empty());
}

#[test]
fn composer_cursor_edits_prompt_at_character_boundaries() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();

    for ch in "abcd".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    for key in [
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT),
        KeyEvent::new(KeyCode::Home, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Char('^'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::End, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE),
    ] {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    }

    assert_eq!(app.composer.prompt, "^ab\ncd!");
    assert_eq!(app.composer.cursor, app.composer.prompt.len());

    app.composer.set_prompt("aéb".to_owned());
    for key in [
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE),
    ] {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    }

    assert_eq!(app.composer.prompt, "aXéb");
}

#[test]
fn composer_collapsed_paste_blocks_are_atomic_for_cursor_click_and_backspace() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let pasted = "one\ntwo\nthree";
    app.composer.set_prompt("ab".to_owned());
    app.composer.cursor = 1;

    app.handle_paste(pasted).unwrap();
    assert_eq!(app.composer.prompt, format!("a{pasted}b"));
    assert_eq!(
        app.composer.collapsed_pastes,
        vec![CollapsedPasteBlock {
            start: 1,
            end: 1 + pasted.len(),
            line_count: 3,
        }]
    );

    app.composer.cursor = 1;
    app.handle_key(
        KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, format!("aX{pasted}b"));
    assert_eq!(app.composer.collapsed_pastes[0].start, 2);

    app.composer.cursor = app.composer.collapsed_pastes[0].end;
    app.handle_key(
        KeyEvent::new(KeyCode::Char('Y'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, format!("aX{pasted}Yb"));
    assert_eq!(app.composer.collapsed_pastes[0].start, 2);
    assert_eq!(app.composer.collapsed_pastes[0].end, 2 + pasted.len());

    let block_start = app.composer.collapsed_pastes[0].start;
    let block_end = app.composer.collapsed_pastes[0].end;
    app.composer.cursor = block_start - 1;
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.cursor, block_start);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.cursor, block_end);

    app.composer.cursor = block_end + 'Y'.len_utf8();
    app.handle_key(
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.cursor, block_end);
    app.handle_key(
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.cursor, app.composer.collapsed_pastes[0].start);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.cursor, app.composer.collapsed_pastes[0].end);

    app.composer.cursor = app.composer.collapsed_pastes[0].start;
    app.handle_key(
        KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, format!("a{pasted}Yb"));
    assert_eq!(app.composer.collapsed_pastes[0].start, 1);
    assert_eq!(app.composer.collapsed_pastes[0].end, 1 + pasted.len());

    let buffer = render_to_buffer(&mut app, 100, 20);
    let marker = text_position(&buffer, "[3 lines pasted]").expect("collapsed paste marker");
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            marker.0.saturating_add(2),
            marker.1,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.cursor, app.composer.collapsed_pastes[0].end);

    app.composer.cursor = app.composer.collapsed_pastes[0].start + 2;
    app.handle_key(
        KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "aYb");
    assert!(app.composer.collapsed_pastes.is_empty());
}

#[test]
fn composer_double_click_selects_core_word_and_typing_replaces_selection() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer
        .set_prompt("run alpha-beta, then gamma".to_owned());

    let buffer = render_to_buffer(&mut app, 100, 20);
    let word = text_position(&buffer, "alpha-beta").expect("word position");
    let click = mouse(
        MouseEventKind::Down(MouseButton::Left),
        word.0.saturating_add(2),
        word.1,
    );
    app.handle_mouse_event_with_channels(click, &app_tx, &log_tx)
        .unwrap();
    app.handle_mouse_event_with_channels(click, &app_tx, &log_tx)
        .unwrap();

    let start = app.composer.prompt.find("alpha-beta").unwrap();
    let end = start + "alpha-beta".len();
    assert_eq!(composer_selection_bounds(&app), Some((start, end)));

    let buffer = render_to_buffer(&mut app, 100, 20);
    let selected = (word.0.saturating_add(2), word.1);
    assert_eq!(buffer[selected].fg, app.palette.selection_fg);
    assert_eq!(buffer[selected].bg, app.palette.selection_bg);

    app.handle_key(
        KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "run X, then gamma");
    assert!(app.composer.selection.is_none());
    assert_eq!(app.composer.cursor, "run X".len());
}

#[test]
fn composer_double_click_ignores_whitespace_and_punctuation_boundaries() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer
        .set_prompt("alpha-beta, /path @file.txt".to_owned());

    let buffer = render_to_buffer(&mut app, 100, 20);
    let word = text_position(&buffer, "alpha-beta").expect("hyphenated word");
    let click_word = mouse(
        MouseEventKind::Down(MouseButton::Left),
        word.0.saturating_add(5),
        word.1,
    );
    app.handle_mouse_event_with_channels(click_word, &app_tx, &log_tx)
        .unwrap();
    app.handle_mouse_event_with_channels(click_word, &app_tx, &log_tx)
        .unwrap();
    assert_eq!(
        &app.composer.prompt[composer_selection_bounds(&app).unwrap().0
            ..composer_selection_bounds(&app).unwrap().1],
        "alpha-beta"
    );

    let comma = text_position(&buffer, ",").expect("comma");
    let click_comma = mouse(MouseEventKind::Down(MouseButton::Left), comma.0, comma.1);
    app.handle_mouse_event_with_channels(click_comma, &app_tx, &log_tx)
        .unwrap();
    app.handle_mouse_event_with_channels(click_comma, &app_tx, &log_tx)
        .unwrap();
    assert_eq!(composer_selection_bounds(&app), None);

    let slash = text_position(&buffer, "/").expect("slash");
    let click_slash = mouse(MouseEventKind::Down(MouseButton::Left), slash.0, slash.1);
    app.handle_mouse_event_with_channels(click_slash, &app_tx, &log_tx)
        .unwrap();
    app.handle_mouse_event_with_channels(click_slash, &app_tx, &log_tx)
        .unwrap();
    assert_eq!(composer_selection_bounds(&app), None);

    app.composer.set_prompt("punct @ . \\ /".to_owned());
    let buffer = render_to_buffer(&mut app, 100, 20);
    let at = text_position(&buffer, "@").expect("at sign");
    let click_at = mouse(MouseEventKind::Down(MouseButton::Left), at.0, at.1);
    app.handle_mouse_event_with_channels(click_at, &app_tx, &log_tx)
        .unwrap();
    app.handle_mouse_event_with_channels(click_at, &app_tx, &log_tx)
        .unwrap();
    assert_eq!(composer_selection_bounds(&app), None);

    let dot = text_position(&buffer, ".").expect("dot");
    let click_dot = mouse(MouseEventKind::Down(MouseButton::Left), dot.0, dot.1);
    app.handle_mouse_event_with_channels(click_dot, &app_tx, &log_tx)
        .unwrap();
    app.handle_mouse_event_with_channels(click_dot, &app_tx, &log_tx)
        .unwrap();
    assert_eq!(composer_selection_bounds(&app), None);

    let backslash = text_position(&buffer, "\\").expect("backslash");
    let click_backslash = mouse(
        MouseEventKind::Down(MouseButton::Left),
        backslash.0,
        backslash.1,
    );
    app.handle_mouse_event_with_channels(click_backslash, &app_tx, &log_tx)
        .unwrap();
    app.handle_mouse_event_with_channels(click_backslash, &app_tx, &log_tx)
        .unwrap();
    assert_eq!(composer_selection_bounds(&app), None);
}

#[test]
fn composer_ctrl_a_c_delete_and_ctrl_x_selection_behavior() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer.set_prompt("copy me".to_owned());
    let _ = take_test_clipboard_text();

    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    assert_eq!(composer_selection_bounds(&app), Some((0, "copy me".len())));

    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    assert_eq!(take_test_clipboard_text().as_deref(), Some("copy me"));

    app.handle_key(ctrl_key('x'), &app_tx, &log_tx).unwrap();
    assert_eq!(app.composer.prompt, "copy me");
    assert_eq!(composer_selection_bounds(&app), Some((0, "copy me".len())));

    app.handle_key(
        KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "");
    assert!(app.composer.selection.is_none());

    app.handle_key(
        KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "");
}

#[test]
fn composer_collapsed_paste_marker_selects_copies_and_replaces_underlying_text() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let pasted = "one\ntwo\nthree";
    app.composer.set_prompt("pre  post".to_owned());
    app.composer.cursor = "pre ".len();
    app.handle_paste(pasted).unwrap();

    let buffer = render_to_buffer(&mut app, 100, 20);
    let marker = text_position(&buffer, "[3 lines pasted]").expect("collapsed paste marker");
    let click_marker = mouse(
        MouseEventKind::Down(MouseButton::Left),
        marker.0.saturating_add(3),
        marker.1,
    );
    app.handle_mouse_event_with_channels(click_marker, &app_tx, &log_tx)
        .unwrap();
    app.handle_mouse_event_with_channels(click_marker, &app_tx, &log_tx)
        .unwrap();

    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    assert_eq!(take_test_clipboard_text().as_deref(), Some(pasted));

    app.handle_key(
        KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "pre X post");
    assert!(app.composer.collapsed_pastes.is_empty());
}

#[test]
fn composer_selection_adjacent_to_collapsed_paste_does_not_expand_to_marker() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let pasted = "one\ntwo\nthree";
    app.composer.set_prompt("left  right".to_owned());
    app.composer.cursor = "left ".len();
    app.handle_paste(pasted).unwrap();

    let buffer = render_to_buffer(&mut app, 100, 20);
    let left = text_position(&buffer, "left").expect("left word");
    let click_left = mouse(MouseEventKind::Down(MouseButton::Left), left.0, left.1);
    app.handle_mouse_event_with_channels(click_left, &app_tx, &log_tx)
        .unwrap();
    app.handle_mouse_event_with_channels(click_left, &app_tx, &log_tx)
        .unwrap();
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    assert_eq!(take_test_clipboard_text().as_deref(), Some("left"));

    app.handle_key(
        KeyEvent::new(KeyCode::Char('L'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, format!("L {pasted} right"));
    assert_eq!(app.composer.collapsed_pastes.len(), 1);

    let buffer = render_to_buffer(&mut app, 100, 20);
    let right = text_position(&buffer, "right").expect("right word");
    let click_right = mouse(MouseEventKind::Down(MouseButton::Left), right.0, right.1);
    app.handle_mouse_event_with_channels(click_right, &app_tx, &log_tx)
        .unwrap();
    app.handle_mouse_event_with_channels(click_right, &app_tx, &log_tx)
        .unwrap();
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    assert_eq!(take_test_clipboard_text().as_deref(), Some("right"));

    app.handle_key(
        KeyEvent::new(KeyCode::Char('R'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, format!("L {pasted} R"));
}

#[test]
fn composer_double_click_first_text_after_collapsed_paste_selects_text_not_marker() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let pasted = "one\ntwo\nthree";
    app.composer.set_prompt("".to_owned());
    app.handle_paste(pasted).unwrap();
    app.handle_paste("after").unwrap();

    let buffer = render_to_buffer(&mut app, 100, 20);
    let after = text_position(&buffer, "after").expect("text after marker");
    let click_after = mouse(MouseEventKind::Down(MouseButton::Left), after.0, after.1);
    app.handle_mouse_event_with_channels(click_after, &app_tx, &log_tx)
        .unwrap();
    app.handle_mouse_event_with_channels(click_after, &app_tx, &log_tx)
        .unwrap();

    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    assert_eq!(take_test_clipboard_text().as_deref(), Some("after"));
}

#[test]
fn composer_drag_selects_wrapped_rows_and_autoscrolls_one_row_per_event() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer
        .set_prompt("aaa bbb ccc ddd eee fff ggg hhh iii jjj kkk lll mmm nnn ooo ppp".to_owned());
    app.composer.cursor = 0;

    let buffer = render_to_buffer(&mut app, 26, 20);
    let prompt_area = rendered_composer_prompt_area(&app);
    let start = text_position(&buffer, "aaa").expect("first visible word");
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), start.0, start.1),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            start.0,
            prompt_area.y.saturating_add(prompt_area.height),
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let first_focus = app.composer.selection.as_ref().unwrap().focus;
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            start.0,
            prompt_area.y.saturating_add(prompt_area.height),
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let second_focus = app.composer.selection.as_ref().unwrap().focus;

    assert!(first_focus > 0);
    assert!(second_focus > first_focus);
    assert!(composer_selection_bounds(&app).is_some());

    app.handle_key(
        KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.composer.prompt.starts_with('X'));
    assert!(app.composer.selection.is_none());
}

#[test]
fn composer_selection_clears_on_single_click_focus_change_clear_and_dismisses_completions() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();

    for ch in "/pla".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    assert!(app.composer.slash_completion.is_some());

    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    assert!(composer_selection_bounds(&app).is_some());
    assert!(app.composer.slash_completion.is_none());

    let buffer = render_to_buffer(&mut app, 100, 20);
    let slash = text_position(&buffer, "/pla").expect("prompt text");
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), slash.0, slash.1),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Up(MouseButton::Left), slash.0, slash.1),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.composer.selection.is_none());

    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    assert!(composer_selection_bounds(&app).is_some());
    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.focus, ComposerFocus::Mode);
    assert!(app.composer.selection.is_none());

    app.composer.clear_prompt();
    assert!(app.composer.selection.is_none());
}

#[test]
fn composer_history_persists_dedupes_and_keeps_latest_100() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();

    for index in 0..102 {
        app.composer.set_prompt(format!("item {index}"));
        app.record_composer_prompt_history();
    }
    app.composer.set_prompt("item 50".to_owned());
    app.record_composer_prompt_history();

    let (state, warning) = load_tui_state(&root);
    assert!(warning.is_none());
    assert_eq!(state.prompt_history.len(), 100);
    assert_eq!(
        state.prompt_history.last().map(String::as_str),
        Some("item 50")
    );
    assert_eq!(
        state
            .prompt_history
            .iter()
            .filter(|entry| entry.as_str() == "item 50")
            .count(),
        1
    );

    let app = test_app(root);
    assert_eq!(app.composer.prompt_history, state.prompt_history);
}

#[test]
fn composer_history_records_failed_non_empty_enter_but_ignores_whitespace() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();

    for ch in "/nope".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt_history, vec!["/nope".to_owned()]);
    assert!(app.error_message.is_some());

    app.composer.set_prompt("   ".to_owned());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let (state, warning) = load_tui_state(&root);
    assert!(warning.is_none());
    assert_eq!(state.prompt_history, vec!["/nope".to_owned()]);
}

#[test]
fn composer_history_up_down_restores_draft_and_detaches_on_edit() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer.prompt_history = vec!["old".to_owned(), "new".to_owned()];
    app.composer.set_prompt("draft".to_owned());

    app.handle_key(
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "new");
    assert_eq!(app.composer.cursor, "new".len());

    app.handle_key(
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "old");

    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "new");

    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "draft");

    app.handle_key(
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "new!");
    assert!(app.composer.history_index.is_none());
}

#[test]
fn composer_history_records_full_collapsed_paste_and_recalls_visible_text() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let prompt = "one\ntwo\nthree";

    app.handle_paste(prompt).unwrap();
    assert_eq!(app.composer.collapsed_pastes.len(), 1);
    app.record_composer_prompt_history();
    app.composer.clear_prompt();

    app.handle_key(
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, prompt);
    assert!(app.composer.collapsed_pastes.is_empty());
    let rendered = render_to_text(&mut app, 100, 20);
    assert!(rendered.contains("> one"));
    assert!(rendered.contains("two"));
    assert!(rendered.contains("three"));
    assert!(!rendered.contains("lines pasted"));
}

#[test]
fn composer_slash_completion_up_down_precedes_prompt_history() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer.prompt_history = vec!["history".to_owned()];

    app.handle_key(
        KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.composer.slash_completion,
        Some(SlashCommandCompletion { selected: 0 })
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "/");
    assert_eq!(
        app.composer.slash_completion,
        Some(SlashCommandCompletion { selected: 1 })
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "/");
    assert_eq!(
        app.composer.slash_completion,
        Some(SlashCommandCompletion { selected: 0 })
    );
}

#[test]
fn composer_viewport_follows_cursor_instead_of_always_following_end() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer.set_prompt("one\ntwo\nthree\nfour".to_owned());
    app.composer.caret_epoch = Instant::now() + Duration::from_secs(60);

    let (buffer, cursor_visible, cursor_position) = render_to_backend_state(&mut app, 100, 20);
    let text = buffer_to_text(&buffer);
    let composer = app.layout.composer.unwrap();
    let prompt_area = rendered_composer_prompt_area(&app);
    let lines = text.lines().collect::<Vec<_>>();
    assert_eq!(prompt_area.height, 4);
    assert!(lines[prompt_area.y as usize].contains("> one"));
    assert!(lines[prompt_area.y.saturating_add(3) as usize].contains("four"));
    assert!(!lines[prompt_area.y.saturating_add(3) as usize].contains("four|"));
    assert!(cursor_visible);
    assert_eq!(
        cursor_position,
        (
            composer
                .x
                .saturating_add(COMPOSER_PROMPT_PREFIX_WIDTH as u16)
                .saturating_add(4),
            prompt_area.y.saturating_add(3)
        )
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Home, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.composer.caret_epoch = Instant::now() + Duration::from_secs(60);
    let (buffer, cursor_visible, cursor_position) = render_to_backend_state(&mut app, 100, 20);
    let text = buffer_to_text(&buffer);
    let lines = text.lines().collect::<Vec<_>>();

    assert!(lines[prompt_area.y as usize].contains("> one"));
    assert!(!lines[prompt_area.y as usize].contains("> |one"));
    assert!(lines[prompt_area.y.saturating_add(1) as usize].contains("two"));
    assert!(lines[prompt_area.y.saturating_add(2) as usize].contains("three"));
    assert!(lines[prompt_area.y.saturating_add(3) as usize].contains("four"));
    assert!(cursor_visible);
    assert_eq!(
        cursor_position,
        (
            composer
                .x
                .saturating_add(COMPOSER_PROMPT_PREFIX_WIDTH as u16),
            prompt_area.y
        )
    );
}

#[test]
fn composer_cursor_uses_backend_cursor_without_shifting_prompt_text() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer.set_prompt("abcd".to_owned());
    app.handle_key(
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.composer.caret_epoch = Instant::now() + Duration::from_secs(60);

    let (visible_buffer, cursor_visible, cursor_position) =
        render_to_backend_state(&mut app, 100, 20);
    let composer = app.layout.composer.unwrap();
    let prompt_area = rendered_composer_prompt_area(&app);
    let visible_text = buffer_to_text(&visible_buffer);
    let visible_lines = visible_text.lines().collect::<Vec<_>>();
    let prompt_line = visible_lines[prompt_area.y.saturating_add(1) as usize];

    assert!(prompt_line.contains("> abcd"));
    assert!(!prompt_line.contains('|'));
    assert!(cursor_visible);
    assert_eq!(
        cursor_position,
        (
            composer
                .x
                .saturating_add(COMPOSER_PROMPT_PREFIX_WIDTH as u16)
                .saturating_add(2),
            prompt_area.y.saturating_add(1)
        )
    );

    app.composer.caret_epoch = Instant::now() - Duration::from_millis(500);
    let (hidden_buffer, hidden_cursor_visible, _) = render_to_backend_state(&mut app, 100, 20);
    assert_eq!(buffer_to_text(&hidden_buffer), visible_text);
    assert!(!hidden_cursor_visible);
}

#[test]
fn composer_mouse_click_places_cursor_on_visible_prompt_row() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer.set_prompt("abcdef".to_owned());
    render_to_text(&mut app, 100, 20);
    let prompt_area = rendered_composer_prompt_area(&app);
    let prompt_x = prompt_area
        .x
        .saturating_add(COMPOSER_PROMPT_PREFIX_WIDTH as u16);
    let prompt_y = prompt_area.y.saturating_add(1);

    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            prompt_x.saturating_add(2),
            prompt_y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "abXcdef");

    render_to_text(&mut app, 100, 20);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            prompt_x.saturating_add(40),
            prompt_y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "abXcdef!");
}

#[test]
fn composer_ignores_sgr_passive_mouse_motion_report() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer.set_prompt("keep prompt".to_owned());

    let mut converter = WindowsVtInputConverter::new();
    let mut events = Vec::new();
    for unit in "\x1b[<35;10;5M".encode_utf16() {
        events.extend(converter.parse_utf16_unit(unit, KeyModifiers::NONE, true));
    }
    events.extend(converter.flush());

    assert_eq!(
        events,
        vec![Event::Mouse(mouse(MouseEventKind::Moved, 9, 4))]
    );

    handle_terminal_event_batch_direct(&mut app, &app_tx, &log_tx, events, Instant::now()).unwrap();

    assert_eq!(app.composer.prompt, "keep prompt");
}

#[test]
fn composer_one_line_prompt_is_vertically_centered() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.focus_pane = FocusPane::Main;
    app.composer.prompt = "ship it".to_owned();

    let text = render_to_text(&mut app, 100, 20);
    let prompt_area = rendered_composer_prompt_area(&app);
    let lines = text.lines().collect::<Vec<_>>();

    assert!(!lines[prompt_area.y as usize].contains("ship it"));
    assert!(lines[prompt_area.y.saturating_add(1) as usize].contains("> ship it"));
    assert!(!lines[prompt_area.y.saturating_add(2) as usize].contains("ship it"));
}

#[test]
fn composer_two_explicit_lines_use_upper_prompt_rows() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.focus_pane = FocusPane::Main;
    app.composer.prompt = "one\ntwo".to_owned();

    let text = render_to_text(&mut app, 100, 20);
    let prompt_area = rendered_composer_prompt_area(&app);
    let lines = text.lines().collect::<Vec<_>>();

    assert!(lines[prompt_area.y as usize].contains("> one"));
    assert!(lines[prompt_area.y.saturating_add(1) as usize].contains("two"));
    assert!(!lines[prompt_area.y.saturating_add(2) as usize].contains("one"));
    assert!(!lines[prompt_area.y.saturating_add(2) as usize].contains("two"));
}

#[test]
fn composer_four_visible_prompt_rows_expand_instead_of_scrolling() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.focus_pane = FocusPane::Main;
    app.composer.prompt = "one\ntwo\nthree\nfour".to_owned();

    let text = render_to_text(&mut app, 100, 20);
    let composer = app.layout.composer.unwrap();
    let prompt_area = rendered_composer_prompt_area(&app);
    let lines = text.lines().collect::<Vec<_>>();

    assert_eq!(composer.height, COMPOSER_WORKFLOW_HEIGHT + 1);
    assert_eq!(prompt_area.height, 4);
    assert!(lines[prompt_area.y as usize].contains("> one"));
    assert!(lines[prompt_area.y.saturating_add(1) as usize].contains("two"));
    assert!(lines[prompt_area.y.saturating_add(2) as usize].contains("three"));
    assert!(lines[prompt_area.y.saturating_add(3) as usize].contains("four"));
}

#[test]
fn composer_long_prompt_wraps_and_auto_follows_visual_rows() {
    let viewport =
        composer_prompt_viewport_with_rows("alpha beta gamma delta epsilon zeta theta", 12, 4);

    assert_eq!(
        viewport.rows,
        vec![
            "alpha beta".to_owned(),
            "gamma delta".to_owned(),
            "epsilon zeta".to_owned(),
            "theta".to_owned()
        ]
    );
    assert_eq!(viewport.marker_row, 0);
    assert_eq!(viewport.end_row, 3);
}

#[test]
fn wrapped_single_line_prompt_increases_interactive_composer_height() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.composer.mode = ComposerMode::Interactive;
    app.composer.prompt = "alpha beta gamma delta epsilon zeta theta".to_owned();

    let height = dynamic_composer_height_for_area(
        &app.composer,
        ComposerMode::Interactive,
        (COMPOSER_PROMPT_PREFIX_WIDTH + 12) as u16,
        20,
        COMPOSER_CONTEXT_RESERVE_ROWS,
        1,
    );

    assert_eq!(height, COMPOSER_HEADER_ROWS + 4);
}

#[test]
fn composer_height_shrinks_after_prompt_is_cleared() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.composer.mode = ComposerMode::Interactive;
    app.composer.prompt = "one\ntwo\nthree\nfour\nfive".to_owned();

    render_to_text(&mut app, 100, 20);
    assert_eq!(
        app.layout.composer.unwrap().height,
        COMPOSER_HEADER_ROWS + 5
    );

    app.composer.clear_prompt();
    render_to_text(&mut app, 100, 20);

    assert_eq!(app.layout.composer.unwrap().height, COMPOSER_HEIGHT);
    assert_eq!(
        rendered_composer_prompt_area(&app).height,
        COMPOSER_PROMPT_ROWS
    );
}

#[test]
fn empty_composer_hint_does_not_increase_dynamic_height() {
    let AppFixture {
        workspace: _workspace,
        app,
    } = AppFixture::new();

    let height = dynamic_composer_height_for_area(
        &app.composer,
        ComposerMode::Interactive,
        (COMPOSER_PROMPT_PREFIX_WIDTH + 4) as u16,
        20,
        COMPOSER_CONTEXT_RESERVE_ROWS,
        1,
    );

    assert_eq!(height, COMPOSER_HEIGHT);
}

#[test]
fn collapsed_paste_marker_keeps_composer_height_compact() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.composer.mode = ComposerMode::Interactive;
    app.handle_composer_paste_text("one\ntwo\nthree\nfour\nfive\nsix");

    let text = render_to_text(&mut app, 100, 20);

    assert_eq!(app.layout.composer.unwrap().height, COMPOSER_HEIGHT);
    assert!(text.contains("[6 lines pasted]"), "{text}");
}

#[test]
fn global_composer_growth_preserves_five_context_rows_when_possible() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.composer.mode = ComposerMode::Interactive;
    app.composer.prompt = (1..=20)
        .map(|index| format!("line {index}"))
        .collect::<Vec<_>>()
        .join("\n");

    render_to_text(&mut app, 100, 16);
    let main_content = app.layout.main_content.expect("main content");
    let composer = app.layout.composer.expect("composer");

    assert_eq!(main_content.height, COMPOSER_CONTEXT_RESERVE_ROWS);
    assert_eq!(
        main_content.y.saturating_add(main_content.height),
        composer.y
    );
    assert!(composer.height > COMPOSER_HEIGHT);
}

#[test]
fn dialog_text_viewport_matches_composer_row_placement_without_hint_text() {
    let empty = dialog_text_viewport_at("", 12, 0);
    assert_eq!(empty.rows, ["".to_owned(), "".to_owned(), "".to_owned()]);
    assert_eq!(empty.marker_row, 1);
    assert_eq!(empty.cursor_row, 1);

    let single = dialog_text_viewport_at("ship it", 12, "ship it".len());
    assert_eq!(
        single.rows,
        ["".to_owned(), "ship it".to_owned(), "".to_owned()]
    );
    assert_eq!(single.marker_row, 1);
    assert_eq!(single.cursor_row, 1);

    let wrapped =
        dialog_text_viewport_at("alpha beta gamma delta", 12, "alpha beta gamma delta".len());
    assert_eq!(
        wrapped.rows,
        [
            "alpha beta".to_owned(),
            "gamma delta".to_owned(),
            "".to_owned()
        ]
    );
    assert_eq!(wrapped.marker_row, 0);
    assert_eq!(wrapped.cursor_row, 1);

    let overflow =
        dialog_text_viewport_at("one\ntwo\nthree\nfour", 12, "one\ntwo\nthree\nfour".len());
    assert_eq!(
        overflow.rows,
        ["two".to_owned(), "three".to_owned(), "four".to_owned()]
    );
    assert_eq!(overflow.marker_row, 0);
    assert_eq!(overflow.cursor_row, 2);
}

#[test]
fn composer_caret_blink_is_deterministic() {
    let epoch = Instant::now();

    assert!(composer_caret_visible(epoch, epoch));
    assert!(composer_caret_visible(
        epoch,
        epoch + Duration::from_millis(499)
    ));
    assert!(!composer_caret_visible(
        epoch,
        epoch + Duration::from_millis(500)
    ));
    assert!(!composer_caret_visible(
        epoch,
        epoch + Duration::from_millis(999)
    ));
    assert!(composer_caret_visible(
        epoch,
        epoch + Duration::from_millis(1000)
    ));
}

#[test]
fn empty_composer_keeps_hint_column_when_caret_blinks_or_focus_changes() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let epoch = Instant::now();
    app.composer.caret_epoch = epoch;

    let (buffer, visible_cursor, visible_cursor_position) =
        render_to_backend_state(&mut app, 100, 20);
    let text = buffer_to_text(&buffer);
    let composer = app.layout.composer.unwrap();
    let prompt_area = rendered_composer_prompt_area(&app);
    let lines = text.lines().collect::<Vec<_>>();
    let visible_line = lines[prompt_area.y.saturating_add(1) as usize];

    app.composer.caret_epoch = epoch - Duration::from_millis(500);
    let (buffer, blink_hidden_cursor, _) = render_to_backend_state(&mut app, 100, 20);
    let text = buffer_to_text(&buffer);
    let lines = text.lines().collect::<Vec<_>>();
    let blink_hidden_line = lines[prompt_area.y.saturating_add(1) as usize];

    app.terminal_focused = false;
    let (buffer, unfocused_cursor, _) = render_to_backend_state(&mut app, 100, 20);
    let text = buffer_to_text(&buffer);
    let lines = text.lines().collect::<Vec<_>>();
    let unfocused_line = lines[prompt_area.y.saturating_add(1) as usize];

    let visible_hint_column = visible_line.find("Ask Forgra").unwrap();
    assert_eq!(
        blink_hidden_line.find("Ask Forgra"),
        Some(visible_hint_column)
    );
    assert_eq!(unfocused_line.find("Ask Forgra"), Some(visible_hint_column));

    assert!(visible_line.contains(">  Ask Forgra to work on this repository"));
    assert!(blink_hidden_line.contains(">  Ask Forgra to work on this repository"));
    assert!(unfocused_line.contains(">  Ask Forgra to work on this repository"));
    assert!(!visible_line.contains('|'));
    assert!(!visible_line.contains("Ask Forgra to work on this repository|"));
    assert!(visible_cursor);
    assert_eq!(
        visible_cursor_position,
        (
            composer
                .x
                .saturating_add(COMPOSER_PROMPT_PREFIX_WIDTH as u16),
            prompt_area.y.saturating_add(1)
        )
    );
    assert!(!blink_hidden_cursor);
    assert!(!unfocused_cursor);
}

#[test]
fn terminal_focus_events_update_focus_state_and_reset_caret() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();

    app.handle_terminal_focus_lost();
    assert!(!app.terminal_focused);

    let old_epoch = Instant::now() - Duration::from_secs(10);
    app.composer.caret_epoch = old_epoch;
    app.handle_terminal_focus_gained();

    assert!(app.terminal_focused);
    assert!(app.composer.caret_epoch > old_epoch);
}

#[test]
fn composer_chip_styles_use_semantic_colors_and_focus_modifiers() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.composer.mode = ComposerMode::Interactive;

    let buffer = render_to_buffer(&mut app, 120, 20);
    for (chip, expected_fg) in [
        (ComposerChip::Mode, app.palette.accent),
        (ComposerChip::Target, app.palette.renamed),
        (ComposerChip::Preset, app.palette.skipped),
        (ComposerChip::Model, app.palette.warning),
        (ComposerChip::Effort, app.palette.success),
    ] {
        let (fg, bg, modifier) = composer_chip_cell_style(&buffer, &app, chip);
        assert_eq!(fg, expected_fg);
        assert_eq!(bg, Color::Reset);
        assert!(!modifier.contains(Modifier::BOLD));
        assert!(!modifier.contains(Modifier::UNDERLINED));
    }

    for (focus, chip, expected_fg) in [
        (ComposerFocus::Mode, ComposerChip::Mode, app.palette.accent),
        (
            ComposerFocus::Target,
            ComposerChip::Target,
            app.palette.renamed,
        ),
        (
            ComposerFocus::Preset,
            ComposerChip::Preset,
            app.palette.skipped,
        ),
        (
            ComposerFocus::Model,
            ComposerChip::Model,
            app.palette.warning,
        ),
        (
            ComposerFocus::Effort,
            ComposerChip::Effort,
            app.palette.success,
        ),
    ] {
        app.composer.focus = focus;
        let buffer = render_to_buffer(&mut app, 120, 20);
        let (fg, bg, modifier) = composer_chip_cell_style(&buffer, &app, chip);

        assert_eq!(fg, expected_fg);
        assert_eq!(bg, Color::Reset);
        assert_ne!(bg, app.palette.selection_bg);
        assert!(modifier.contains(Modifier::BOLD));
        assert!(modifier.contains(Modifier::UNDERLINED));
    }
}

#[test]
fn composer_prompt_background_is_limited_to_prompt_rows() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();

    let buffer = render_to_buffer(&mut app, 100, 20);
    let prompt_area = rendered_composer_prompt_area(&app);

    for x in prompt_area.x..prompt_area.x.saturating_add(prompt_area.width) {
        assert_eq!(buffer[(x, prompt_area.y)].bg, app.palette.composer_bg);
        assert_eq!(
            buffer[(x, prompt_area.y.saturating_add(1))].bg,
            app.palette.composer_bg
        );
        assert_eq!(
            buffer[(x, prompt_area.y.saturating_add(2))].bg,
            app.palette.composer_bg
        );
        assert_eq!(
            buffer[(x, prompt_area.y.saturating_sub(1))].bg,
            Color::Reset
        );
    }
}

#[test]
fn workflow_composer_header_omits_target_path_suffix() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.target_input = root.join("target-repo").to_string();

    let text = render_to_text(&mut app, 120, 20);
    let composer = app.layout.composer.unwrap();
    let lines = text.lines().collect::<Vec<_>>();
    let header_line = lines[composer.y as usize];

    assert!(header_line.contains("Workflow: plan_implement_review"));
    assert!(!header_line.contains("[Workflow]"));
    assert!(!header_line.contains("[plan_implement_review]"));
    assert!(!header_line.contains("Model:"));
    assert!(!header_line.contains("Effort:"));
    assert!(!header_line.contains("target-repo"));
}

#[test]
fn workflow_composer_graph_preview_uses_catalog_prompt_id() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let workflow_id = app.composer.workflow_id.clone();
    app.composer.prompt = "typed composer task".to_owned();

    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    assert_eq!(
        graph.step("plan").unwrap().prompt_catalog_id,
        "workflow.plan_implement_review.plan"
    );
}

fn composer_workflow_preview_content_width_for_test(
    graph: &WorkflowGraph,
    layout: &ComposerWorkflowGraphLayout,
) -> usize {
    let mut width = layout.layout.width;
    if let Some(icon) = composer_workflow_final_automation_icon(graph, layout) {
        width = width.max(icon.x.saturating_add(icon.width));
    }
    width
}

fn composer_workflow_preview_strip_text(app: &TuiApp, text: &str) -> String {
    let preview = app.layout.composer_workflow_preview_area.unwrap();
    let lines = text.lines().collect::<Vec<_>>();
    (preview.y..preview.y.saturating_add(preview.height))
        .map(|y| lines[y as usize])
        .collect::<Vec<_>>()
        .join("\n")
}

fn terminal_width_for_composer_workflow_preview_content(
    app: &mut TuiApp,
    content_width: usize,
) -> u16 {
    const CALIBRATION_WIDTH: u16 = 260;
    render_to_text(app, CALIBRATION_WIDTH, 30);
    let preview = app.layout.composer_workflow_preview_area.unwrap();
    let non_preview_width =
        usize::from(CALIBRATION_WIDTH).saturating_sub(usize::from(preview.width));
    content_width
        .saturating_add(non_preview_width)
        .min(usize::from(u16::MAX)) as u16
}

#[test]
fn workflow_composer_renders_mermaid_preview_with_compact_labels() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();

    let workflow_id = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let layout = app.composer_workflow_graph_layout(&workflow_id, &graph);
    let git_node = layout
        .nodes
        .iter()
        .find(|node| node.step_id == "git")
        .unwrap();
    assert_eq!(layout.layout.direction, WorkflowGraphDirection::LeftToRight);
    assert!(layout.layout.source.contains("flowchart LR"));
    assert!(layout.layout.source.contains("S0[\""));
    assert!(layout.layout.source.contains("PLAN"));
    assert!(layout.layout.source.contains("Codex / gpt-5.6-sol / xhigh"));
    assert!(layout.layout.source.contains("S2[\""));
    assert!(layout.layout.source.contains("CHECKS"));
    assert!(layout.layout.source.contains("run checks"));
    assert!(layout.layout.source.contains("S4[\""));
    assert!(layout.layout.source.contains("GIT"));
    assert_eq!(git_node.detail, "Codex / gpt-5.6-sol / medium");
    assert_eq!(
        git_node
            .detail_segments
            .iter()
            .map(|segment| segment.field)
            .collect::<Vec<_>>(),
        vec![
            ComposerWorkflowDetailField::Harness,
            ComposerWorkflowDetailField::Model,
            ComposerWorkflowDetailField::Effort,
        ]
    );
    assert!(!layout.layout.source.contains("☑"));
    assert!(!layout.layout.source.contains("☐"));
    assert!(!layout.layout.source.contains("✓"));
    assert!(!layout.layout.source.contains("·"));
    assert!(layout.layout.source.contains("S0 -->|✋| S1"));
    assert!(layout.layout.source.contains("S2 -->|⚡| S3"));

    let text = render_to_text(&mut app, 260, 30);
    let composer = app.layout.composer.unwrap();
    let preview = app.layout.composer_workflow_preview_area.unwrap();
    let prompt = rendered_composer_prompt_area(&app);
    let lines = text.lines().collect::<Vec<_>>();
    let strip_text = (preview.y..preview.y.saturating_add(preview.height))
        .map(|y| lines[y as usize])
        .collect::<Vec<_>>()
        .join("\n");

    assert_eq!(composer.height, COMPOSER_WORKFLOW_HEIGHT);
    assert_eq!(preview.y, composer.y.saturating_add(1));
    assert_eq!(preview.height, COMPOSER_WORKFLOW_PREVIEW_ROWS);
    assert_eq!(
        prompt.y,
        composer
            .y
            .saturating_add(COMPOSER_HEADER_ROWS + COMPOSER_WORKFLOW_PREVIEW_ROWS)
    );
    for step_title in ["PLAN", "IMPLEMENT", "CHECKS", "REVIEW", "GIT"] {
        assert!(strip_text.contains(step_title), "missing {step_title}");
    }
    assert_eq!(strip_text.matches("✓").count(), graph.steps().len());
    assert!(!strip_text.contains("☑"));
    assert!(!strip_text.contains("☐"));
    assert!(!strip_text.contains("·"));
    assert!(strip_text.contains("✋"));
    assert!(strip_text.contains("⚡"));
    assert!(strip_text.contains("run checks"));
    assert!(!strip_text.contains("RUN CHECKS"));
    assert!(!strip_text.contains("H auto"));
    assert!(!strip_text.contains("●"));
    assert!(!strip_text.contains("[ ]"));
    assert!(!strip_text.contains("[x]"));
}

#[test]
fn workflow_composer_preview_uses_tight_labels_when_full_does_not_fit() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();

    let workflow_id = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let full = app.composer_workflow_graph_layout_with_density(
        &workflow_id,
        &graph,
        ComposerWorkflowLabelDensity::Full,
    );
    let tight = app.composer_workflow_graph_layout_with_density(
        &workflow_id,
        &graph,
        ComposerWorkflowLabelDensity::Tight,
    );
    let full_width = composer_workflow_preview_content_width_for_test(&graph, &full);
    let tight_width = composer_workflow_preview_content_width_for_test(&graph, &tight);
    assert!(tight_width < full_width);

    let terminal_width =
        terminal_width_for_composer_workflow_preview_content(&mut app, tight_width);
    let text = render_to_text(&mut app, terminal_width, 30);
    let preview = app.layout.composer_workflow_preview_area.unwrap();
    assert!(full_width > usize::from(preview.width));
    assert!(tight_width <= usize::from(preview.width));
    assert_eq!(app.composer.workflow_preview_scroll_x, 0);

    let strip_text = composer_workflow_preview_strip_text(&app, &text);
    assert!(strip_text.contains("Codex/gpt-5.6-sol/xhigh"));
    assert!(!strip_text.contains("Codex / gpt-5.6-sol / xhigh"));
    for step_title in ["PLAN", "IMPLEMENT", "CHECKS", "REVIEW", "GIT"] {
        assert!(strip_text.contains(step_title), "missing {step_title}");
    }
}

#[test]
fn workflow_composer_preview_uses_minimal_labels_and_title_menu_edits_hidden_harness() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();

    let workflow_id = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let tight = app.composer_workflow_graph_layout_with_density(
        &workflow_id,
        &graph,
        ComposerWorkflowLabelDensity::Tight,
    );
    let minimal = app.composer_workflow_graph_layout_with_density(
        &workflow_id,
        &graph,
        ComposerWorkflowLabelDensity::Minimal,
    );
    let tight_width = composer_workflow_preview_content_width_for_test(&graph, &tight);
    let minimal_width = composer_workflow_preview_content_width_for_test(&graph, &minimal);
    assert!(minimal_width < tight_width);

    let terminal_width =
        terminal_width_for_composer_workflow_preview_content(&mut app, minimal_width);
    let text = render_to_text(&mut app, terminal_width, 30);
    let preview = app.layout.composer_workflow_preview_area.unwrap();
    assert!(tight_width > usize::from(preview.width));
    assert!(minimal_width <= usize::from(preview.width));
    assert_eq!(app.composer.workflow_preview_scroll_x, 0);

    let strip_text = composer_workflow_preview_strip_text(&app, &text);
    assert!(strip_text.contains("gpt-5.6-sol/xhigh"));
    assert!(!strip_text.contains("Codex/gpt-5.6-sol/xhigh"));
    assert!(!strip_text.contains("Codex / gpt-5.6-sol / xhigh"));
    assert!(
        !app.layout
            .composer_workflow_field_hits
            .iter()
            .any(|hit| hit.step_id == "plan" && hit.field == ComposerWorkflowField::Harness)
    );

    let title = composer_workflow_title_hit(&app, "plan");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        title.area.x,
        title.area.y,
    ));
    let text = render_to_text(&mut app, terminal_width, 30);
    assert!(text.contains("Harness: Codex"));
    assert!(text.contains("Model: gpt-5.6-sol"));
    assert!(text.contains("Effort: xhigh"));

    let harness = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowTitleMenuEntry(0))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        harness.area.x,
        harness.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowHarness { ref step_id, .. }) if step_id == "plan"
    ));
}

#[test]
fn workflow_composer_git_node_uses_git_role_profile() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "commit": {
                    "harness": "claude",
                    "model": "sonnet-commit",
                    "effort": "high"
                },
                "resolver": {
                    "harness": "opencode",
                    "model": "resolver-model",
                    "effort": "xhigh"
                }
            },
            "roles": {
                "git": "commit",
                "git_conflict_resolution": "resolver"
            }
        }"#,
    );
    let app = test_app(root);

    let workflow_id = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let layout = app.composer_workflow_graph_layout(&workflow_id, &graph);
    let git_node = layout
        .nodes
        .iter()
        .find(|node| node.step_id == "git")
        .unwrap();
    let checks_node = layout
        .nodes
        .iter()
        .find(|node| node.step_id == "checks")
        .unwrap();

    assert_eq!(git_node.detail, "Claude / sonnet-commit / high");
    assert_eq!(checks_node.detail, "run checks");
    assert!(
        layout
            .layout
            .source
            .contains("Claude / sonnet-commit / high")
    );
    assert!(!layout.layout.source.contains("resolver-model"));
    assert_ne!(git_node.detail, "git");
}

#[test]
fn workflow_composer_git_node_uses_antigravity_diagram_label() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "commit": {
                    "harness": "antigravity",
                    "model": "Gemini 3.5 Flash",
                    "effort": "Medium"
                }
            },
            "roles": {
                "git": "commit"
            }
        }"#,
    );
    let app = test_app(root);

    let workflow_id = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let layout = app.composer_workflow_graph_layout(&workflow_id, &graph);
    let git_node = layout
        .nodes
        .iter()
        .find(|node| node.step_id == "git")
        .unwrap();

    assert_eq!(git_node.detail, "AGY / Gemini 3.5 Flash / Medium");
    assert!(
        layout
            .layout
            .source
            .contains("AGY / Gemini 3.5 Flash / Medium")
    );
    assert!(
        !layout
            .layout
            .source
            .contains("Antigravity / Gemini 3.5 Flash / Medium")
    );
}

#[test]
fn workflow_composer_connector_icons_follow_automation_overrides() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let workflow_id = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();

    let layout = app.composer_workflow_graph_layout(&workflow_id, &graph);
    assert!(layout.layout.source.contains("S0 -->|✋| S1"));
    assert!(layout.layout.source.contains("S2 -->|⚡| S3"));

    let overrides = app
        .workflow_overrides
        .entry(workflow_id.clone())
        .or_default();
    overrides.entry("plan".to_owned()).or_default().automation =
        Some(StepAutomationMode::Automatic);
    overrides.entry("checks".to_owned()).or_default().automation = Some(StepAutomationMode::Manual);

    let layout = app.composer_workflow_graph_layout(&workflow_id, &graph);
    assert!(layout.layout.source.contains("S0 -->|⚡| S1"));
    assert!(layout.layout.source.contains("S2 -->|✋| S3"));

    app.icon_mode = IconMode::Ascii;
    let ascii = app.composer_workflow_graph_layout(&workflow_id, &graph);
    assert!(ascii.layout.source.contains("S0 -->|A| S1"));
    assert!(ascii.layout.source.contains("S2 -->|M| S3"));
    assert!(ascii.layout.source.is_ascii());

    app.icon_mode = IconMode::Nerd;
    let nerd = app.composer_workflow_graph_layout(&workflow_id, &graph);
    assert!(nerd.layout.source.contains("S0 -->|⚡| S1"));
    assert!(nerd.layout.source.contains("S2 -->|✋| S3"));
}

#[test]
fn workflow_composer_automation_hits_follow_icon_modes() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let workflow_id = app.composer.workflow_id.clone();

    for (icon_mode, plan_icon, checks_icon, git_icon) in [
        (IconMode::Unicode, "✋", "⚡", "⚡"),
        (IconMode::Nerd, "✋", "⚡", "⚡"),
        (IconMode::Ascii, "M", "A", "A"),
    ] {
        app.icon_mode = icon_mode;
        app.workflow_overrides.clear();
        let buffer = render_to_buffer(&mut app, 260, 30);
        let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
        let layout = app.composer_workflow_graph_layout(&workflow_id, &graph);
        let hits = composer_workflow_field_hits(&app, ComposerWorkflowField::Automation);
        assert_eq!(hits.len(), layout.layout.edges.len() + 1);
        assert!(hits.iter().any(|hit| hit.step_id == "plan"));
        assert!(hits.iter().any(|hit| hit.step_id == "checks"));
        assert!(hits.iter().any(|hit| hit.step_id == "git"));

        let plan = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Automation);
        let checks = composer_workflow_field_hit(&app, "checks", ComposerWorkflowField::Automation);
        let git = composer_workflow_field_hit(&app, "git", ComposerWorkflowField::Automation);
        assert_eq!(
            buffer_row_text(&buffer, plan.area.y, plan.area.x, plan.area.width).trim_end(),
            plan_icon
        );
        assert_eq!(
            buffer_row_text(&buffer, checks.area.y, checks.area.x, checks.area.width).trim_end(),
            checks_icon
        );
        assert_eq!(
            buffer_row_text(&buffer, git.area.y, git.area.x, git.area.width).trim_end(),
            git_icon
        );

        let preview = app.layout.composer_workflow_preview_area.unwrap();
        let scroll_y = layout
            .layout
            .nodes
            .iter()
            .map(|node| node.y)
            .min()
            .unwrap_or(0);
        for hit in hits {
            let content_x = usize::from(hit.area.x.saturating_sub(preview.x))
                .saturating_add(app.composer.workflow_preview_scroll_x);
            let content_y =
                usize::from(hit.area.y.saturating_sub(preview.y)).saturating_add(scroll_y);
            assert!(
                !layout.layout.nodes.iter().any(|node| {
                    content_y >= node.y
                        && content_y < node.y.saturating_add(node.height)
                        && content_x >= node.x
                        && content_x < node.x.saturating_add(node.width)
                }),
                "automation hit for {} matched node text in {icon_mode:?}",
                hit.step_id
            );
        }
    }
}

#[test]
fn workflow_composer_final_automation_icon_is_declared_final_step_only() {
    let AppFixture {
        workspace: _workspace,
        app,
    } = AppFixture::new();
    let graph = WorkflowGraph::builder()
        .step(
            crate::workflows::types::Step::tool::<RunChecksResult>(
                "start",
                ToolSpec::RunChecks {
                    commands: Vec::new(),
                },
                Vec::new(),
                StepMode::ReadOnly,
            )
            .unwrap()
            .with_description("x"),
        )
        .step(
            crate::workflows::types::Step::tool::<RunChecksResult>(
                "left",
                ToolSpec::RunChecks {
                    commands: Vec::new(),
                },
                vec!["start".to_owned()],
                StepMode::ReadOnly,
            )
            .unwrap()
            .with_description("x"),
        )
        .step(
            crate::workflows::types::Step::tool::<RunChecksResult>(
                "right",
                ToolSpec::RunChecks {
                    commands: Vec::new(),
                },
                vec!["start".to_owned()],
                StepMode::ReadOnly,
            )
            .unwrap()
            .with_description("x"),
        )
        .final_step("left")
        .build()
        .unwrap();

    let layout = app.composer_workflow_graph_layout("branch_terminal", &graph);
    let icon = composer_workflow_final_automation_icon(&graph, &layout).unwrap();
    assert_eq!(icon.step_id, "left");

    let start_final_graph = crate::workflows::types::WorkflowGraph::builder()
        .steps(graph.steps().iter().cloned())
        .final_step("start")
        .build()
        .unwrap();
    let layout = app.composer_workflow_graph_layout("branch_terminal", &start_final_graph);
    assert!(composer_workflow_final_automation_icon(&start_final_graph, &layout).is_none());

    let no_final_graph =
        crate::workflows::types::WorkflowGraph::new(graph.steps().to_vec()).unwrap();
    let layout = app.composer_workflow_graph_layout("branch_terminal", &no_final_graph);
    assert!(composer_workflow_final_automation_icon(&no_final_graph, &layout).is_none());
}

#[test]
fn workflow_composer_connector_automation_click_toggles_and_clears_overrides() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let workflow_id = app.composer.workflow_id.clone();

    render_to_text(&mut app, 260, 30);
    let plan = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Automation);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        plan.area
            .x
            .saturating_add(plan.area.width)
            .saturating_add(1),
        plan.area.y,
    ));
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "plan"),
        None
    );

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        plan.area.x,
        plan.area.y,
    ));
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "plan"),
        Some(StepAutomationMode::Automatic)
    );

    render_to_text(&mut app, 260, 30);
    let plan = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Automation);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        plan.area.x,
        plan.area.y,
    ));
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "plan"),
        None
    );

    render_to_text(&mut app, 260, 30);
    let checks = composer_workflow_field_hit(&app, "checks", ComposerWorkflowField::Automation);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        checks.area.x,
        checks.area.y,
    ));
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "checks"),
        Some(StepAutomationMode::Manual)
    );

    render_to_text(&mut app, 260, 30);
    let checks = composer_workflow_field_hit(&app, "checks", ComposerWorkflowField::Automation);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        checks.area.x,
        checks.area.y,
    ));
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "checks"),
        None
    );

    render_to_text(&mut app, 260, 30);
    let git = composer_workflow_field_hit(&app, "git", ComposerWorkflowField::Automation);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        git.area.x,
        git.area.y,
    ));
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "git"),
        Some(StepAutomationMode::Manual)
    );

    render_to_text(&mut app, 260, 30);
    let git = composer_workflow_field_hit(&app, "git", ComposerWorkflowField::Automation);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        git.area.x,
        git.area.y,
    ));
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "git"),
        None
    );
}

#[test]
fn workflow_composer_checkbox_markers_follow_icon_mode_and_align_left() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let workflow_id = app.composer.workflow_id.clone();

    for (icon_mode, checked_marker, empty_marker) in [
        (IconMode::Ascii, "[x]", "[ ]"),
        (IconMode::Unicode, "✓", "·"),
        (IconMode::Nerd, "", ""),
    ] {
        app.icon_mode = icon_mode;
        app.workflow_overrides.clear();
        let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
        let layout = app.composer_workflow_graph_layout(&workflow_id, &graph);
        let checked_steps = ["plan", "checks", "git"];
        for step_id in checked_steps {
            let node = layout
                .nodes
                .iter()
                .find(|node| node.step_id == step_id)
                .unwrap();
            let step_index = graph
                .steps()
                .iter()
                .position(|step| step.id == step_id)
                .unwrap();
            let node_layout = layout
                .layout
                .nodes
                .iter()
                .find(|node| node.step_index == step_index)
                .unwrap();
            assert_composer_title_row_centered(node, checked_marker, step_id);
            assert_eq!(
                composer_workflow_marker_slot_x(node_layout, node),
                node_layout.x.saturating_add(2)
            );
        }
        assert!(!layout.layout.source.contains(checked_marker));
        let buffer = render_to_buffer(&mut app, 260, 30);
        let preview = app.layout.composer_workflow_preview_area.unwrap();
        let preview_text = (preview.y..preview.y.saturating_add(preview.height))
            .map(|y| buffer_row_text(&buffer, y, preview.x, preview.width))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            preview_text.matches(checked_marker).count(),
            graph.steps().len(),
            "{preview_text:?}"
        );
        for step_id in checked_steps {
            assert!(
                preview_text.contains(&step_id.to_ascii_uppercase()),
                "missing checked title {step_id:?} in {preview_text:?}"
            );
            let hit = composer_workflow_field_hit(&app, step_id, ComposerWorkflowField::Bypass);
            assert_eq!(
                buffer_row_text(&buffer, hit.area.y, hit.area.x, hit.area.width),
                checked_marker
            );
        }
        let harness = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Harness);
        let model = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Model);
        let effort = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Effort);
        let git_harness = composer_workflow_field_hit(&app, "git", ComposerWorkflowField::Harness);
        let git_model = composer_workflow_field_hit(&app, "git", ComposerWorkflowField::Model);
        let git_effort = composer_workflow_field_hit(&app, "git", ComposerWorkflowField::Effort);
        assert_eq!(
            buffer_row_text(&buffer, harness.area.y, harness.area.x, harness.area.width),
            "Codex"
        );
        assert_eq!(
            buffer_row_text(&buffer, model.area.y, model.area.x, model.area.width),
            "gpt-5.6-sol"
        );
        assert_eq!(
            buffer_row_text(&buffer, effort.area.y, effort.area.x, effort.area.width),
            "xhigh"
        );
        assert_eq!(
            buffer_row_text(
                &buffer,
                git_harness.area.y,
                git_harness.area.x,
                git_harness.area.width
            ),
            "Codex"
        );
        assert_eq!(
            buffer_row_text(
                &buffer,
                git_model.area.y,
                git_model.area.x,
                git_model.area.width
            ),
            "gpt-5.6-sol"
        );
        assert_eq!(
            buffer_row_text(
                &buffer,
                git_effort.area.y,
                git_effort.area.x,
                git_effort.area.width
            ),
            "medium"
        );

        app.workflow_overrides
            .entry(workflow_id.clone())
            .or_default()
            .entry("plan".to_owned())
            .or_default()
            .bypass = true;
        let layout = app.composer_workflow_graph_layout(&workflow_id, &graph);
        let plan = layout
            .nodes
            .iter()
            .find(|node| node.step_id == "plan")
            .unwrap();
        let plan_layout = layout
            .layout
            .nodes
            .iter()
            .find(|node| node.step_index == 0)
            .unwrap();
        assert_composer_title_row_centered(plan, empty_marker, "plan");
        assert_eq!(
            composer_workflow_marker_slot_x(plan_layout, plan),
            plan_layout.x.saturating_add(2)
        );
        assert!(!layout.layout.source.contains(empty_marker));
        let buffer = render_to_buffer(&mut app, 260, 30);
        let preview = app.layout.composer_workflow_preview_area.unwrap();
        let preview_text = (preview.y..preview.y.saturating_add(preview.height))
            .map(|y| buffer_row_text(&buffer, y, preview.x, preview.width))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            preview_text.matches(empty_marker).count(),
            1,
            "{preview_text:?}"
        );
        assert!(
            preview_text.contains("PLAN"),
            "missing unchecked title in {preview_text:?}"
        );
        let hit = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Bypass);
        assert_eq!(
            buffer_row_text(&buffer, hit.area.y, hit.area.x, hit.area.width),
            empty_marker
        );
    }
}

#[test]
fn workflow_composer_preview_scroll_reveals_later_steps() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let workflow_id = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let minimal = app.composer_workflow_graph_layout_with_density(
        &workflow_id,
        &graph,
        ComposerWorkflowLabelDensity::Minimal,
    );
    let minimal_width = composer_workflow_preview_content_width_for_test(&graph, &minimal);
    let preview_content_width = minimal_width.saturating_sub(30).max(40);
    let render_width =
        terminal_width_for_composer_workflow_preview_content(&mut app, preview_content_width);

    let initial = render_to_text(&mut app, render_width, 24);
    let preview = app.layout.composer_workflow_preview_area.unwrap();
    assert!(minimal_width > usize::from(preview.width));
    let initial_lines = initial.lines().collect::<Vec<_>>();
    let initial_strip = (preview.y..preview.y.saturating_add(preview.height))
        .map(|y| initial_lines[y as usize])
        .collect::<Vec<_>>()
        .join("\n");
    assert!(initial_strip.contains("PLAN"));
    assert!(!initial_strip.contains("GIT"));

    for _ in 0..20 {
        app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, preview.x, preview.y));
    }
    let scrolled_buffer = render_to_buffer(&mut app, render_width, 24);
    let preview = app.layout.composer_workflow_preview_area.unwrap();
    let scrolled_strip = (preview.y..preview.y.saturating_add(preview.height))
        .map(|y| buffer_row_text(&scrolled_buffer, y, preview.x, preview.width))
        .collect::<Vec<_>>()
        .join("\n");

    assert!(app.composer.workflow_preview_scroll_x > 0);
    assert!(scrolled_strip.contains("GIT"));
    let git = composer_workflow_field_hit(&app, "git", ComposerWorkflowField::Automation);
    assert_eq!(
        buffer_row_text(&scrolled_buffer, git.area.y, git.area.x, git.area.width).trim_end(),
        "⚡"
    );
}

#[test]
fn workflow_composer_skipped_node_uses_empty_checkbox_affordance_and_muted_text() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.icon_mode = IconMode::Unicode;
    app.palette.accent = Color::Rgb(10, 20, 30);
    app.palette.success = Color::Rgb(40, 50, 60);
    app.palette.skipped = Color::Rgb(90, 91, 92);

    let active_buffer = render_to_buffer(&mut app, 160, 24);
    let active_bypass_hit =
        composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Bypass);
    assert_eq!(
        active_buffer[(active_bypass_hit.area.x, active_bypass_hit.area.y)].symbol(),
        "✓"
    );
    assert_eq!(
        active_buffer[(active_bypass_hit.area.x, active_bypass_hit.area.y)].fg,
        app.palette.success
    );

    app.workflow_overrides
        .entry(app.composer.workflow_id.clone())
        .or_default()
        .entry("plan".to_owned())
        .or_default()
        .bypass = true;

    let workflow_id = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let layout = app.composer_workflow_graph_layout(&workflow_id, &graph);
    let plan = layout
        .nodes
        .iter()
        .find(|node| node.step_id == "plan")
        .unwrap();
    assert_eq!(plan.marker_text, "·");
    assert!(!plan.title.contains("·"));
    assert!(
        plan.title
            .chars()
            .take(plan.marker_width)
            .all(|ch| ch == ' ')
    );
    assert!(!layout.layout.source.contains("✓"));
    assert!(!layout.layout.source.contains("·"));
    assert!(layout.layout.source.contains("class S0 composerSkipped"));
    assert!(
        layout
            .layout
            .source
            .contains("classDef composerSkipped stroke:")
    );
    assert!(
        !layout
            .layout
            .source
            .contains("classDef composerSkipped fill:")
    );

    let buffer = render_to_buffer(&mut app, 160, 24);
    let bypass_hit = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Bypass);
    let harness_hit = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Harness);
    let preview = app.layout.composer_workflow_preview_area.unwrap();

    assert_eq!(buffer[(preview.x, preview.y)].fg, app.palette.skipped);
    assert_eq!(buffer[(preview.x, preview.y)].bg, Color::Reset);
    assert_eq!(buffer[(bypass_hit.area.x, bypass_hit.area.y)].symbol(), "·");
    assert_eq!(
        buffer[(bypass_hit.area.x, bypass_hit.area.y)].fg,
        app.palette.accent
    );
    assert_eq!(
        buffer[(bypass_hit.area.x, bypass_hit.area.y)].bg,
        Color::Reset
    );
    assert_eq!(
        buffer[(harness_hit.area.x, harness_hit.area.y)].fg,
        app.palette.skipped
    );
    assert_eq!(
        buffer[(harness_hit.area.x, harness_hit.area.y)].bg,
        Color::Reset
    );
}

#[test]
fn workflow_composer_header_segments_open_mode_and_target_selectors() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    render_to_text(&mut app, 120, 24);

    let mode = composer_control_hit(&app, ComposerChip::Mode);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        mode.x_start,
        mode.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::Mode { .. })
    ));

    render_to_text(&mut app, 120, 24);
    let target = composer_control_hit(&app, ComposerChip::Target);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        target.x_start,
        target.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::Target { .. })
    ));
}

#[test]
fn workflow_composer_step_fields_open_popovers_and_skip_persists() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    render_to_text(&mut app, 260, 24);
    let workflow_id = app.composer.workflow_id.clone();

    let bypass = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Bypass);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        bypass
            .area
            .x
            .saturating_add(bypass.area.width)
            .saturating_add(1),
        bypass.area.y,
    ));
    assert!(
        !app.workflow_overrides
            .get(&workflow_id)
            .and_then(|steps| steps.get("plan"))
            .is_some_and(|override_config| override_config.bypass)
    );

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        bypass.area.x,
        bypass.area.y,
    ));
    assert!(
        app.workflow_overrides
            .get(&workflow_id)
            .and_then(|steps| steps.get("plan"))
            .is_some_and(|override_config| override_config.bypass)
    );
    assert!(
        app.workflow_options(&workflow_id)
            .bypass_steps()
            .contains("plan")
    );

    render_to_text(&mut app, 260, 24);
    let bypass = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Bypass);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        bypass.area.x,
        bypass.area.y,
    ));
    assert!(
        !app.workflow_overrides
            .get(&workflow_id)
            .and_then(|steps| steps.get("plan"))
            .is_some_and(|override_config| override_config.bypass)
    );
    assert!(
        !app.workflow_options(&workflow_id)
            .bypass_steps()
            .contains("plan")
    );

    render_to_text(&mut app, 260, 24);
    let harness = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Harness);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        harness.area.x,
        harness.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowHarness { ref step_id, .. }) if step_id == "plan"
    ));

    render_to_text(&mut app, 260, 24);
    let model = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Model);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        model.area.x,
        model.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowModel {
            ref step_id,
            ref value,
            selected_entry: Some(0),
        }) if step_id == "plan" && value == "gpt-5.6-sol"
    ));
    let picker = render_to_text(&mut app, 260, 24);
    assert!(picker.contains("gpt-5.6-sol"));

    render_to_text(&mut app, 260, 24);
    let effort = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Effort);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        effort.area.x,
        effort.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowEffort {
            ref step_id,
            ref value,
            selected_entry: Some(1),
        }) if step_id == "plan" && value == "medium"
    ));
    let picker = render_to_text(&mut app, 260, 24);
    assert!(picker.contains("medium"));

    app.composer.popover = None;
    render_to_text(&mut app, 260, 30);
    let harness = composer_workflow_field_hit(&app, "git", ComposerWorkflowField::Harness);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        harness.area.x,
        harness.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowHarness { ref step_id, .. }) if step_id == "git"
    ));

    app.composer.popover = None;
    render_to_text(&mut app, 260, 30);
    let model = composer_workflow_field_hit(&app, "git", ComposerWorkflowField::Model);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        model.area.x,
        model.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowModel {
            ref step_id,
            ref value,
            selected_entry: Some(0),
        }) if step_id == "git" && value == "gpt-5.6-sol"
    ));

    app.composer.popover = None;
    render_to_text(&mut app, 260, 30);
    let effort = composer_workflow_field_hit(&app, "git", ComposerWorkflowField::Effort);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        effort.area.x,
        effort.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowEffort {
            ref step_id,
            ref value,
            selected_entry: Some(1),
        }) if step_id == "git" && value == "medium"
    ));
}

#[test]
fn workflow_composer_diagram_harness_selection_persists_antigravity_defaults() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let workflow_id = app.composer.workflow_id.clone();
    app.workflow_overrides
        .entry(workflow_id.clone())
        .or_default()
        .entry("plan".to_owned())
        .or_default()
        .model = Some("stale-model".to_owned());

    app.composer.popover = Some(ComposerPopover::WorkflowHarness {
        step_id: "plan".to_owned(),
        selected: 2,
    });
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(
        app.composer.popover.is_none(),
        "keyboard Enter should still close workflow pickers"
    );

    let override_config = app
        .workflow_overrides
        .get(&workflow_id)
        .and_then(|steps| steps.get("plan"))
        .unwrap();
    assert_eq!(override_config.harness, Some(HarnessKind::Antigravity));
    assert_eq!(override_config.model.as_deref(), Some("Gemini 3.5 Flash"));
    assert_eq!(override_config.effort.as_deref(), Some("Medium"));

    let buffer = render_to_buffer(&mut app, 220, 30);
    let harness = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Harness);
    let model = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Model);
    let effort = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Effort);
    assert_eq!(
        buffer_row_text(&buffer, harness.area.y, harness.area.x, harness.area.width),
        "AGY"
    );
    assert_eq!(
        buffer_row_text(&buffer, model.area.y, model.area.x, model.area.width),
        "Gemini 3.5 Flash"
    );
    assert_eq!(
        buffer_row_text(&buffer, effort.area.y, effort.area.x, effort.area.width),
        "Medium"
    );
}

#[test]
fn workflow_composer_diagram_picker_mouse_clicks_commit_and_stay_open() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let workflow_id = app.composer.workflow_id.clone();

    render_to_text(&mut app, 260, 30);
    let harness = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Harness);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        harness.area.x,
        harness.area.y,
    ));
    render_to_text(&mut app, 260, 30);
    let antigravity = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowHarnessEntry(2))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        antigravity.area.x,
        antigravity.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowHarness {
            ref step_id,
            selected: 2,
        }) if step_id == "plan"
    ));
    let override_config = app
        .workflow_overrides
        .get(&workflow_id)
        .and_then(|steps| steps.get("plan"))
        .unwrap();
    assert_eq!(override_config.harness, Some(HarnessKind::Antigravity));
    assert_eq!(override_config.model.as_deref(), Some("Gemini 3.5 Flash"));
    assert_eq!(override_config.effort.as_deref(), Some("Medium"));

    let buffer = render_to_buffer(&mut app, 260, 30);
    let harness = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Harness);
    let model = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Model);
    let effort = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Effort);
    assert_eq!(
        buffer_row_text(&buffer, harness.area.y, harness.area.x, harness.area.width),
        "AGY"
    );
    assert_eq!(
        buffer_row_text(&buffer, model.area.y, model.area.x, model.area.width),
        "Gemini 3.5 Flash"
    );
    assert_eq!(
        buffer_row_text(&buffer, effort.area.y, effort.area.x, effort.area.width),
        "Medium"
    );

    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let step = graph.step("plan").unwrap();
    let model_entries = app.workflow_model_entries_for_step(&workflow_id, step);
    let model_index = model_entries
        .iter()
        .position(|entry| entry.value == "Gemini 3.1 Pro")
        .unwrap();
    let model_value = model_entries[model_index].value.clone();

    app.composer.popover = None;
    render_to_text(&mut app, 260, 30);
    let model = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Model);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        model.area.x,
        model.area.y,
    ));
    render_to_text(&mut app, 260, 30);
    let model_entry = popover_hit(&app, |kind| {
        matches!(
            kind,
            PopoverHitKind::ComposerWorkflowModelEntry(index) if *index == model_index
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        model_entry.area.x,
        model_entry.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowModel {
            ref step_id,
            ref value,
            selected_entry: Some(index),
        }) if step_id == "plan" && value == &model_value && index == model_index
    ));
    assert_eq!(
        app.workflow_overrides
            .get(&workflow_id)
            .and_then(|steps| steps.get("plan"))
            .and_then(|override_config| override_config.model.as_deref()),
        Some(model_value.as_str())
    );
    let buffer = render_to_buffer(&mut app, 260, 30);
    let model = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Model);
    assert_eq!(
        buffer_row_text(&buffer, model.area.y, model.area.x, model.area.width).trim_end(),
        model_value
    );

    let effort_entries = app.workflow_effort_entries_for_step(&workflow_id, step);
    let effort_index = effort_entries
        .iter()
        .position(|entry| entry.value == "High")
        .unwrap();
    let effort_value = effort_entries[effort_index].value.clone();

    app.composer.popover = None;
    render_to_text(&mut app, 260, 30);
    let effort = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Effort);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        effort.area.x,
        effort.area.y,
    ));
    render_to_text(&mut app, 260, 30);
    let effort_entry = popover_hit(&app, |kind| {
        matches!(
            kind,
            PopoverHitKind::ComposerWorkflowEffortEntry(index) if *index == effort_index
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        effort_entry.area.x,
        effort_entry.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowEffort {
            ref step_id,
            ref value,
            selected_entry: Some(index),
        }) if step_id == "plan" && value == &effort_value && index == effort_index
    ));
    assert_eq!(
        app.workflow_overrides
            .get(&workflow_id)
            .and_then(|steps| steps.get("plan"))
            .and_then(|override_config| override_config.effort.as_deref()),
        Some(effort_value.as_str())
    );
    let buffer = render_to_buffer(&mut app, 260, 30);
    let effort = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Effort);
    assert_eq!(
        buffer_row_text(&buffer, effort.area.y, effort.area.x, effort.area.width).trim_end(),
        effort_value
    );
}

#[test]
fn workflow_composer_step_title_hit_opens_menu_without_stealing_inline_fields() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    render_to_text(&mut app, 260, 24);
    let workflow_id = app.composer.workflow_id.clone();

    let title = composer_workflow_title_hit(&app, "plan");
    let bypass = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Bypass);
    let harness = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Harness);

    assert_eq!(title.area.y, bypass.area.y);
    assert!(title.area.x > bypass.area.x.saturating_add(bypass.area.width));
    assert_ne!(title.area.y, harness.area.y);

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        title.area.x,
        title.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowTitleMenu { ref step_id, .. }) if step_id == "plan"
    ));

    app.composer.popover = None;
    render_to_text(&mut app, 260, 24);
    let harness = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Harness);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        harness.area.x,
        harness.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowHarness { ref step_id, .. }) if step_id == "plan"
    ));

    app.composer.popover = None;
    render_to_text(&mut app, 260, 24);
    let bypass = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Bypass);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        bypass.area.x,
        bypass.area.y,
    ));
    assert!(
        app.workflow_overrides
            .get(&workflow_id)
            .and_then(|steps| steps.get("plan"))
            .is_some_and(|override_config| override_config.bypass)
    );
    assert!(!matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowTitleMenu { .. })
    ));
}

#[test]
fn workflow_composer_step_title_menu_renders_profile_fields_and_non_inline_fields() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    render_to_text(&mut app, 180, 24);

    let title = composer_workflow_title_hit(&app, "plan");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        title.area.x,
        title.area.y,
    ));
    let text = render_to_text(&mut app, 180, 24);

    assert!(!text.contains("Automation:"));
    assert!(!text.contains("Reset automation"));
    assert!(!text.contains("Strategy:"));
    assert!(text.contains("Harness: Codex"));
    assert!(text.contains("Model: gpt-5.6-sol"));
    assert!(text.contains("Effort: xhigh"));
    assert!(text.contains("Skill:"));
    assert!(!text.contains("bypass"));
    assert!(!text.contains("profile"));

    let skill = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowTitleMenuEntry(3))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        skill.area.x,
        skill.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowSkill { ref step_id, .. }) if step_id == "plan"
    ));
}

#[test]
fn workflow_composer_skill_picker_mouse_click_commits_and_stays_open() {
    let (_temp, root) = temp_root();
    let skill_dir = root.join(".agents/skills/test-skill");
    fs::create_dir_all(&skill_dir).unwrap();
    fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: test-skill\n---\nUse this test skill.\n",
    )
    .unwrap();
    let mut app = test_app(root);
    let workflow_id = app.composer.workflow_id.clone();

    render_to_text(&mut app, 180, 24);
    let title = composer_workflow_title_hit(&app, "plan");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        title.area.x,
        title.area.y,
    ));
    render_to_text(&mut app, 180, 24);
    let skill_row = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowTitleMenuEntry(3))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        skill_row.area.x,
        skill_row.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowSkill { ref step_id, .. }) if step_id == "plan"
    ));

    let skill_index = app
        .workflow_skill_entries()
        .iter()
        .position(|entry| entry.choice == WorkflowSkillChoice::Skill("test-skill".to_owned()))
        .unwrap();
    render_to_text(&mut app, 180, 24);
    let skill = popover_hit(&app, |kind| {
        matches!(
            kind,
            PopoverHitKind::ComposerWorkflowSkillEntry(index) if *index == skill_index
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        skill.area.x,
        skill.area.y,
    ));

    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowSkill {
            ref step_id,
            selected,
        }) if step_id == "plan" && selected == skill_index
    ));
    assert_eq!(
        app.workflow_overrides
            .get(&workflow_id)
            .and_then(|steps| steps.get("plan"))
            .and_then(|override_config| override_config.skill.as_ref()),
        Some(&StepSkillOverride::Skill("test-skill".to_owned()))
    );

    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(
        app.composer.popover.is_none(),
        "keyboard Enter should still close the workflow skill picker"
    );
}

#[test]
fn workflow_composer_git_title_menu_mouse_clicks_keep_delivery_rows_open() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let workflow_id = app.composer.workflow_id.clone();
    app.github_settings.pr_mode = GitHubPrMode::DirectApply;
    app.remote_push_after_task_delivery = false;

    render_to_text(&mut app, 220, 30);
    let title = composer_workflow_title_hit(&app, "git");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        title.area.x,
        title.area.y,
    ));
    render_to_text(&mut app, 220, 30);

    let pr = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowTitleMenuEntry(5))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        pr.area.x,
        pr.area.y,
    ));
    assert_eq!(
        app.effective_workflow_git_delivery(&workflow_id),
        TaskDeliveryOptions::pull_request()
    );
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowTitleMenu {
            ref step_id,
            selected: 5,
        }) if step_id == "git"
    ));
    let text = render_to_text(&mut app, 220, 30);
    assert!(text.contains("Commit to: task branch"));
    assert!(text.contains("Push: on"));
    assert!(text.contains("PR: on"));

    let commit = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowTitleMenuEntry(3))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        commit.area.x,
        commit.area.y,
    ));
    assert_eq!(
        app.effective_workflow_git_delivery(&workflow_id),
        TaskDeliveryOptions::current_branch(true)
    );
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowTitleMenu {
            ref step_id,
            selected: 3,
        }) if step_id == "git"
    ));
    let text = render_to_text(&mut app, 220, 30);
    assert!(text.contains("Commit to: current branch"));
    assert!(text.contains("Push: on"));
    assert!(text.contains("PR: off"));

    let push = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowTitleMenuEntry(4))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        push.area.x,
        push.area.y,
    ));
    assert_eq!(
        app.effective_workflow_git_delivery(&workflow_id),
        TaskDeliveryOptions::current_branch(false)
    );
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowTitleMenu {
            ref step_id,
            selected: 4,
        }) if step_id == "git"
    ));
    let text = render_to_text(&mut app, 220, 30);
    assert!(text.contains("Commit to: current branch"));
    assert!(text.contains("Push: off"));
    assert!(text.contains("PR: off"));
}

#[test]
fn workflow_composer_git_title_menu_toggles_delivery_options() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let workflow_id = app.composer.workflow_id.clone();
    app.github_settings.pr_mode = GitHubPrMode::DirectApply;
    app.remote_push_after_task_delivery = false;
    let entries = app.composer_workflow_title_menu_entries_for_step_id("git");
    let entries = format!("{entries:?}");
    assert!(entries.contains("Harness: Codex"), "{entries}");
    assert!(entries.contains("Model: gpt-5.6-sol"), "{entries}");
    assert!(entries.contains("Effort: medium"), "{entries}");
    assert!(entries.contains("Commit to: current branch"), "{entries}");
    assert!(entries.contains("Push: off"), "{entries}");
    assert!(entries.contains("PR: off"), "{entries}");

    render_to_text(&mut app, 220, 30);
    let title = composer_workflow_title_hit(&app, "git");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        title.area.x,
        title.area.y,
    ));
    render_to_text(&mut app, 220, 30);

    let pr = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowTitleMenuEntry(5))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        pr.area.x,
        pr.area.y,
    ));
    let delivery = app.effective_workflow_git_delivery(&workflow_id);
    assert_eq!(delivery, TaskDeliveryOptions::pull_request());

    app.composer.popover = Some(ComposerPopover::WorkflowTitleMenu {
        step_id: "git".to_owned(),
        selected: 3,
    });
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let delivery = app.effective_workflow_git_delivery(&workflow_id);
    assert_eq!(
        delivery,
        TaskDeliveryOptions::current_branch(true),
        "switching back to current branch should disable PR but keep push on"
    );
    assert!(
        app.composer.popover.is_none(),
        "keyboard Enter should still close the workflow title menu"
    );

    app.composer.popover = Some(ComposerPopover::WorkflowTitleMenu {
        step_id: "git".to_owned(),
        selected: 5,
    });
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.effective_workflow_git_delivery(&workflow_id),
        TaskDeliveryOptions::pull_request()
    );

    app.composer.popover = Some(ComposerPopover::WorkflowTitleMenu {
        step_id: "git".to_owned(),
        selected: 4,
    });
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.effective_workflow_git_delivery(&workflow_id),
        TaskDeliveryOptions::task_branch(false),
        "turning push off should disable PR"
    );

    let config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(
        config["workflow_git_delivery"][workflow_id.as_str()]["branch_mode"],
        "task_branch"
    );
    assert_eq!(
        config["workflow_git_delivery"][workflow_id.as_str()]["push"],
        false
    );
    assert_eq!(
        config["workflow_git_delivery"][workflow_id.as_str()]["pull_request"],
        false
    );
}

#[test]
fn workflow_composer_step_title_menu_reset_rows_clear_overrides() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let workflow_id = app.composer.workflow_id.clone();
    let plan = app
        .workflow_overrides
        .entry(workflow_id.clone())
        .or_default()
        .entry("plan".to_owned())
        .or_default();
    plan.automation = Some(StepAutomationMode::Automatic);
    plan.skill = Some(StepSkillOverride::None);

    render_to_text(&mut app, 180, 24);
    let title = composer_workflow_title_hit(&app, "plan");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        title.area.x,
        title.area.y,
    ));
    let text = render_to_text(&mut app, 180, 24);
    assert!(!text.contains("Automation:"));
    assert!(!text.contains("Reset automation"));
    assert!(!text.contains("Reset strategy"));
    assert!(text.contains("Reset skill"));

    let reset_skill = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowTitleMenuEntry(4))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        reset_skill.area.x,
        reset_skill.area.y,
    ));

    let plan_override = app
        .workflow_overrides
        .get(&workflow_id)
        .and_then(|steps| steps.get("plan"))
        .unwrap();
    assert_eq!(
        plan_override.automation,
        Some(StepAutomationMode::Automatic)
    );
    assert_eq!(plan_override.skill, None);
    let config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert!(
        config["workflow_overrides"][workflow_id.as_str()]["plan"]
            .get("harness_strategy")
            .is_none()
    );
    assert_eq!(
        config["workflow_overrides"][workflow_id.as_str()]["plan"]["automation"],
        json!("auto")
    );
}

#[test]
fn workflow_composer_run_check_title_menu_edits_removes_adds_and_reports_invalid_commands() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let workflow_id = app.composer.workflow_id.clone();
    app.workflow_overrides
        .entry(workflow_id.clone())
        .or_default()
        .entry("checks".to_owned())
        .or_default()
        .commands = Some(vec![vec!["cargo".to_owned(), "test".to_owned()]]);

    render_to_text(&mut app, 260, 30);
    let title = composer_workflow_title_hit(&app, "checks");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        title.area.x,
        title.area.y,
    ));
    let buffer = render_to_buffer(&mut app, 260, 30);
    let text = buffer_to_text(&buffer);
    assert!(!text.contains("Automation:"));
    assert!(!text.contains("Reset automation"));
    assert!(text.contains("Command 1: cargo test"));
    assert!(!text.contains("Edit command 1"));
    assert!(!text.contains("Remove command 1"));
    assert!(text.contains("Add command"));

    let edit_command = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowTitleMenuEntry(0))
    });
    let delete_command = popover_hit(&app, |kind| {
        matches!(
            kind,
            PopoverHitKind::ComposerWorkflowTitleMenuTrailingAction(0)
        )
    });
    assert_eq!(delete_command.area.y, edit_command.area.y);
    let row_right = edit_command.area.x.saturating_add(edit_command.area.width);
    assert_eq!(
        delete_command
            .area
            .x
            .saturating_add(delete_command.area.width),
        row_right.saturating_sub(1)
    );
    let icon = composer_workflow_title_menu_delete_icon(app.icon_mode);
    let icon_width = UnicodeWidthStr::width(icon).max(1) as u16;
    assert_eq!(delete_command.area.width, icon_width);
    let icon_position =
        text_position_in_row(&buffer, icon, delete_command.area.y).expect("delete icon rendered");
    assert_eq!(icon_position.0, delete_command.area.x);
    assert_eq!(
        icon_position.0.saturating_add(icon_width),
        row_right.saturating_sub(1)
    );
    let right_padding_x = row_right.saturating_sub(1);
    assert_eq!(
        buffer[(right_padding_x, delete_command.area.y)].symbol(),
        " "
    );
    assert_eq!(buffer[icon_position].fg, app.palette.error);
    text_position_in_row(&buffer, "Command 1: cargo test", edit_command.area.y)
        .expect("command row label rendered");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        right_padding_x,
        delete_command.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowCommand {
            ref step_id,
            command_index: 0,
            ref value,
        }) if step_id == "checks" && value == "cargo test"
    ));

    app.composer.popover = Some(ComposerPopover::WorkflowCommand {
        step_id: "checks".to_owned(),
        command_index: 0,
        value: "cargo fmt".to_owned(),
    });
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.workflow_overrides
            .get(&workflow_id)
            .and_then(|steps| steps.get("checks"))
            .and_then(|override_config| override_config.commands.as_ref())
            .unwrap()[0],
        vec!["cargo".to_owned(), "fmt".to_owned()]
    );
    let config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(
        config["workflow_overrides"][workflow_id.as_str()]["checks"]["commands"][0],
        json!(["cargo", "fmt"])
    );

    render_to_text(&mut app, 260, 30);
    let title = composer_workflow_title_hit(&app, "checks");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        title.area.x,
        title.area.y,
    ));
    let buffer = render_to_buffer(&mut app, 260, 30);
    let remove_command = popover_hit(&app, |kind| {
        matches!(
            kind,
            PopoverHitKind::ComposerWorkflowTitleMenuTrailingAction(0)
        )
    });
    let icon_position =
        text_position_in_row(&buffer, icon, remove_command.area.y).expect("delete icon rendered");
    assert_eq!(icon_position.0, remove_command.area.x);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        icon_position.0,
        icon_position.1,
    ));
    assert!(
        app.workflow_overrides
            .get(&workflow_id)
            .and_then(|steps| steps.get("checks"))
            .and_then(|override_config| override_config.commands.as_ref())
            .is_some_and(Vec::is_empty)
    );
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowTitleMenu {
            ref step_id,
            selected: 0,
        }) if step_id == "checks"
    ));
    let text = render_to_text(&mut app, 260, 30);
    assert!(text.contains("Add command"));
    assert!(!text.contains("Remove command 1"));
    let add_command = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowTitleMenuEntry(0))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        add_command.area.x,
        add_command.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowAddCommand { ref step_id, .. }) if step_id == "checks"
    ));
    for ch in "cargo clippy".chars() {
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
    }
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.workflow_overrides
            .get(&workflow_id)
            .and_then(|steps| steps.get("checks"))
            .and_then(|override_config| override_config.commands.as_ref())
            .unwrap()
            .last()
            .unwrap(),
        &vec!["cargo".to_owned(), "clippy".to_owned()]
    );

    app.composer.popover = Some(ComposerPopover::WorkflowCommand {
        step_id: "checks".to_owned(),
        command_index: 0,
        value: "\"unterminated".to_owned(),
    });
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(
        app.error_message
            .as_deref()
            .unwrap()
            .contains("invalid command syntax")
    );
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowCommand { .. })
    ));
}

#[test]
fn interactive_composer_header_keeps_model_and_effort() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.composer.mode = ComposerMode::Interactive;

    let text = render_to_text(&mut app, 120, 20);
    let composer = app.layout.composer.unwrap();
    let lines = text.lines().collect::<Vec<_>>();
    let header_line = lines[composer.y as usize];

    assert!(header_line.contains("Interactive: Codex / Default / gpt-5.6-sol / high"));
    assert!(!header_line.contains("[Interactive]"));
    assert!(!header_line.contains("Model:"));
    assert!(!header_line.contains("Effort:"));
}

#[test]
fn interactive_composer_model_chip_uses_discovered_default_without_args() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.composer.mode = ComposerMode::Interactive;
    app.model_catalog = HarnessCatalog {
        harnesses: BTreeMap::from([(
            HarnessKind::Codex,
            HarnessCatalogEntry {
                models: vec![
                    HarnessModel {
                        value: "gpt-side".to_owned(),
                        display: None,
                        is_default: false,
                        context_window_tokens: None,
                        input_modalities: Vec::new(),
                        efforts: vec![],
                        default_effort: None,
                    },
                    HarnessModel {
                        value: "gpt-default".to_owned(),
                        display: Some("Default model".to_owned()),
                        is_default: true,
                        context_window_tokens: None,
                        input_modalities: Vec::new(),
                        efforts: vec![],
                        default_effort: None,
                    },
                ],
                fallback_efforts: vec![],
            },
        )]),
    };

    let text = render_to_text(&mut app, 120, 20);
    let composer = app.layout.composer.unwrap();
    let lines = text.lines().collect::<Vec<_>>();
    let header_line = lines[composer.y as usize];

    assert!(header_line.contains("gpt-default"));
    assert!(header_line.contains("Default"));
    assert!(header_line.contains("high"));
    assert_eq!(
        app.composer.active_target_config().harness_options(),
        HarnessOptions::default()
    );
    let options =
        app.interactive_harness_options(InteractiveHarness::Codex, InteractivePreset::Default);
    assert_eq!(options.model.as_deref(), Some("gpt-default"));
    assert_eq!(options.effort.as_deref(), Some("high"));
}

#[test]
fn interactive_composer_default_chips_fall_back_to_default_text() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.composer.mode = ComposerMode::Interactive;

    let text = render_to_text(&mut app, 120, 20);
    let composer = app.layout.composer.unwrap();
    let lines = text.lines().collect::<Vec<_>>();
    let header_line = lines[composer.y as usize];

    assert!(header_line.contains("Interactive: Codex / Default / gpt-5.6-sol / high"));
    assert_eq!(
        app.composer.active_target_config().harness_options(),
        HarnessOptions::default()
    );
    let options =
        app.interactive_harness_options(InteractiveHarness::Codex, InteractivePreset::Default);
    assert_eq!(options.model.as_deref(), Some("gpt-5.6-sol"));
    assert_eq!(options.effort.as_deref(), Some("high"));
}

#[test]
fn interactive_composer_codex_presets_use_role_default_efforts() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.composer.mode = ComposerMode::Interactive;

    app.composer.interactive_preset = InteractivePreset::Plan;
    let plan_text = render_to_text(&mut app, 120, 20);
    let composer = app.layout.composer.unwrap();
    let plan_header = plan_text.lines().nth(composer.y as usize).unwrap();
    assert!(plan_header.contains("Interactive: Codex / Plan / gpt-5.6-sol / xhigh"));
    let plan_options =
        app.interactive_harness_options(InteractiveHarness::Codex, InteractivePreset::Plan);
    assert_eq!(plan_options.effort.as_deref(), Some("xhigh"));

    app.composer.interactive_preset = InteractivePreset::Review;
    let review_text = render_to_text(&mut app, 120, 20);
    let composer = app.layout.composer.unwrap();
    let review_header = review_text.lines().nth(composer.y as usize).unwrap();
    assert!(review_header.contains("Interactive: Codex / Review / gpt-5.6-sol / xhigh"));
    let review_options =
        app.interactive_harness_options(InteractiveHarness::Codex, InteractivePreset::Review);
    assert_eq!(review_options.effort.as_deref(), Some("xhigh"));
}

#[test]
fn interactive_composer_antigravity_defaults_use_shared_static_catalog() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Antigravity;

    let text = render_to_text(&mut app, 140, 20);
    let composer = app.layout.composer.unwrap();
    let lines = text.lines().collect::<Vec<_>>();
    let header_line = lines[composer.y as usize];

    assert!(header_line.contains("Interactive: Antigravity / Default / Gemini 3.5 Flash / Medium"));
    let options = app
        .interactive_harness_options(InteractiveHarness::Antigravity, InteractivePreset::Default);
    assert_eq!(options.model.as_deref(), Some("Gemini 3.5 Flash"));
    assert_eq!(options.effort.as_deref(), Some("Medium"));
    assert_eq!(
        interactive_command_args(
            InteractiveHarness::Antigravity,
            &InteractiveLaunchOptions {
                prompt: String::new(),
                skill: None,
                preset: InteractivePreset::Default,
                harness_options: options,
                image_attachments: Vec::new(),
            },
        ),
        ["--model", "Gemini 3.5 Flash (Medium)"]
    );
}

#[test]
fn workflow_composer_run_options_include_step_overrides_without_role_overrides() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "planner": {
                    "harness": "claude",
                    "model": "sonnet",
                    "effort": "high"
                },
                "reviewer": {
                    "harness": "opencode",
                    "model": "opencode/gpt-5.5",
                    "effort": "none"
                }
            },
            "roles": {
                "plan": "planner",
                "review": "reviewer"
            }
        }"#,
    );
    let mut app = test_app(root);
    app.workflow_overrides
        .entry(app.composer.workflow_id.clone())
        .or_default()
        .insert(
            "plan".to_owned(),
            WorkflowNodeOverride {
                harness: Some(HarnessKind::Claude),
                model: Some("node-sonnet".to_owned()),
                effort: Some("max".to_owned()),
                approval_policy: Some(ApprovalPolicy::Auto),
                skill: None,
                commands: None,
                automation: None,
                bypass: true,
            },
        );
    let workflow_id = app.composer.workflow_id.clone();
    app.workflow_git_delivery
        .insert(workflow_id.clone(), TaskDeliveryOptions::task_branch(true));
    app.update_workflow_node_override(&workflow_id, "git", |override_config| {
        override_config.model = Some("git-commit-model".to_owned());
        override_config.effort = Some("high".to_owned());
    });

    let options = app.workflow_options(&workflow_id);

    assert!(options.role_override(HarnessRole::WorkflowPlan).is_none());
    assert!(options.role_override(HarnessRole::WorkflowReview).is_none());
    assert!(options.role_override(HarnessRole::Git).is_none());
    assert!(
        options
            .harness_override_for_step("plan")
            .is_some_and(
                |override_config| override_config.harness == Some(HarnessKind::Claude)
                    && override_config.model.as_deref() == Some("node-sonnet")
                    && override_config.effort.as_deref() == Some("max")
            )
    );
    assert!(
        options
            .harness_override_for_step("git")
            .is_some_and(|override_config| override_config.harness.is_none()
                && override_config.model.as_deref() == Some("git-commit-model")
                && override_config.effort.as_deref() == Some("high"))
    );
    assert!(options.bypass_steps().contains("plan"));
    assert_eq!(
        options.git_delivery().copied(),
        Some(TaskDeliveryOptions::task_branch(true))
    );
}

#[test]
fn workflow_composer_launch_snapshots_git_delivery_in_metadata_and_manifest() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();
    app.max_active_tasks = 0;
    let workflow_id = app.composer.workflow_id.clone();
    app.update_workflow_git_delivery(&workflow_id, |delivery| {
        *delivery = TaskDeliveryOptions::task_branch(true);
    });
    app.composer.prompt = "ship on task branch".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let active = app.active_tasks.values().next().unwrap();
    let metadata = read_active_task_metadata(active);
    assert_eq!(
        metadata.git_delivery,
        Some(TaskDeliveryOptions::task_branch(true))
    );
    let manifest =
        super::scheduler::read_tui_launch_manifest(active.task_dir.as_ref().unwrap()).unwrap();
    assert_eq!(
        manifest
            .workflow_options()
            .and_then(|options| options.git_delivery().copied()),
        Some(TaskDeliveryOptions::task_branch(true))
    );
}

#[tokio::test(flavor = "current_thread")]
async fn confirmed_composer_workflow_start_auto_opens_active_task_panel() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 140, 30);
    let pane_id = app.active_pane_id;
    app.focus_pane = FocusPane::Composer;
    app.composer.prompt = "implement this".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let task_key = *app.active_tasks.keys().next().unwrap();
    let active = app.active_tasks.get(&task_key).unwrap();
    let token = active.cancellation_token.clone();
    assert_eq!(app.active_pane_id, pane_id);
    assert_eq!(app.pane_tree.leaf_count(), 1);
    assert_eq!(active.tab_id, None);
    assert!(active.detached);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));
    assert_eq!(app.composer.prompt, "");
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    assert!(app.side_panel_visible);
    assert!(app.composer_visible());
    token.cancel();
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("Ask Forgra to work on this repository"));
    assert!(app.layout.side_panel.is_some());
    assert!(app.layout.composer.is_some());
}

#[tokio::test(flavor = "current_thread")]
async fn composer_workflow_start_runs_detached_in_background() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();
    let dashboard_id = app.active_tab_id().unwrap();
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 140, 30);
    app.split_active_pane_right();
    render_to_text(&mut app, 140, 30);
    let pane_count = app.pane_tree.leaf_count();
    assert_eq!(dashboard_tab_count(&app), 1);
    assert_ne!(app.active_pane_tab_id(), Some(dashboard_id));
    app.focus_pane = FocusPane::Composer;
    app.composer.prompt = "implement this".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let (task_key, active) = app.active_tasks.iter().next().unwrap();
    let task_key = *task_key;
    let token = active.cancellation_token.clone();
    assert_eq!(app.pane_tree.leaf_count(), pane_count);
    assert_eq!(dashboard_tab_count(&app), 1);
    assert_eq!(app.active_pane_tab_id(), Some(dashboard_id));
    assert_eq!(active.tab_id, None);
    assert!(active.detached);
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Active(task_key))
    );
    assert_eq!(app.main_view, MainView::Dashboard);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));
    assert_eq!(app.composer.prompt, "");
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    assert!(
        !app.tabs
            .iter()
            .any(|tab| matches!(tab.kind, MainTabKind::ActiveTask(_)))
    );

    app.open_active_task_tab();

    let active = app.active_tasks.get(&task_key).unwrap();
    assert!(active.tab_id.is_some());
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::ActiveTask(_))
    ));
    token.cancel();
}

#[test]
fn workflow_graph_layout_compacts_transitive_edges_and_hit_tests_nodes() {
    let graph = workflow_render_test_graph();

    let edges = compact_workflow_edges(&graph);
    assert_eq!(
        edges,
        vec![
            WorkflowGraphEdge { from: 0, to: 1 },
            WorkflowGraphEdge { from: 1, to: 2 },
        ]
    );

    let layout = workflow_graph_layout(&graph);
    let area = Rect {
        x: 3,
        y: 2,
        width: 40,
        height: layout.height as u16,
    };

    assert_eq!(layout.direction, WorkflowGraphDirection::TopDown);
    assert!(layout.source.contains("flowchart TD"));
    assert!(layout.source.contains("S0 -->|⚡| S1"));
    assert!(
        layout
            .lines
            .iter()
            .any(|line| line.spans.iter().any(|span| span.content.contains("PLAN")))
    );
    let first = &layout.nodes[0];
    let second = &layout.nodes[1];
    assert_eq!(
        workflow_graph_node_at(
            &layout,
            area,
            0,
            0,
            area.x + first.x as u16,
            area.y + first.y as u16
        ),
        Some(0)
    );
    assert_eq!(
        workflow_graph_node_at(
            &layout,
            area,
            0,
            0,
            area.x + second.x as u16,
            area.y + second.y as u16
        ),
        Some(1)
    );
    assert_eq!(
        workflow_graph_node_at(
            &layout,
            area,
            0,
            0,
            area.x,
            area.y.saturating_add(area.height)
        ),
        None
    );
    let (max_y, max_x) = workflow_graph_scroll_bounds(&layout, area);
    assert!(max_y <= layout.height);
    assert_eq!(max_x, 0);
}

#[test]
fn workflow_graph_layout_centers_top_down_single_lane_nodes() {
    let graph = workflow_single_lane_test_graph();
    let visuals = workflow_test_visuals(
        &graph,
        &[
            WorkflowNodeVisualState {
                selected: false,
                bypassed: false,
                overridden: false,
                automation: StepAutomationMode::Automatic,
            },
            WorkflowNodeVisualState {
                selected: false,
                bypassed: false,
                overridden: false,
                automation: StepAutomationMode::Automatic,
            },
            WorkflowNodeVisualState {
                selected: false,
                bypassed: false,
                overridden: false,
                automation: StepAutomationMode::Automatic,
            },
        ],
        IconMode::Ascii,
    );

    let layout = workflow_graph_layout_with(
        &graph,
        &visuals,
        WorkflowGraphDirection::TopDown,
        ThemePalette::default(),
        IconMode::Ascii,
    );

    let centers = layout
        .nodes
        .iter()
        .map(|node| node.x + node.width / 2)
        .collect::<Vec<_>>();
    assert_eq!(centers.len(), 3);
    assert!(
        centers.windows(2).all(|pair| pair[0] == pair[1]),
        "expected single-lane node centers to align: {centers:?}"
    );
    assert!(layout.source.contains("S0[\"IMPLEMENT\nT auto M\nx\"]"));
    assert!(layout.source.contains("S1[\"CHECKS\nT auto R\nx\"]"));
    assert!(layout.source.contains("S2[\"REVIEW\nT auto R\nx\"]"));
    assert!(layout.source.contains("S0 -->|A| S1"));
    assert!(layout.source.contains("S1 -->|A| S2"));
    assert!(layout.lines.iter().any(|line| {
        line.spans
            .iter()
            .any(|span| span.content.contains("IMPLEMENT"))
    }));
}

#[test]
fn workflow_graph_layout_keeps_branch_layers_uncentered() {
    let graph = workflow_branching_test_graph();
    let visuals = workflow_test_visuals(
        &graph,
        &[
            WorkflowNodeVisualState {
                selected: false,
                bypassed: false,
                overridden: false,
                automation: StepAutomationMode::Manual,
            },
            WorkflowNodeVisualState {
                selected: false,
                bypassed: false,
                overridden: false,
                automation: StepAutomationMode::Automatic,
            },
            WorkflowNodeVisualState {
                selected: false,
                bypassed: false,
                overridden: false,
                automation: StepAutomationMode::Automatic,
            },
            WorkflowNodeVisualState {
                selected: false,
                bypassed: false,
                overridden: false,
                automation: StepAutomationMode::Automatic,
            },
        ],
        IconMode::Ascii,
    );

    let layout = workflow_graph_layout_with(
        &graph,
        &visuals,
        WorkflowGraphDirection::TopDown,
        ThemePalette::default(),
        IconMode::Ascii,
    );
    let branch_y = layout.nodes[1].y;
    let branch_centers = layout
        .nodes
        .iter()
        .filter(|node| node.y == branch_y)
        .map(|node| node.x + node.width / 2)
        .collect::<Vec<_>>();

    assert_eq!(branch_centers.len(), 2);
    assert_ne!(
        branch_centers[0], branch_centers[1],
        "branch siblings must keep distinct horizontal positions"
    );
    assert!(layout.source.contains("S0 -->|M| S1"));
    assert!(layout.source.contains("S0 -->|M| S2"));
}

#[test]
fn workflow_mermaid_class_defs_use_theme_palette_tokens() {
    let graph = workflow_render_test_graph();
    let visuals = workflow_test_visuals(
        &graph,
        &[
            WorkflowNodeVisualState {
                selected: false,
                bypassed: false,
                overridden: false,
                automation: StepAutomationMode::Manual,
            },
            WorkflowNodeVisualState {
                selected: false,
                bypassed: false,
                overridden: false,
                automation: StepAutomationMode::Automatic,
            },
            WorkflowNodeVisualState {
                selected: false,
                bypassed: false,
                overridden: false,
                automation: StepAutomationMode::Automatic,
            },
        ],
        IconMode::Ascii,
    );
    let palette = ThemePalette {
        diff_add_bg: Color::Rgb(1, 2, 3),
        success: Color::Rgb(4, 5, 6),
        text: Color::Rgb(7, 8, 9),
        diff_modify_bg: Color::Rgb(10, 11, 12),
        warning: Color::Rgb(13, 14, 15),
        diff_delete_bg: Color::Rgb(16, 17, 18),
        skipped: Color::Rgb(19, 20, 21),
        muted: Color::Rgb(22, 23, 24),
        renamed: Color::Rgb(25, 26, 27),
        selection_bg: Color::Rgb(28, 29, 30),
        accent: Color::Rgb(31, 32, 33),
        selection_fg: Color::Rgb(34, 35, 36),
        ..ThemePalette::default()
    };

    let layout = workflow_graph_layout_with(
        &graph,
        &visuals,
        WorkflowGraphDirection::TopDown,
        palette,
        IconMode::Ascii,
    );

    assert!(
        layout
            .source
            .contains("classDef readonly fill:#010203,stroke:#040506,color:#070809")
    );
    assert!(
        layout
            .source
            .contains("classDef mutating fill:#0a0b0c,stroke:#0d0e0f,color:#070809")
    );
    assert!(
        layout
            .source
            .contains("classDef bypassed fill:#101112,stroke:#131415,color:#161718")
    );
    assert!(
        layout
            .source
            .contains("classDef overridden fill:#0a0b0c,stroke:#191a1b,color:#070809")
    );
    assert!(
        layout
            .source
            .contains("classDef selected fill:#1c1d1e,stroke:#1f2021,color:#222324")
    );
}

#[test]
fn workflow_mermaid_graph_direction_and_ascii_badges_are_responsive() {
    let graph = workflow_render_test_graph();
    let visuals = workflow_test_visuals(
        &graph,
        &[
            WorkflowNodeVisualState {
                selected: false,
                bypassed: false,
                overridden: false,
                automation: StepAutomationMode::Manual,
            },
            WorkflowNodeVisualState {
                selected: false,
                bypassed: false,
                overridden: false,
                automation: StepAutomationMode::Automatic,
            },
            WorkflowNodeVisualState {
                selected: false,
                bypassed: false,
                overridden: false,
                automation: StepAutomationMode::Automatic,
            },
        ],
        IconMode::Ascii,
    );

    let narrow = workflow_graph_layout_with(
        &graph,
        &visuals,
        WorkflowGraphDirection::TopDown,
        ThemePalette::default(),
        IconMode::Ascii,
    );
    let wide = workflow_graph_layout_with(
        &graph,
        &visuals,
        WorkflowGraphDirection::LeftToRight,
        ThemePalette::default(),
        IconMode::Ascii,
    );

    assert_eq!(narrow.direction, WorkflowGraphDirection::TopDown);
    assert_eq!(wide.direction, WorkflowGraphDirection::LeftToRight);
    assert!(narrow.source.contains("flowchart TD"));
    assert!(wide.source.contains("flowchart LR"));
    assert!(
        narrow
            .source
            .contains("S0[\"PLAN\nH man R\nfake-codex /  / \"]")
    );
    assert!(
        narrow
            .source
            .contains("S1[\"IMPLEMENT\nH auto M\nfake-codex /  / \"]")
    );
    assert!(narrow.source.contains("S0 -->|M| S1"));
    assert!(narrow.source.contains("S1 -->|A| S2"));
    assert!(!narrow.source.contains("01 PLAN"));
    assert!(!narrow.source.contains("02 IMPLEMENT"));
    assert!(narrow.source.is_ascii());
    assert!(
        narrow
            .lines
            .iter()
            .all(|line| line.spans.iter().all(|span| span.content.is_ascii()))
    );
}

#[test]
fn workflow_mermaid_graph_marks_selected_overridden_and_bypassed_nodes() {
    let graph = workflow_render_test_graph();
    let visuals = workflow_test_visuals(
        &graph,
        &[
            WorkflowNodeVisualState {
                selected: true,
                bypassed: false,
                overridden: false,
                automation: StepAutomationMode::Manual,
            },
            WorkflowNodeVisualState {
                selected: false,
                bypassed: false,
                overridden: true,
                automation: StepAutomationMode::Automatic,
            },
            WorkflowNodeVisualState {
                selected: false,
                bypassed: true,
                overridden: false,
                automation: StepAutomationMode::Automatic,
            },
        ],
        IconMode::Unicode,
    );
    let layout = workflow_graph_layout_with(
        &graph,
        &visuals,
        WorkflowGraphDirection::TopDown,
        ThemePalette::default(),
        IconMode::Unicode,
    );

    assert!(layout.source.contains("class S0 selected"));
    assert!(layout.source.contains("class S1 overridden"));
    assert!(layout.source.contains("class S2 bypassed"));
    assert!(layout.source.contains("S0 -->|✋| S1"));
    assert!(layout.source.contains("S1 -->|⚡| S2"));
    assert!(
        layout
            .source
            .contains("IMPLEMENT\nH auto ● ◆\nfake-codex /  / ")
    );
    assert!(
        layout
            .source
            .contains("REVIEW\nH auto ○ skip\nfake-codex /  / ")
    );
}

#[test]
fn workflow_node_visual_truncates_rows_and_uses_tool_description() {
    use crate::workflows::types::{RunChecksResult, Step, ToolSpec};

    let step = Step::tool::<RunChecksResult>(
        "inspect_this_extremely_long_workflow_step_identifier",
        ToolSpec::RunChecks {
            commands: vec![vec!["cargo".to_owned(), "test".to_owned()]],
        },
        Vec::new(),
        StepMode::ReadOnly,
    )
    .unwrap()
    .with_description(
        "Run an intentionally verbose suite of validation commands before continuing",
    );
    let visual = workflow_node_visual(
        &step,
        0,
        WorkflowNodeVisualState {
            selected: false,
            bypassed: false,
            overridden: false,
            automation: StepAutomationMode::Manual,
        },
        IconMode::Ascii,
    );

    let rows = visual.label.lines().collect::<Vec<_>>();
    assert_eq!(rows.len(), 3);
    assert!(rows[0].starts_with("INSPECT_THIS"));
    assert!(rows[0].ends_with("..."));
    assert_eq!(rows[1], "T man R");
    assert!(rows[2].starts_with("Run an intentionally"));
    assert!(rows[2].ends_with("..."));
    assert!(
        rows.iter().all(|row| {
            unicode_width::UnicodeWidthStr::width(*row) <= WORKFLOW_NODE_ROW_MAX_WIDTH
        })
    );
}

#[tokio::test]
async fn generated_commit_prefill_uses_staged_scope_and_quotes_subject_body() {
    let (_temp, root) = temp_git_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "commit": {
                    "harness": "claude",
                    "model": "sonnet",
                    "effort": "high"
                }
            },
            "roles": { "git": "commit" }
        }"#,
    );
    fs::write(root.join("tracked.txt"), "staged change\n").unwrap();
    crate::git::run_git_status_at(&root, ["add", "tracked.txt"]).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "tui_commit_message".to_owned(),
        vec![FakeAction::json(serde_json::json!({
            "subject": "Fix \"tracked\"",
            "body": "Body with spaces"
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Claude, fake.clone());

    let prefill = generate_git_commit_prefill(&root, adapters).await.unwrap();

    assert_eq!(prefill.scope, GeneratedCommitScope::Staged);
    assert_eq!(prefill.message.subject, "Fix \"tracked\"");
    let args = parse_git_args(prefill.command.strip_prefix("/git ").unwrap()).unwrap();
    assert_eq!(
        args,
        vec!["commit", "-m", "Fix \"tracked\"", "-m", "Body with spaces"]
    );
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].harness, HarnessKind::Claude);
    assert_eq!(requests[0].harness_role, Some(HarnessRole::Git));
    assert!(requests[0].timeout.is_zero());
    assert_eq!(requests[0].options.model.as_deref(), Some("sonnet"));
    assert_eq!(requests[0].options.effort.as_deref(), Some("high"));
    assert!(requests[0].prompt.contains("Scope: staged changes"));
    assert!(requests[0].prompt.contains("tracked.txt"));
}

#[tokio::test]
async fn generated_commit_prefill_uses_stage_all_for_unstaged_and_untracked_scope() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "unstaged change\n").unwrap();
    fs::write(root.join("new.txt"), "new preview\n").unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "tui_commit_message".to_owned(),
        vec![FakeAction::json(serde_json::json!({
            "subject": "Update files",
            "body": null
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());

    let prefill = generate_git_commit_prefill(&root, adapters).await.unwrap();

    assert_eq!(prefill.scope, GeneratedCommitScope::AllChanges);
    let args = parse_git_args(prefill.command.strip_prefix("/git ").unwrap()).unwrap();
    assert_eq!(args, vec!["commit", "--stage-all", "-m", "Update files"]);
    let request = fake.requests().pop().unwrap();
    assert!(request.timeout.is_zero());
    assert_eq!(request.options.model.as_deref(), Some("gpt-5.6-sol"));
    assert_eq!(request.options.effort.as_deref(), Some("medium"));
    assert!(request.prompt.contains("Scope: all changes"));
    assert!(request.prompt.contains("Untracked file previews"));
    assert!(request.prompt.contains("new preview"));
}

#[test]
fn terminal_command_specs_follow_shell_kind() {
    let powershell =
        terminal_command_spec_for(ShellKind::PowerShell, "powershell.exe", Some("echo hi"));
    assert_eq!(
        powershell.args,
        vec!["-NoLogo", "-NoProfile", "-Command", "echo hi"]
    );
    assert_eq!(powershell.transcript_header_command, "echo hi");

    let cmd = terminal_command_spec_for(ShellKind::Cmd, "cmd.exe", Some("echo hi"));
    assert_eq!(cmd.args, vec!["/C", "echo hi"]);
    assert_eq!(cmd.transcript_header_command, "echo hi");

    let sh = terminal_command_spec_for(ShellKind::Sh, "sh", Some("echo hi"));
    assert_eq!(sh.args, vec!["-lc", "echo hi"]);
    assert_eq!(sh.transcript_header_command, "echo hi");

    let bare = terminal_command_spec_for(ShellKind::PowerShell, "powershell.exe", None);
    assert_eq!(bare.title, "terminal");
    assert_eq!(bare.args, vec!["-NoLogo", "-NoProfile"]);
    assert_eq!(bare.transcript_header_command, "powershell");

    let git = git_command_spec(vec![
        "commit".to_owned(),
        "-m".to_owned(),
        "hello world".to_owned(),
    ]);
    assert_eq!(git.transcript_header_command, "git commit -m 'hello world'");
}

#[test]
fn composer_mouse_click_focuses_chip_and_opens_popover() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.composer.mode = ComposerMode::Interactive;
    render_to_text(&mut app, 100, 20);
    let hit = app
        .layout
        .composer_control_hits
        .iter()
        .find(|hit| hit.control == ComposerChip::Model)
        .cloned()
        .unwrap();

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.x_start,
        hit.y,
    ));

    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Model);
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::Model { .. })
    ));
}

#[test]
fn composer_dropdowns_open_upward_from_active_chip() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer.mode = ComposerMode::Interactive;
    let root_area = Rect {
        x: 0,
        y: 0,
        width: 100,
        height: 20,
    };
    render_to_text(&mut app, root_area.width, root_area.height);

    for (focus, chip) in [
        (ComposerFocus::Mode, ComposerChip::Mode),
        (ComposerFocus::Target, ComposerChip::Target),
        (ComposerFocus::Preset, ComposerChip::Preset),
        (ComposerFocus::Effort, ComposerChip::Effort),
    ] {
        app.composer.focus = focus;
        app.composer.popover = None;
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        let hit = app
            .layout
            .composer_control_hits
            .iter()
            .find(|hit| hit.control == chip)
            .unwrap();
        let rect = app.composer_dropdown_rect(chip, 24, 4, root_area);
        let expected_x = hit.x_start.min(
            root_area
                .x
                .saturating_add(root_area.width.saturating_sub(rect.width)),
        );

        assert_eq!(rect.x, expected_x);
        assert_eq!(rect.y.saturating_add(rect.height), hit.y);
    }
}

#[test]
fn composer_model_combo_accepts_custom_text_and_presets() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer.mode = ComposerMode::Interactive;
    app.composer.targets.insert(
        InteractiveHarness::Codex,
        ComposerTargetConfig {
            model: None,
            effort: None,
            model_presets: vec!["preset-a".to_owned(), "preset-b".to_owned()],
        },
    );
    render_to_text(&mut app, 100, 20);
    let hit = app
        .layout
        .composer_control_hits
        .iter()
        .find(|hit| hit.control == ComposerChip::Model)
        .cloned()
        .unwrap();

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.x_start,
        hit.y,
    ));
    let popup = app.composer_dropdown_rect(
        ComposerChip::Model,
        32,
        5,
        Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 20,
        },
    );
    assert_eq!(
        popup.x,
        hit.x_start.min(100_u16.saturating_sub(popup.width))
    );
    assert_eq!(popup.y.saturating_add(popup.height), hit.y);
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("preset-a"));

    for key in "custom"
        .chars()
        .map(|ch| KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE))
    {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.composer
            .targets
            .get(&InteractiveHarness::Codex)
            .and_then(|target| target.model.as_deref()),
        Some("custom")
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.composer
            .targets
            .get(&InteractiveHarness::Codex)
            .and_then(|target| target.model.as_deref()),
        Some("preset-a")
    );
}

#[test]
fn composer_effort_combo_accepts_custom_text() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer.mode = ComposerMode::Interactive;
    app.composer.focus = ComposerFocus::Effort;

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for key in "deep"
        .chars()
        .map(|ch| KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE))
    {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(
        app.composer
            .targets
            .get(&InteractiveHarness::Codex)
            .and_then(|target| target.effort.as_deref()),
        Some("deep")
    );
}

#[test]
fn composer_preset_popover_updates_interactive_preset() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer.mode = ComposerMode::Interactive;
    app.composer.focus = ComposerFocus::Preset;

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::Preset { selected: 0 })
    ));

    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.interactive_preset, InteractivePreset::Plan);
    assert!(app.composer.popover.is_none());
}

#[test]
fn composer_model_popover_accepts_modifier_bearing_printable_chars() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer.mode = ComposerMode::Interactive;

    app.composer.focus = ComposerFocus::Model;
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for key in [
        KeyEvent::new(
            KeyCode::Char('@'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        ),
        KeyEvent::new(
            KeyCode::Char('{'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        ),
    ] {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    }

    assert!(matches!(
        &app.composer.popover,
        Some(ComposerPopover::Model { value, .. }) if value == "@{"
    ));

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.composer
            .targets
            .get(&InteractiveHarness::Codex)
            .and_then(|target| target.model.as_deref()),
        Some("@{")
    );
}

#[test]
fn interactive_composer_args_include_prompt_model_and_effort() {
    let options = InteractiveLaunchOptions {
        prompt: "start\nhere".to_owned(),
        skill: None,
        preset: InteractivePreset::Default,
        harness_options: HarnessOptions {
            model: Some("model-a".to_owned()),
            effort: Some("high".to_owned()),
            codex_sandbox: None,
            approval_policy: None,
        },
        image_attachments: Vec::new(),
    };

    assert!(interactive_command_args(InteractiveHarness::Codex, &options).is_empty());
    assert_eq!(
        interactive_command_args(InteractiveHarness::Claude, &options),
        ["--model", "model-a", "--effort", "high", "start\nhere"]
    );
    assert_eq!(
        interactive_command_args(InteractiveHarness::Antigravity, &options),
        ["--model", "model-a (high)"]
    );
    assert_eq!(
        interactive_command_args(InteractiveHarness::OpenCode, &options),
        [
            "run",
            "--interactive",
            "--model",
            "model-a",
            "--variant",
            "high",
            "start\nhere"
        ]
    );
    assert_eq!(
        interactive_command_launch(InteractiveHarness::Claude, &options).transcript_header_command,
        "claude --model model-a --effort high 'start\nhere'"
    );
    assert_eq!(
        interactive_command_launch(InteractiveHarness::Antigravity, &options),
        InteractiveCommandLaunch {
            args: vec!["--model".to_owned(), "model-a (high)".to_owned()],
            initial_input: Some("\u{1b}[200~start\nhere\u{1b}[201~\r".to_owned()),
            transcript_header_command: "agy --model 'model-a (high)'".to_owned(),
        }
    );
    assert_eq!(
        interactive_command_launch(InteractiveHarness::OpenCode, &options)
            .transcript_header_command,
        "opencode run --interactive --model model-a --variant high 'start\nhere'"
    );
}

#[test]
fn interactive_non_codex_launch_prompts_include_image_attachment_paths() {
    let attachment = HarnessImageAttachment {
        name: "whiteboard.png".to_owned(),
        path: Utf8PathBuf::from("C:/tasks/interactive/attachments/image-01.png"),
        mime_type: "image/png".to_owned(),
        width: 800,
        height: 600,
        size_bytes: 4_096,
    };
    let options = InteractiveLaunchOptions {
        prompt: "inspect".to_owned(),
        skill: None,
        preset: InteractivePreset::Default,
        harness_options: HarnessOptions::default(),
        image_attachments: vec![attachment],
    };

    let claude_args = interactive_command_args(InteractiveHarness::Claude, &options);
    let claude_prompt = claude_args.last().unwrap();
    assert!(claude_prompt.contains("inspect\n\nAttached images:"));
    assert!(claude_prompt.contains("whiteboard.png (800x600, 4.0 KB):"));
    assert!(claude_prompt.contains("C:/tasks/interactive/attachments/image-01.png"));

    let antigravity_input = interactive_command_launch(InteractiveHarness::Antigravity, &options)
        .initial_input
        .unwrap();
    assert!(antigravity_input.contains("inspect\n\nAttached images:"));
    assert!(antigravity_input.contains("whiteboard.png (800x600, 4.0 KB):"));
    assert!(antigravity_input.contains("C:/tasks/interactive/attachments/image-01.png"));

    let opencode_args = interactive_command_args(InteractiveHarness::OpenCode, &options);
    let opencode_prompt = opencode_args.last().unwrap();
    assert!(opencode_prompt.contains("Attached images:"));
    assert!(opencode_prompt.contains("C:/tasks/interactive/attachments/image-01.png"));
}

#[test]
fn codex_session_start_params_default_to_implement_effort() {
    let (_temp, root) = temp_root();
    let options = InteractiveLaunchOptions {
        prompt: String::new(),
        skill: None,
        preset: InteractivePreset::Default,
        harness_options: HarnessOptions::default(),
        image_attachments: Vec::new(),
    };

    let thread_params = codex_session_thread_start_params(&root, &options);
    let turn_params = codex_session_turn_start_params(&root, &options, "thread_fake").unwrap();

    assert_eq!(
        thread_params
            .pointer("/config/collaborationMode/settings/reasoning_effort")
            .and_then(serde_json::Value::as_str),
        Some("high")
    );
    assert_eq!(
        thread_params
            .get("reasoningEffort")
            .and_then(serde_json::Value::as_str),
        Some("high")
    );
    assert_eq!(
        turn_params
            .get("reasoningEffort")
            .and_then(serde_json::Value::as_str),
        Some("high")
    );
    assert!(thread_params.get("effort").is_none());
    assert!(turn_params.get("effort").is_none());
}

#[test]
fn codex_session_start_params_infer_plan_and_preserve_explicit_effort() {
    let (_temp, root) = temp_root();
    let plan = InteractiveLaunchOptions {
        prompt: String::new(),
        skill: None,
        preset: InteractivePreset::Plan,
        harness_options: HarnessOptions::default(),
        image_attachments: Vec::new(),
    };
    let review = InteractiveLaunchOptions {
        preset: InteractivePreset::Review,
        harness_options: HarnessOptions {
            effort: Some("medium".to_owned()),
            ..HarnessOptions::default()
        },
        ..plan.clone()
    };

    let plan_thread = codex_session_thread_start_params(&root, &plan);
    let plan_turn = codex_session_turn_start_params(&root, &plan, "thread_fake").unwrap();
    let review_thread = codex_session_thread_start_params(&root, &review);

    assert_eq!(
        plan_thread
            .get("reasoningEffort")
            .and_then(serde_json::Value::as_str),
        Some("xhigh")
    );
    assert_eq!(
        plan_turn
            .get("reasoningEffort")
            .and_then(serde_json::Value::as_str),
        Some("xhigh")
    );
    assert_eq!(
        review_thread
            .get("reasoningEffort")
            .and_then(serde_json::Value::as_str),
        Some("medium")
    );
}

#[test]
fn codex_session_turn_input_includes_local_images_after_text() {
    let (_temp, root) = temp_root();
    let image_path = root.join("attachments/image-01.png");
    let options = InteractiveLaunchOptions {
        prompt: "inspect".to_owned(),
        skill: None,
        preset: InteractivePreset::Default,
        harness_options: HarnessOptions::default(),
        image_attachments: vec![HarnessImageAttachment {
            name: "image-1.png".to_owned(),
            path: image_path.clone(),
            mime_type: "image/png".to_owned(),
            width: 2,
            height: 1,
            size_bytes: 75,
        }],
    };

    let input = codex_session_turn_input(&root, &options).unwrap();

    assert_eq!(
        input,
        vec![
            json!({
                "type": "text",
                "text": "inspect",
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
fn interactive_codex_image_submit_blocks_known_text_only_model() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Codex;
    app.composer.targets.insert(
        InteractiveHarness::Codex,
        ComposerTargetConfig {
            model: Some("text-only".to_owned()),
            effort: None,
            model_presets: Vec::new(),
        },
    );
    app.model_catalog = HarnessCatalog {
        harnesses: BTreeMap::from([(
            HarnessKind::Codex,
            HarnessCatalogEntry {
                models: vec![HarnessModel {
                    value: "text-only".to_owned(),
                    display: None,
                    is_default: false,
                    context_window_tokens: None,
                    input_modalities: vec!["text".to_owned()],
                    efforts: Vec::new(),
                    default_effort: None,
                }],
                fallback_efforts: Vec::new(),
            },
        )]),
    };
    app.add_composer_png_attachment(composer_png_attachment("image.png", 2, 1, 8))
        .unwrap();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(
        app.error_message.as_deref(),
        Some(
            "Codex model 'text-only' is advertised as text-only and cannot receive image attachments"
        )
    );
    assert_eq!(app.composer.image_attachments.len(), 1);
}

#[test]
fn interactive_composer_skill_commands_translate_by_harness() {
    let options = InteractiveLaunchOptions {
        prompt: "stress the plan".to_owned(),
        skill: Some("grill-me".to_owned()),
        preset: InteractivePreset::Default,
        harness_options: HarnessOptions::default(),
        image_attachments: Vec::new(),
    };

    assert_eq!(
        interactive_command_launch(InteractiveHarness::Codex, &options),
        InteractiveCommandLaunch {
            args: Vec::new(),
            initial_input: None,
            transcript_header_command: "codex".to_owned(),
        }
    );
    assert_eq!(
        interactive_command_launch(InteractiveHarness::Claude, &options),
        InteractiveCommandLaunch {
            args: vec!["/grill-me stress the plan".to_owned()],
            initial_input: None,
            transcript_header_command: "claude '/grill-me stress the plan'".to_owned(),
        }
    );
    assert_eq!(
        interactive_command_launch(InteractiveHarness::OpenCode, &options),
        InteractiveCommandLaunch {
            args: vec!["run".to_owned(), "--interactive".to_owned()],
            initial_input: Some("/grill-me \u{1b}[200~stress the plan\u{1b}[201~\r".to_owned()),
            transcript_header_command: "opencode run --interactive".to_owned(),
        }
    );
    assert_eq!(
        interactive_command_launch(InteractiveHarness::Antigravity, &options),
        InteractiveCommandLaunch {
            args: Vec::new(),
            initial_input: Some("/grill-me \u{1b}[200~stress the plan\u{1b}[201~\r".to_owned()),
            transcript_header_command: "agy".to_owned(),
        }
    );
}

#[test]
fn interactive_composer_args_omit_empty_prompt_but_keep_options() {
    let options = InteractiveLaunchOptions {
        prompt: String::new(),
        skill: None,
        preset: InteractivePreset::Default,
        harness_options: HarnessOptions {
            model: Some("model-a".to_owned()),
            effort: Some("high".to_owned()),
            codex_sandbox: None,
            approval_policy: None,
        },
        image_attachments: Vec::new(),
    };

    assert!(interactive_command_args(InteractiveHarness::Codex, &options).is_empty());
    assert_eq!(
        interactive_command_args(InteractiveHarness::Claude, &options),
        ["--model", "model-a", "--effort", "high"]
    );
    assert_eq!(
        interactive_command_args(InteractiveHarness::Antigravity, &options),
        ["--model", "model-a (high)"]
    );
    assert_eq!(
        interactive_command_args(InteractiveHarness::OpenCode, &options),
        [
            "run",
            "--interactive",
            "--model",
            "model-a",
            "--variant",
            "high"
        ]
    );
}

#[test]
fn interactive_composer_args_omit_whitespace_only_prompt_but_keep_options() {
    let options = InteractiveLaunchOptions {
        prompt: " \n\t ".to_owned(),
        skill: None,
        preset: InteractivePreset::Default,
        harness_options: HarnessOptions {
            model: Some("model-a".to_owned()),
            effort: Some("high".to_owned()),
            codex_sandbox: None,
            approval_policy: None,
        },
        image_attachments: Vec::new(),
    };

    assert!(interactive_command_args(InteractiveHarness::Codex, &options).is_empty());
    assert_eq!(
        interactive_command_args(InteractiveHarness::Claude, &options),
        ["--model", "model-a", "--effort", "high"]
    );
    assert_eq!(
        interactive_command_args(InteractiveHarness::Antigravity, &options),
        ["--model", "model-a (high)"]
    );
    assert_eq!(
        interactive_command_args(InteractiveHarness::OpenCode, &options),
        [
            "run",
            "--interactive",
            "--model",
            "model-a",
            "--variant",
            "high"
        ]
    );
}

#[test]
fn interactive_composer_plan_and_review_presets_use_read_only_intent() {
    let plan = InteractiveLaunchOptions {
        prompt: "inspect changes".to_owned(),
        skill: None,
        preset: InteractivePreset::Plan,
        harness_options: HarnessOptions {
            model: Some("model-a".to_owned()),
            effort: Some("high".to_owned()),
            codex_sandbox: None,
            approval_policy: None,
        },
        image_attachments: Vec::new(),
    };
    let review = InteractiveLaunchOptions {
        prompt: String::new(),
        skill: None,
        preset: InteractivePreset::Review,
        harness_options: HarnessOptions::default(),
        image_attachments: Vec::new(),
    };

    let codex_plan = interactive_command_launch(InteractiveHarness::Codex, &plan);
    assert!(codex_plan.args.is_empty());
    assert_eq!(codex_plan.initial_input, None);

    let claude_plan = interactive_command_args(InteractiveHarness::Claude, &plan);
    assert!(
        claude_plan
            .windows(2)
            .any(|pair| pair[0] == "--permission-mode" && pair[1] == "plan")
    );
    assert!(
        claude_plan
            .last()
            .unwrap()
            .starts_with("Plan mode: inspect the repository")
    );

    let antigravity_plan = interactive_command_launch(InteractiveHarness::Antigravity, &plan);
    assert_eq!(
        antigravity_plan.args,
        ["--model", "model-a (high)", "--sandbox"]
    );
    assert!(
        antigravity_plan
            .initial_input
            .as_deref()
            .unwrap()
            .contains("Plan mode: inspect the repository")
    );

    let antigravity_full_access = interactive_command_launch(
        InteractiveHarness::Antigravity,
        &InteractiveLaunchOptions {
            prompt: String::new(),
            skill: None,
            preset: InteractivePreset::Plan,
            harness_options: HarnessOptions {
                approval_policy: Some(ApprovalPolicy::FullAccess),
                ..HarnessOptions::default()
            },
            image_attachments: Vec::new(),
        },
    );
    assert_eq!(
        antigravity_full_access.args,
        ["--dangerously-skip-permissions"]
    );
    assert!(
        !antigravity_full_access
            .args
            .iter()
            .any(|arg| arg == "--sandbox")
    );

    let opencode_plan = interactive_command_launch(InteractiveHarness::OpenCode, &plan);
    assert!(!opencode_plan.args.iter().any(|arg| arg == "--sandbox"));
    assert!(
        !opencode_plan
            .args
            .iter()
            .any(|arg| arg == "--permission-mode")
    );
    assert!(
        opencode_plan
            .args
            .windows(2)
            .any(|pair| pair[0] == "--agent" && pair[1] == "plan")
    );
    assert_eq!(
        opencode_plan.args,
        [
            "run",
            "--interactive",
            "--agent",
            "plan",
            "--model",
            "model-a",
            "--variant",
            "high",
            "inspect changes"
        ]
    );
    assert_eq!(opencode_plan.initial_input, None);

    let opencode_idle_plan = interactive_command_launch(
        InteractiveHarness::OpenCode,
        &InteractiveLaunchOptions {
            prompt: String::new(),
            skill: None,
            preset: InteractivePreset::Plan,
            harness_options: HarnessOptions::default(),
            image_attachments: Vec::new(),
        },
    );
    assert_eq!(
        opencode_idle_plan.args,
        ["run", "--interactive", "--agent", "plan"]
    );
    assert_eq!(opencode_idle_plan.initial_input, None);

    let codex_review = interactive_command_args(InteractiveHarness::Codex, &review);
    assert!(codex_review.is_empty());

    let claude_review = interactive_command_args(InteractiveHarness::Claude, &review);
    assert!(
        claude_review
            .windows(2)
            .any(|pair| pair[0] == "--permission-mode" && pair[1] == "plan")
    );
    assert!(
        claude_review
            .last()
            .unwrap()
            .starts_with("Review mode: inspect the repository")
    );

    let antigravity_review = interactive_command_launch(InteractiveHarness::Antigravity, &review);
    assert_eq!(antigravity_review.args, ["--sandbox"]);
    assert!(
        antigravity_review
            .initial_input
            .as_deref()
            .unwrap()
            .contains("Review mode: inspect the repository")
    );

    let opencode_review = interactive_command_launch(InteractiveHarness::OpenCode, &review);
    assert_eq!(
        opencode_review.args,
        ["run".to_owned(), "--interactive".to_owned()]
    );
    assert_eq!(opencode_review.initial_input.as_deref(), Some("/review\r"));

    let opencode_prompted_review = interactive_command_launch(
        InteractiveHarness::OpenCode,
        &InteractiveLaunchOptions {
            prompt: " inspect staged diff\nkeep  spacing ".to_owned(),
            skill: None,
            preset: InteractivePreset::Review,
            harness_options: HarnessOptions::default(),
            image_attachments: Vec::new(),
        },
    );
    assert_eq!(
        opencode_prompted_review.initial_input.as_deref(),
        Some("/review \x1b[200~inspect staged diff\nkeep  spacing\x1b[201~\r")
    );
}

#[test]
fn opencode_plan_spawn_uses_plan_agent_and_prompt_arg() {
    let (_temp, root) = temp_root();
    let args_path = root.join("opencode-args.txt");
    let input_path = root.join("opencode-input.bin");
    let exe = build_fake_interactive_recorder(&root, "opencode", &args_path, &input_path);
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();

    let mut tab = spawn_interactive_tab(
        42,
        &root,
        &root,
        AvailableInteractiveHarness {
            harness: InteractiveHarness::OpenCode,
            command_path: exe,
        },
        InteractiveLaunchOptions {
            prompt: "inspect changes".to_owned(),
            skill: None,
            preset: InteractivePreset::Plan,
            harness_options: HarnessOptions::default(),
            image_attachments: Vec::new(),
        },
        crate::project_environment::ProjectCommandEnvironment::default(),
        app_tx,
    )
    .unwrap();

    let args = String::from_utf8(wait_for_file_with_interactive_output(
        &args_path,
        &mut app_rx,
        tab.writer.as_ref(),
    ))
    .unwrap();
    assert_eq!(
        args.lines().collect::<Vec<_>>(),
        ["run", "--interactive", "--agent", "plan", "inspect changes"]
    );

    std::thread::sleep(Duration::from_millis(250));
    assert!(
        !input_path.exists(),
        "Plan prompt should be passed as argv, not written to stdin"
    );

    let _ = kill_running_interactive(&mut tab);
}

#[test]
fn interactive_codex_options_gate_untrusted_repo_full_access_profile() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "danger": {
                    "harness": "codex",
                    "approval_policy": "full_access",
                    "codex_sandbox": "danger_full_access"
                }
            },
            "roles": {
                "plan": "danger"
            }
        }"#,
    );
    let app = test_app(root);

    let options =
        app.interactive_harness_options(InteractiveHarness::Codex, InteractivePreset::Plan);

    assert_eq!(options.approval_policy, Some(ApprovalPolicy::AskUser));
    assert_eq!(options.codex_sandbox, None);
}

#[test]
fn interactive_picker_hides_missing_harnesses() {
    let (_temp, root) = temp_root();
    let exe = build_fake_harness_executable(&root, "codex", 0);
    let path = std::env::join_paths([exe.parent().unwrap().as_os_str()]).unwrap();

    let harnesses =
        available_interactive_harnesses_in_path(Some(path.as_os_str()), root.as_std_path());

    assert!(harnesses.is_empty());
}

#[cfg(windows)]
#[test]
fn interactive_picker_uses_windows_cmd_shim_over_extensionless_file() {
    let (_temp, root) = temp_root();
    fs::write(root.join("opencode"), "#!/bin/sh\necho opencode\n").unwrap();
    let shim = root.join("opencode.cmd").into_std_path_buf();
    fs::write(&shim, "@echo off\r\necho opencode\r\n").unwrap();
    let path = std::env::join_paths([root.as_std_path().as_os_str()]).unwrap();

    let harnesses =
        available_interactive_harnesses_in_path(Some(path.as_os_str()), root.as_std_path());

    assert_eq!(harnesses.len(), 1);
    assert_eq!(harnesses[0].harness, InteractiveHarness::OpenCode);
    assert_eq!(harnesses[0].command_path, shim);
}

#[test]
fn interactive_picker_launch_failure_stays_open_without_tab_or_transcript() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    clear_startup_tab(&mut app);
    app.command_palette = None;
    app.interactive_picker = Some(InteractiveHarnessPicker {
        harnesses: vec![AvailableInteractiveHarness {
            harness: InteractiveHarness::OpenCode,
            command_path: root.join("missing-opencode").into_std_path_buf(),
        }],
        selected: 0,
    });

    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(!should_quit);
    assert!(app.interactive_picker.is_some());
    assert!(app.tabs.is_empty());
    assert!(active_tab_kind(&app).is_none());
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.starts_with("opencode launch failed:"))
    );
    let transcript_dir = interactive_transcript_dir(&root);
    let transcript_count = if transcript_dir.exists() {
        fs::read_dir(transcript_dir).unwrap().count()
    } else {
        0
    };
    assert_eq!(transcript_count, 0);
}

#[test]
fn interactive_picker_launch_uses_effective_default_options() {
    let (_temp, root) = temp_root();
    let args_path = root.join("opencode-picker-args.txt");
    let input_path = root.join("opencode-picker-input.bin");
    let exe = build_fake_interactive_recorder(&root, "opencode-picker", &args_path, &input_path);
    let mut app = test_app(root.clone());
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let (log_tx, _log_rx) = mpsc::unbounded_channel();
    clear_startup_tab(&mut app);
    app.command_palette = None;
    app.interactive_picker = Some(InteractiveHarnessPicker {
        harnesses: vec![AvailableInteractiveHarness {
            harness: InteractiveHarness::OpenCode,
            command_path: exe,
        }],
        selected: 0,
    });

    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(!should_quit);
    assert!(app.interactive_picker.is_none());
    let MainTabKind::Interactive(tab) = active_tab_kind_mut(&mut app).unwrap() else {
        panic!("expected interactive tab");
    };
    let args = String::from_utf8(wait_for_file_with_interactive_output(
        &args_path,
        &mut app_rx,
        tab.writer.as_ref(),
    ))
    .unwrap();
    assert_eq!(
        args.lines().collect::<Vec<_>>(),
        ["run", "--interactive", "--variant", "medium"]
    );

    let _ = kill_running_interactive(tab);
}

#[test]
fn ctrl_w_closes_tab_and_palette_reopens_core_tab() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();

    app.handle_key(ctrl_key('w'), &app_tx, &log_tx).unwrap();
    assert!(app.tabs.is_empty());

    app.handle_key(ctrl_key('p'), &app_tx, &log_tx).unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Doctor))
    ));
}

#[test]
fn ctrl_tab_switches_between_main_tabs() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();

    app.open_core_tab(MainView::Charts);
    app.open_core_tab(MainView::Doctor);
    assert_eq!(app.active_tab, 2);

    app.handle_key(
        KeyEvent::new(KeyCode::BackTab, KeyModifiers::CONTROL),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Charts))
    ));
}

#[test]
fn split_right_renders_pane_tab_strips_and_focused_outer_border() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 140, 30);

    app.handle_key(alt_key(KeyCode::Char('\\')), &app_tx, &log_tx)
        .unwrap();
    let buffer = render_to_buffer(&mut app, 140, 30);
    let text = buffer_to_text(&buffer);

    assert_eq!(app.pane_tree.leaf_count(), 2);
    assert_eq!(app.layout.pane_hits.len(), 2);
    assert!(text.contains(" Doctor"));
    assert!(text.contains(" Settings"));
    let active = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id == app.active_pane_id)
        .unwrap();
    assert_eq!(
        buffer[(active.area.x, active.area.y)].fg,
        app.palette.accent
    );
}

#[test]
fn split_down_renders_stacked_panes() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 140, 40);

    app.split_active_pane_down();
    render_to_text(&mut app, 140, 40);

    assert_eq!(app.layout.pane_hits.len(), 2);
    assert!(
        app.layout.pane_hits[1].area.y
            >= app.layout.pane_hits[0]
                .area
                .y
                .saturating_add(app.layout.pane_hits[0].area.height)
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
fn auto_open_chooses_largest_visible_pane() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 180, 44);
    app.split_active_pane_right();
    render_to_text(&mut app, 180, 44);
    let left_pane = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id != app.active_pane_id)
        .unwrap()
        .id;
    app.focus_pane(left_pane);
    app.split_active_pane_down();
    render_to_text(&mut app, 180, 44);
    let largest = app
        .layout
        .pane_hits
        .iter()
        .max_by_key(|pane| u32::from(pane.area.width) * u32::from(pane.area.height))
        .unwrap()
        .area;
    let small_pane = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.area.height < largest.height)
        .unwrap()
        .id;
    app.focus_pane(small_pane);

    app.push_tab_auto_panel(MainTabKind::Core(MainView::Queue));
    render_to_text(&mut app, 180, 44);
    let active = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id == app.active_pane_id)
        .unwrap()
        .area;

    assert!(active.x >= largest.x);
    assert!(active.x < largest.x.saturating_add(largest.width));
}

#[test]
fn auto_open_prefers_active_pane_on_equal_area_tie() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 160, 34);
    app.split_active_pane_right();
    render_to_text(&mut app, 160, 34);
    let left_pane = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id != app.active_pane_id)
        .unwrap()
        .id;
    app.focus_pane(left_pane);
    let target = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id == left_pane)
        .unwrap()
        .area;

    app.push_tab_auto_panel(MainTabKind::Core(MainView::Queue));
    render_to_text(&mut app, 160, 34);
    let active = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id == app.active_pane_id)
        .unwrap()
        .area;

    assert!(active.x >= target.x);
    assert!(active.x < target.x.saturating_add(target.width));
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
    render_to_text(&mut app, 50, 18);
    app.push_tab_auto_panel(MainTabKind::Core(MainView::Doctor));
    assert_eq!(app.pane_tree.leaf_count(), 1);
}

#[test]
fn split_rejects_panes_below_minimum_size() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 50, 18);

    app.handle_key(alt_key(KeyCode::Char('\\')), &app_tx, &log_tx)
        .unwrap();

    assert_eq!(app.pane_tree.leaf_count(), 1);
    assert_eq!(
        app.error_message.as_deref(),
        Some("pane is too small to split")
    );
}

#[test]
fn focused_outer_pane_border_applies_only_to_focused_pane() {
    let (_temp, root) = temp_root();
    fs::write(root.join("first.txt"), "first\n").unwrap();
    fs::write(root.join("second.txt"), "second\n").unwrap();
    let mut app = test_app(root.clone());
    app.open_file_tab(root.join("first.txt"));
    app.open_file_tab(root.join("second.txt"));
    render_to_text(&mut app, 140, 30);
    app.split_active_pane_right();

    let buffer = render_to_buffer(&mut app, 140, 30);
    let active = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id == app.active_pane_id)
        .unwrap();
    let inactive = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id != app.active_pane_id)
        .unwrap();

    assert_eq!(
        buffer[(active.area.x, active.area.y)].fg,
        app.palette.accent
    );
    assert_eq!(
        buffer[(inactive.area.x, inactive.area.y)].fg,
        app.palette.border
    );
}

#[test]
fn pane_layouts_size_by_leaf_count_and_give_remainder_to_second_branch() {
    let mut tree = PaneNode::leaf(1);
    assert!(
        tree.split_pane(
            1,
            PaneAxis::Horizontal,
            2,
            PaneSplitSource::PlaceTab(20)
        )
        .is_some()
    );
    assert!(
        tree.split_pane(
            2,
            PaneAxis::Horizontal,
            3,
            PaneSplitSource::PlaceTab(30)
        )
        .is_some()
    );

    let layouts = pane_layouts(
        &tree,
        Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 20,
        },
    );

    assert_eq!(layouts.len(), 3);
    assert_eq!(layouts[0].id, 1);
    assert_eq!(layouts[0].area.x, 0);
    assert_eq!(layouts[0].area.width, 33);
    assert_eq!(layouts[1].id, 2);
    assert_eq!(layouts[1].area.x, 33);
    assert_eq!(layouts[1].area.width, 33);
    assert_eq!(layouts[2].id, 3);
    assert_eq!(layouts[2].area.x, 66);
    assert_eq!(layouts[2].area.width, 34);
    assert_eq!(layouts[2].tab_strip.y, layouts[2].area.y.saturating_add(1));
    assert_eq!(layouts[2].tab_strip.x, layouts[2].area.x.saturating_add(1));
    assert_eq!(
        layouts[2].content.y,
        layouts[2]
            .tab_strip
            .y
            .saturating_add(layouts[2].tab_strip.height)
    );
}

#[test]
fn split_rejects_empty_pane() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    clear_startup_tab(&mut app);
    render_to_text(&mut app, 140, 30);

    app.split_active_pane_right();

    assert_eq!(app.pane_tree.leaf_count(), 1);
    assert_eq!(app.error_message.as_deref(), Some("no tab to split"));
}

#[test]
fn split_moves_active_tab_to_new_focused_pane() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let dashboard_id = app.active_tab_id().unwrap();
    app.open_core_tab(MainView::Settings);
    let workflows_id = app.active_tab_id().unwrap();
    app.open_core_tab(MainView::Doctor);
    let doctor_id = app.active_tab_id().unwrap();
    render_to_text(&mut app, 140, 30);

    app.split_active_pane_right();
    render_to_text(&mut app, 140, 30);

    assert_eq!(app.pane_tree.leaf_count(), 2);
    assert_eq!(app.active_pane_tab_id(), Some(doctor_id));
    assert_eq!(
        app.pane_tree.tab_ids_for_pane(app.active_pane_id).unwrap(),
        &[doctor_id]
    );
    let source = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id != app.active_pane_id)
        .unwrap();
    assert_eq!(
        app.pane_tree.tab_ids_for_pane(source.id).unwrap(),
        &[dashboard_id, workflows_id]
    );
}

#[test]
fn opening_matching_tab_reuses_only_focused_pane() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 140, 30);
    app.split_active_pane_right();
    render_to_text(&mut app, 140, 30);
    let source_pane = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id != app.active_pane_id)
        .unwrap()
        .id;
    app.focus_pane(source_pane);

    app.open_core_tab(MainView::Doctor);

    assert_eq!(
        app.tabs
            .iter()
            .filter(|tab| matches!(tab.kind, MainTabKind::Core(MainView::Doctor)))
            .count(),
        2
    );
    assert_eq!(app.active_pane_id, source_pane);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Doctor))
    ));
}

#[test]
fn activating_visible_tab_focuses_existing_pane() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 140, 30);
    app.split_active_pane_right();
    render_to_text(&mut app, 140, 30);
    let doctor_id = app
        .tabs
        .iter()
        .find(|tab| matches!(tab.kind, MainTabKind::Core(MainView::Doctor)))
        .unwrap()
        .id;
    let doctor_pane = app.pane_tree.pane_for_tab(doctor_id).unwrap();

    app.activate_tab_by_id(doctor_id);

    assert_eq!(app.pane_tree.leaf_count(), 2);
    assert_eq!(app.active_pane_id, doctor_pane);
    assert_eq!(app.active_pane_tab_id(), Some(doctor_id));
}

#[test]
fn activating_existing_tab_updates_focused_pane_selection() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.open_core_tab(MainView::Settings);
    let workflows_id = app.active_tab_id().unwrap();
    app.open_core_tab(MainView::Doctor);

    app.activate_tab_by_id(workflows_id);

    assert_eq!(app.active_pane_tab_id(), Some(workflows_id));
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Settings))
    ));
}

#[test]
fn ctrl_tab_cycles_only_within_focused_pane() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 140, 30);
    app.split_active_pane_right();
    render_to_text(&mut app, 140, 30);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Doctor))
    ));

    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::CONTROL),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Doctor))
    ));
    let doctor_id = app.active_tab_id().unwrap();
    assert_eq!(
        app.pane_tree.pane_for_tab(doctor_id),
        Some(app.active_pane_id)
    );
}

#[test]
fn alt_arrow_focuses_neighbor_and_alt_w_closes_pane_only() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 140, 30);
    app.handle_key(alt_key(KeyCode::Char('\\')), &app_tx, &log_tx)
        .unwrap();
    render_to_text(&mut app, 140, 30);
    let tabs_before = app.tabs.len();
    let right_pane = app.active_pane_id;

    app.handle_key(alt_key(KeyCode::Left), &app_tx, &log_tx)
        .unwrap();
    assert_ne!(app.active_pane_id, right_pane);

    app.handle_key(alt_key(KeyCode::Right), &app_tx, &log_tx)
        .unwrap();
    assert_eq!(app.active_pane_id, right_pane);
    app.handle_key(alt_key(KeyCode::Char('w')), &app_tx, &log_tx)
        .unwrap();

    assert_eq!(app.pane_tree.leaf_count(), 1);
    assert_eq!(app.tabs.len(), tabs_before - 1);
}

#[test]
fn ctrl_w_closes_focused_tab_and_removes_split_pane() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 140, 30);
    app.split_active_pane_right();
    render_to_text(&mut app, 140, 30);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Doctor))
    ));

    app.handle_key(ctrl_key('w'), &app_tx, &log_tx).unwrap();

    assert_eq!(app.pane_tree.leaf_count(), 1);
    assert_eq!(app.tabs.len(), 2);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Settings))
    ));
}

#[test]
fn auto_pane_creation_hides_and_restores_side_panel_by_threshold() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.open_core_tab(MainView::Settings);
    while app.pane_tree.leaf_count() < 5 {
        render_to_text(&mut app, 220, 60);
        app.push_tab_auto_panel(MainTabKind::Core(MainView::Doctor));
    }

    assert_eq!(app.pane_tree.leaf_count(), 5);
    assert!(!app.side_panel_visible);
    assert!(app.side_panel_auto_hidden);

    app.force_close_pane(app.active_pane_id);

    assert_eq!(app.pane_tree.leaf_count(), 4);
    assert!(app.side_panel_visible);
    assert!(!app.side_panel_auto_hidden);
}

#[test]
fn manual_side_panel_reveal_clears_auto_hidden_state() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.open_core_tab(MainView::Settings);
    while app.pane_tree.leaf_count() < 5 {
        render_to_text(&mut app, 220, 60);
        app.push_tab_auto_panel(MainTabKind::Core(MainView::Doctor));
    }
    assert!(!app.side_panel_visible);
    assert!(app.side_panel_auto_hidden);

    app.reveal_side_panel(SidePanel::Git);
    app.restore_auto_hidden_side_panel_if_room();

    assert!(app.side_panel_visible);
    assert!(!app.side_panel_auto_hidden);
    assert_eq!(app.active_side_panel, SidePanel::Git);

    app.side_panel_visible = false;
    app.restore_auto_hidden_side_panel_if_room();
    assert!(!app.side_panel_visible);
}

#[test]
fn manual_splits_trigger_side_panel_crowding_rules() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Doctor);
    for axis in [
        PaneAxis::Horizontal,
        PaneAxis::Vertical,
        PaneAxis::Horizontal,
        PaneAxis::Vertical,
    ] {
        render_to_text(&mut app, 320, 80);
        app.split_active_pane(axis);
    }

    assert_eq!(app.pane_tree.leaf_count(), 5);
    assert!(!app.side_panel_visible);
    assert!(app.side_panel_auto_hidden);

    app.force_close_pane(app.active_pane_id);

    assert_eq!(app.pane_tree.leaf_count(), 4);
    assert!(app.side_panel_visible);
    assert!(!app.side_panel_auto_hidden);
}

#[test]
fn pane_tab_removal_keeps_selection_rule_shared() {
    let mut tree = PaneNode::leaf(1);
    tree.set_active_tab_for_pane(1, Some(10));
    tree.set_active_tab_for_pane(1, Some(20));
    tree.set_active_tab_for_pane(1, Some(30));
    assert_eq!(tree.tab_id_for_pane(1), Some(30));

    assert_eq!(
        tree.remove_tab(20),
        Some(PaneTabRemoval {
            pane_id: 1,
            tab_id: 20,
            was_active: false,
        })
    );
    assert_eq!(tree.tab_ids_for_pane(1).unwrap(), &[10, 30]);
    assert_eq!(tree.tab_id_for_pane(1), Some(30));

    assert_eq!(
        tree.split_pane(1, PaneAxis::Horizontal, 2, PaneSplitSource::MoveActiveTab),
        Some(PaneSplitResult {
            source_pane_id: 1,
            new_pane_id: 2,
            tab_id: 30,
        })
    );
    assert_eq!(tree.tab_ids_for_pane(1).unwrap(), &[10]);
    assert_eq!(tree.tab_id_for_pane(1), Some(10));
    assert_eq!(tree.tab_id_for_pane(2), Some(30));
}

#[test]
fn close_pane_prompts_once_for_live_interactive() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.push_tab(MainTabKind::Interactive(Box::new(interactive_stub(
        &root,
        InteractiveHarness::Codex,
    ))));
    app.switch_tab_previous();

    app.close_active_pane();

    let (message, action) = app.confirmation.as_ref().unwrap();
    assert!(message.contains("1 live interactive"));
    assert!(matches!(action, ConfirmAction::ClosePane { .. }));
    let text = render_to_text(&mut app, 140, 30);
    assert!(
        text.contains("Close pane and discard/kill 1 live interactive session(s)?"),
        "{text}"
    );
    app.handle_key(ctrl_key('d'), &app_tx, &log_tx).unwrap();
    render_to_text(&mut app, 140, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.tabs.is_empty());
    assert_eq!(app.pane_tree.leaf_count(), 1);
    assert!(active_tab_kind(&app).is_none());
}

#[test]
fn inactive_terminal_split_renders_but_only_focused_terminal_captures_keys() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    clear_startup_tab(&mut app);
    let written = Arc::new(Mutex::new(Vec::new()));
    app.open_core_tab(MainView::Settings);
    let mut terminal = interactive_stub(&root, InteractiveHarness::Codex);
    terminal.writer = Some(recording_writer(written.clone()));
    let terminal_id = app.push_tab(MainTabKind::Interactive(Box::new(terminal)));
    app.switch_tab_previous();
    render_to_text(&mut app, 140, 30);
    app.handle_key(alt_key(KeyCode::Char('\\')), &app_tx, &log_tx)
        .unwrap();
    let buffer = interactive_tab_ref(&app, terminal_id).output_buffer.clone();
    push_shared_output(&buffer, b"terminal-ready\r\n");
    app.handle_tui_message(TuiMessage::Session(TuiSessionMessage::OutputReady(TuiSessionOutputTarget::Interactive {
        tab_id: terminal_id,
    })));
    render_to_text(&mut app, 140, 30);
    let workflow_pane = app.active_pane_id;
    let terminal_pane = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id != workflow_pane)
        .unwrap()
        .id;
    app.focus_pane(workflow_pane);
    let inactive_text = render_to_text(&mut app, 140, 30);

    assert!(inactive_text.contains("terminal-ready"));
    assert!(app.layout.side_panel.is_some());
    assert!(app.layout.composer.is_some());
    app.handle_key(
        KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(written.lock().unwrap().is_empty());

    app.focus_pane(terminal_pane);
    app.handle_key(
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_to_text(&mut app, 140, 30);

    assert_eq!(&*written.lock().unwrap(), b"x");
    assert!(app.layout.side_panel.is_some());
    assert!(app.layout.composer.is_none());
}

#[test]
fn mouse_click_focuses_pane_under_cursor() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 140, 30);
    app.split_active_pane_right();
    render_to_text(&mut app, 140, 30);
    let inactive = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id != app.active_pane_id)
        .cloned()
        .unwrap();

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        inactive.content.x.saturating_add(1),
        inactive.content.y.saturating_add(1),
    ));

    assert_eq!(app.active_pane_id, inactive.id);
    assert_eq!(app.active_pane_tab_id(), inactive.tab_id);
}

#[test]
fn mouse_click_selects_dashboard_card_and_active_abort_action() {
    let (_temp, root) = temp_root();
    let task_id = uuid::Uuid::new_v4();
    write_task_with_id(&root, task_id, "mouse-run", TaskStatus::Completed);
    let mut app = test_app(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "active mouse run");
    app.open_core_tab(MainView::Dashboard);
    render_to_text(&mut app, 140, 36);

    let card = main_hit(
        &app,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == task_id),
    );
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        card.area.x,
        card.area.y,
    ));

    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(task_id))
    );
    assert_eq!(app.dashboard_focus, DashboardFocus::Timeline);

    render_to_text(&mut app, 140, 36);
    let abort = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Active(key),
                action: DashboardCardAction::Abort,
            } if *key == task_key
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        abort.area.x,
        abort.area.y,
    ));

    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Active(task_key))
    );
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::AbortTask { task_key: key, .. }) if *key == task_key
    ));
}

#[test]
fn dashboard_hides_queue_state_and_high_risk_labels() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let mut item = test_queue_item("reset");
    if let QueueItemKind::GitCommand { args, .. } = &mut item.kind {
        *args = vec!["reset".to_owned(), "--hard".to_owned()];
    }
    app.queue_items = vec![item];

    let text = render_to_text(&mut app, 140, 34);
    assert!(!text.contains("high-risk"));
    assert!(!text.contains("Queue"));
    assert!(!text.contains("Queued"));

    app.queue_items[0].confirmed = true;
    let text = render_to_text(&mut app, 140, 34);
    assert!(!text.contains("high-risk"));
}

#[test]
fn dashboard_without_queue_warning_hides_open_queue_button() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();

    let text = render_to_text(&mut app, 140, 34);

    assert!(!text.contains("[ Open Queue ]"));
    assert!(
        !app.layout
            .main_content_hits
            .iter()
            .any(|hit| matches!(hit.kind, MainContentHitKind::WarningOpenQueue))
    );
}

#[test]
fn dashboard_open_queue_button_opens_queue_in_new_pane() {
    let (_temp, root) = temp_root();
    write_blocked_queue_item(&root);
    let mut app = test_app(root);
    render_to_text(&mut app, 160, 34);
    let hit = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningOpenQueue)
    });

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));

    assert_eq!(app.pane_tree.leaf_count(), 2);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Queue))
    ));

    let text = render_to_text(&mut app, 160, 34);
    assert!(text.contains("Queue"));
    assert!(text.contains("remote sync"));
    assert!(text.contains("remote rebase conflicted"));
}

#[test]
fn dashboard_open_queue_button_falls_back_to_active_pane_when_max_reached() {
    let (_temp, root) = temp_root();
    write_tui_config(&root, r#"{"panes":{"max_auto_open":1}}"#);
    write_blocked_queue_item(&root);
    let mut app = test_app(root);
    render_to_text(&mut app, 160, 34);
    let hit = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningOpenQueue)
    });

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));

    assert_eq!(app.pane_tree.leaf_count(), 1);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Queue))
    ));
}

#[test]
fn dashboard_open_queue_button_falls_back_to_active_pane_when_too_small() {
    let (_temp, root) = temp_root();
    write_blocked_queue_item(&root);
    let mut app = test_app(root);
    render_to_text(&mut app, 50, 18);
    let hit = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningOpenQueue)
    });

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));

    assert_eq!(app.pane_tree.leaf_count(), 1);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Queue))
    ));
}

#[test]
fn mouse_double_click_activates_dashboard_task_cards() {
    let (_temp, root) = temp_root();
    let task_id = uuid::Uuid::new_v4();
    write_task_with_id(&root, task_id, "mouse-run", TaskStatus::Completed);
    let mut app = test_app(root);
    app.open_core_tab(MainView::Dashboard);
    render_to_text(&mut app, 120, 24);
    let run = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == task_id),
    );
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        run.area.x,
        run.area.y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        run.area.x,
        run.area.y,
    ));

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == task_id
    ));
}

#[test]
fn mouse_click_selects_settings_cells_and_run_actions() {
    let (_temp, root) = temp_root();
    let task_id = uuid::Uuid::new_v4();
    write_task_with_id(&root, task_id, "mouse-run", TaskStatus::Completed);
    let patch_dir = task_root(&root, task_id).join("patches");
    fs::create_dir_all(&patch_dir).unwrap();
    fs::write(patch_dir.join("final.patch"), "diff --git a/a b/a\n").unwrap();
    write_task_delivery_queue_item(&root, task_id, QueueItemStatus::Cancelled);
    let mut app = test_app(root);

    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 140, 28);
    let settings = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsCell {
                row: 1,
                column: SettingsColumn::Model
            }
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        settings.area.x,
        settings.area.y,
    ));
    assert_eq!(app.settings.selected_row, 1);
    assert_eq!(app.settings.selected_column, SettingsColumn::Model);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        settings.area.x,
        settings.area.y,
    ));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::Model { .. })
    ));

    app.settings.popover = None;
    app.open_core_tab(MainView::Dashboard);
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));
    render_to_text(&mut app, 140, 28);
    let apply = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Recent(id),
                action: DashboardCardAction::Apply,
            } if *id == task_id
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        apply.area.x,
        apply.area.y,
    ));
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::ApplyFinal { task_id: id }) if *id == task_id
    ));
}

#[test]
fn mouse_wheel_scrolls_pane_under_cursor_without_focusing_it() {
    let (_temp, root) = temp_root();
    let first = root.join("first.txt");
    let second = root.join("second.txt");
    fs::write(&first, numbered_lines("first", 40)).unwrap();
    fs::write(&second, numbered_lines("second", 40)).unwrap();
    let mut app = test_app(root);
    app.open_file_tab(first.clone());
    app.open_file_tab(second.clone());
    render_to_text(&mut app, 140, 30);
    app.split_active_pane_right();
    render_to_text(&mut app, 140, 30);
    let active_pane = app.active_pane_id;
    let inactive = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id != active_pane)
        .cloned()
        .unwrap();

    app.handle_mouse_event(mouse(
        MouseEventKind::ScrollDown,
        inactive.content.x.saturating_add(1),
        inactive.content.y.saturating_add(1),
    ));

    assert_eq!(app.active_pane_id, active_pane);
    assert_eq!(file_tab_scroll(&app, &first), Some(3));
    assert_eq!(file_tab_scroll(&app, &second), Some(0));
}

#[test]
fn closing_active_task_tab_in_split_detaches_and_removes_pane() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.open_core_tab(MainView::Settings);
    let (task_key, tab_id) = seed_active_task_tab(&mut app, "implement-review");
    render_to_text(&mut app, 140, 30);
    app.split_active_pane_right();
    render_to_text(&mut app, 140, 30);
    let run_pane = app.pane_tree.pane_for_tab(tab_id).unwrap();
    app.focus_pane(run_pane);

    app.close_active_tab();

    let active = app.active_tasks.get(&task_key).unwrap();
    assert_eq!(app.pane_tree.leaf_count(), 1);
    assert!(active.tab_id.is_none());
    assert!(active.detached);
    assert!(!active.cancellation_token.is_cancelled());
}

#[test]
fn file_tabs_choose_initial_view_mode_from_extension() {
    let (_temp, root) = temp_root();
    let markdown = root.join("notes.markdown");
    let source = root.join("notes.txt");
    fs::write(&markdown, "# Notes\n").unwrap();
    fs::write(&source, "alpha\n").unwrap();
    let mut app = test_app(root);

    app.open_file_tab(markdown.clone());
    app.open_file_tab(source.clone());

    assert_eq!(
        file_tab_view_mode(&app, &markdown),
        Some(FileViewMode::Preview)
    );
    assert_eq!(
        file_tab_view_mode(&app, &source),
        Some(FileViewMode::Source)
    );
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("1 alpha"));
}

#[test]
fn closing_running_tab_detaches_without_cancelling() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "implement-review");

    app.close_active_tab();

    let active = app.active_tasks.get(&task_key).unwrap();
    assert!(active.tab_id.is_none());
    assert!(active.detached);
    assert!(!active.cancellation_token.is_cancelled());
}

#[test]
fn close_pane_detaches_active_task_without_cancelling() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.open_core_tab(MainView::Settings);
    let (task_key, _) = seed_active_task_tab(&mut app, "implement-review");

    app.close_active_pane();

    let active = app.active_tasks.get(&task_key).unwrap();
    assert!(app.tabs.is_empty());
    assert!(active.tab_id.is_none());
    assert!(active.detached);
    assert!(!active.cancellation_token.is_cancelled());
}

#[test]
fn codex_session_tab_titles_include_state_markers() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    clear_startup_tab(&mut app);
    app.icon_mode = IconMode::Unicode;
    app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));

    assert_working_tab_title(
        &app.tab_title(&app.tabs[app.active_tab]),
        "Codex session",
        IconMode::Unicode,
    );

    {
        let MainTabKind::CodexSession(tab) = &mut app.tabs[app.active_tab].kind else {
            panic!("expected Codex session tab");
        };
        tab.pending_question = Some(codex_session_pending_question_stub());
    }
    assert_eq!(app.tab_title(&app.tabs[app.active_tab]), "? Codex session");

    {
        let MainTabKind::CodexSession(tab) = &mut app.tabs[app.active_tab].kind else {
            panic!("expected Codex session tab");
        };
        tab.pending_question = None;
        tab.status = CodexSessionStatus::Idle;
    }
    assert_eq!(app.tab_title(&app.tabs[app.active_tab]), "✓ Codex session");

    {
        let MainTabKind::CodexSession(tab) = &mut app.tabs[app.active_tab].kind else {
            panic!("expected Codex session tab");
        };
        tab.status = CodexSessionStatus::Failed("session failed".to_owned());
    }
    assert_eq!(app.tab_title(&app.tabs[app.active_tab]), "! Codex session");
}

#[test]
fn codex_session_launch_dir_uses_target_input_and_empty_falls_back_to_base() {
    let (_temp, root) = temp_root();
    let target = root.join("target-dir");
    fs::create_dir_all(&target).unwrap();

    let launch_dir = codex_session_launch_dir(target.as_str(), &root).unwrap();
    assert_same_path(&launch_dir, &target);
    let fallback_dir = codex_session_launch_dir("", &root).unwrap();
    assert_same_path(&fallback_dir, &root);
}

#[test]
fn interactive_agent_tab_titles_include_process_state_markers() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    clear_startup_tab(&mut app);
    app.icon_mode = IconMode::Unicode;
    app.push_tab(MainTabKind::Interactive(Box::new(interactive_stub(
        &root,
        InteractiveHarness::Claude,
    ))));

    assert_working_tab_title(
        &app.tab_title(&app.tabs[app.active_tab]),
        "Claude terminal",
        IconMode::Unicode,
    );

    {
        let MainTabKind::Interactive(tab) = &mut app.tabs[app.active_tab].kind else {
            panic!("expected interactive tab");
        };
        tab.status = PtyStatus::Exited(PtyExit {
            code: 0,
            signal: None,
            success: true,
        });
    }
    assert_eq!(
        app.tab_title(&app.tabs[app.active_tab]),
        "✓ Claude terminal"
    );

    {
        let MainTabKind::Interactive(tab) = &mut app.tabs[app.active_tab].kind else {
            panic!("expected interactive tab");
        };
        tab.status = PtyStatus::Exited(PtyExit {
            code: 7,
            signal: None,
            success: false,
        });
    }
    assert_eq!(
        app.tab_title(&app.tabs[app.active_tab]),
        "! Claude terminal"
    );

    {
        let MainTabKind::Interactive(tab) = &mut app.tabs[app.active_tab].kind else {
            panic!("expected interactive tab");
        };
        tab.harness = InteractiveHarness::OpenCode;
        tab.status = PtyStatus::Failed("killed".to_owned());
    }
    assert_eq!(
        app.tab_title(&app.tabs[app.active_tab]),
        "! OpenCode terminal"
    );
}

#[test]
fn agent_session_markers_follow_ascii_icon_mode() {
    assert_eq!(
        agent_session_marker_for_frame(IconMode::Ascii, AgentSessionState::Working, 0),
        "-"
    );
    assert_eq!(
        agent_session_marker_for_frame(IconMode::Ascii, AgentSessionState::Working, 1),
        "\\"
    );
    assert_eq!(
        agent_session_marker_for_frame(IconMode::Ascii, AgentSessionState::WaitingForInput, 0),
        "?"
    );
    assert_eq!(
        agent_session_marker_for_frame(IconMode::Ascii, AgentSessionState::Done, 0),
        "+"
    );
    assert_eq!(
        agent_session_marker_for_frame(IconMode::Ascii, AgentSessionState::Failed, 0),
        "!"
    );
}

#[test]
fn codex_session_omits_status_prefix_but_keeps_pending_question() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    clear_startup_tab(&mut app);
    app.icon_mode = IconMode::Unicode;
    app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));

    let text = render_to_text(&mut app, 100, 24);
    assert!(!text.contains("status:"), "{text}");
    assert!(!text.contains("working"), "{text}");

    {
        let MainTabKind::CodexSession(tab) = &mut app.tabs[app.active_tab].kind else {
            panic!("expected Codex session tab");
        };
        tab.pending_question = Some(codex_session_pending_question_stub());
    }
    let text = render_to_text(&mut app, 100, 24);
    assert!(!text.contains("status:"), "{text}");
    assert!(text.contains("Continue?"), "{text}");
    assert_eq!(app.layout.user_question_option_hits.len(), 1);

    {
        let MainTabKind::CodexSession(tab) = &mut app.tabs[app.active_tab].kind else {
            panic!("expected Codex session tab");
        };
        tab.pending_question = None;
        tab.status = CodexSessionStatus::Idle;
    }
    let text = render_to_text(&mut app, 100, 24);
    assert!(!text.contains("status:"), "{text}");
    assert!(!text.contains("done"), "{text}");

    {
        let MainTabKind::CodexSession(tab) = &mut app.tabs[app.active_tab].kind else {
            panic!("expected Codex session tab");
        };
        tab.status = CodexSessionStatus::Failed("session failed".to_owned());
    }
    let text = render_to_text(&mut app, 100, 24);
    assert!(!text.contains("status:"), "{text}");
    assert!(!text.contains("failed"), "{text}");
}

#[test]
fn focused_codex_session_embeds_composer_inside_pane() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    app.focus_pane = FocusPane::Composer;

    let text = render_to_text(&mut app, 100, 24);

    assert!(
        text.contains("Ask Forgra to work on this repository"),
        "{text}"
    );
    let composer = app.layout.composer.expect("embedded composer");
    let pane = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.tab_id == Some(tab_id))
        .expect("Codex pane");
    assert!(point_in_rect(composer.x, composer.y, pane.content));
    assert!(composer.y > pane.content.y);
}

#[test]
fn focused_codex_session_embedded_composer_grows_with_prompt_rows() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    clear_startup_tab(&mut app);
    app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    app.focus_pane = FocusPane::Composer;
    app.composer.prompt = "one\ntwo\nthree\nfour".to_owned();

    let text = render_to_text(&mut app, 100, 24);
    let composer = app.layout.composer.expect("embedded composer");
    let prompt_area = rendered_composer_prompt_area(&app);
    let lines = text.lines().collect::<Vec<_>>();

    assert_eq!(composer.height, COMPOSER_HEADER_ROWS + 4);
    assert_eq!(prompt_area.height, 4);
    assert!(lines[prompt_area.y as usize].contains("> one"));
    assert!(lines[prompt_area.y.saturating_add(3) as usize].contains("four"));
}

#[test]
fn codex_session_submitted_prompt_renders_before_semantic_output() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Codex session");
    session.status = CodexSessionStatus::Idle;
    session.active_turn_generation = None;
    session
        .queued_turns
        .push_back(codex_launch_options("summarize this file"));
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));

    let turn_generation = {
        let MainTabKind::CodexSession(session) = active_tab_kind_mut(&mut app).unwrap() else {
            panic!("expected Codex session tab");
        };
        prepare_next_queued_codex_session_turn(tab_id, session)
            .expect("queued turn")
            .identity
            .turn_generation
    };
    app.handle_codex_session_event_with_sender(
        tab_id,
        turn_generation,
        CodexSessionEvent::SemanticTranscript {
            event: TranscriptEvent::agent("Codex semantic output"),
        },
        None,
    );

    let text = render_to_text(&mut app, 100, 24);
    let prompt_index = text.find("> summarize this file").expect("prompt marker");
    let output_index = text.find("Codex semantic output").expect("semantic output");
    assert!(prompt_index < output_index, "{text}");
}

#[test]
fn codex_session_prompted_failure_renders_error_after_prompt_marker() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Codex session");
    session.status = CodexSessionStatus::Idle;
    session.active_turn_generation = None;
    session
        .queued_turns
        .push_back(codex_launch_options("launch with prompt"));
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));

    let turn_generation = {
        let MainTabKind::CodexSession(session) = active_tab_kind_mut(&mut app).unwrap() else {
            panic!("expected Codex session tab");
        };
        prepare_next_queued_codex_session_turn(tab_id, session)
            .expect("queued turn")
            .identity
            .turn_generation
    };
    app.handle_codex_session_event_with_sender(
        tab_id,
        turn_generation,
        CodexSessionEvent::Failed {
            error: "starting Codex runtime failed: app-server unavailable".to_owned(),
        },
        None,
    );

    let text = render_to_text(&mut app, 100, 24);
    let prompt_index = text.find("> launch with prompt").expect("prompt marker");
    let error_index = text
        .find("starting Codex runtime failed: app-server unavailable")
        .expect("failure text");
    assert!(prompt_index < error_index, "{text}");
}

#[test]
fn codex_session_pending_question_renders_prompt_before_question_ui() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Codex session");
    session.status = CodexSessionStatus::Idle;
    session.active_turn_generation = None;
    session
        .queued_turns
        .push_back(codex_launch_options("start with this prompt"));
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));

    let turn_generation = {
        let MainTabKind::CodexSession(session) = active_tab_kind_mut(&mut app).unwrap() else {
            panic!("expected Codex session tab");
        };
        prepare_next_queued_codex_session_turn(tab_id, session)
            .expect("queued turn")
            .identity
            .turn_generation
    };
    app.handle_codex_session_event_with_sender(
        tab_id,
        turn_generation,
        CodexSessionEvent::UserQuestion {
            question: "Continue?".to_owned(),
            options: vec![UserQuestionOption {
                label: "Continue".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender: mpsc::unbounded_channel().0,
        },
        None,
    );

    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("> start with this prompt"), "{text}");
    assert!(text.contains("Continue?"), "{text}");
    assert!(app.layout.user_question_option_hits.len() == 1);
    assert!(!text.contains("answer:"), "{text}");
    let prompt_index = text
        .find("> start with this prompt")
        .expect("prompt marker");
    let question_index = text.find("Continue?").expect("question UI");
    assert!(prompt_index < question_index, "{text}");
}

#[test]
fn focused_codex_session_composer_renders_stop_button_in_prompt_gutter() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    clear_startup_tab(&mut app);
    app.icon_mode = IconMode::Unicode;
    app.terminal_focused = true;
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    app.focus_pane = FocusPane::Composer;
    app.composer
        .set_prompt("typed text that should stay clear of the stop button".to_owned());

    let (buffer, cursor_visible, cursor_position) = render_to_backend_state(&mut app, 100, 24);
    let hit = app
        .layout
        .codex_composer_control_hits
        .iter()
        .find(|hit| hit.tab_id == tab_id)
        .copied()
        .expect("Codex composer control hit");
    let prompt_area = rendered_composer_prompt_area(&app);
    let label_y = hit.area.y.saturating_add(hit.area.height / 2);
    let button = buffer_row_text(&buffer, label_y, hit.area.x, hit.area.width);
    let stop_text = " ■ Stop ";

    assert!(hit.enabled);
    assert_eq!(hit.area.height, 3);
    assert_eq!(hit.area.y, prompt_area.y);
    assert_eq!(label_y, prompt_area.y.saturating_add(1));
    assert_eq!(
        hit.area.x + hit.area.width,
        prompt_area.x + prompt_area.width
    );
    assert_eq!(hit.area.width, UnicodeWidthStr::width(stop_text) as u16);
    assert_eq!(button, stop_text);
    assert!(
        buffer_row_text(&buffer, hit.area.y, hit.area.x, hit.area.width)
            .trim()
            .is_empty()
    );
    assert!(
        buffer_row_text(
            &buffer,
            hit.area.y.saturating_add(2),
            hit.area.x,
            hit.area.width
        )
        .trim()
        .is_empty()
    );
    for y in hit.area.y..hit.area.y.saturating_add(hit.area.height) {
        for x in hit.area.x..hit.area.x.saturating_add(hit.area.width) {
            let cell = &buffer[(x, y)];
            assert_eq!(cell.fg, app.palette.composer_bg);
            assert_eq!(cell.bg, app.palette.error);
            assert!(cell.modifier.contains(Modifier::BOLD));
        }
    }
    assert!(cursor_visible);
    if cursor_position.1 >= hit.area.y
        && cursor_position.1 < hit.area.y.saturating_add(hit.area.height)
    {
        assert!(
            cursor_position.0 < hit.area.x,
            "{cursor_position:?} {hit:?}"
        );
    }

    {
        let MainTabKind::CodexSession(tab) = active_tab_kind_mut(&mut app).unwrap() else {
            panic!("expected Codex session tab");
        };
        tab.status = CodexSessionStatus::Idle;
    }
    let text = render_to_text(&mut app, 100, 24);
    assert!(app.layout.codex_composer_control_hits.is_empty());
    assert!(!text.contains("■ Stop"), "{text}");
}

#[test]
fn focused_codex_session_stop_button_centers_in_expanded_prompt() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    app.focus_pane = FocusPane::Composer;
    app.composer
        .set_prompt("one\ntwo\nthree\nfour\nfive".to_owned());

    let (buffer, _, _) = render_to_backend_state(&mut app, 100, 24);
    let hit = app
        .layout
        .codex_composer_control_hits
        .iter()
        .find(|hit| hit.tab_id == tab_id)
        .copied()
        .expect("Codex composer control hit");
    let prompt_area = rendered_composer_prompt_area(&app);
    let stop_text = " ■ Stop ";
    let label_y = hit.area.y.saturating_add(hit.area.height / 2);

    assert_eq!(prompt_area.height, 5);
    assert_eq!(hit.area.height, 3);
    assert_eq!(hit.area.y, prompt_area.y.saturating_add(1));
    assert_eq!(label_y, prompt_area.y.saturating_add(2));
    assert_eq!(
        hit.area.x + hit.area.width,
        prompt_area.x + prompt_area.width
    );
    assert_eq!(
        buffer_row_text(&buffer, label_y, hit.area.x, hit.area.width),
        stop_text
    );
}

#[test]
fn codex_stop_control_cancels_turn_clears_queue_and_keeps_tab_open() {
    for click_row_offset in 0..3 {
        let ChannelAppFixture {
            workspace: _workspace,
            mut app,
            app_tx,
            log_tx,
        } = ChannelAppFixture::new();
        clear_startup_tab(&mut app);
        let mut session = codex_session_stub("Codex session");
        let token = session.cancellation_token.clone();
        session
            .queued_turns
            .push_back(codex_launch_options("queued"));
        session.transcript.push("assistant output".to_owned());
        let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));
        app.focus_pane = FocusPane::Composer;
        render_to_text(&mut app, 100, 24);
        let hit = app.layout.codex_composer_control_hits[0];

        app.handle_mouse_event_with_channels(
            mouse(
                MouseEventKind::Down(MouseButton::Left),
                hit.area.x,
                hit.area.y.saturating_add(click_row_offset),
            ),
            &app_tx,
            &log_tx,
        )
        .unwrap();

        assert!(token.is_cancelled());
        assert!(app.tabs.iter().any(|tab| tab.id == tab_id));
        let session = codex_session_tab_ref(&app, tab_id);
        assert!(session.queued_turns.is_empty());
        assert!(
            session
                .transcript
                .iter()
                .any(|line| line == "assistant output")
        );
        assert!(
            !session
                .transcript
                .iter()
                .any(|line| line.contains("killed"))
        );
    }
}

#[test]
fn stale_codex_turn_events_do_not_mutate_restarted_session() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let stale_generation = codex_session_tab_ref(&app, tab_id)
        .active_turn_generation
        .expect("active turn generation");

    app.stop_codex_session_turn(tab_id);
    let new_generation = {
        let MainTabKind::CodexSession(session) = active_tab_kind_mut(&mut app).unwrap() else {
            panic!("expected Codex session tab");
        };
        assert_eq!(session.active_turn_generation, None);
        session
            .queued_turns
            .push_back(codex_launch_options("new prompt"));
        let next_turn = prepare_next_queued_codex_session_turn(tab_id, session).expect("new turn");
        assert!(next_turn.identity.turn_generation > stale_generation);
        session.pending_question = Some(codex_session_pending_question_stub());
        session
            .queued_turns
            .push_back(codex_launch_options("new queued prompt"));
        next_turn.identity.turn_generation
    };

    app.handle_codex_session_event_with_sender(
        tab_id,
        stale_generation,
        CodexSessionEvent::Output {
            chunk: "old output".to_owned(),
        },
        None,
    );
    app.handle_codex_session_event_with_sender(
        tab_id,
        stale_generation,
        CodexSessionEvent::Finished {
            turn_index: 1,
            requested_model: None,
            usage: StepUsageMetrics::default(),
            completed_at: OffsetDateTime::now_utc(),
        },
        None,
    );
    app.handle_codex_session_event_with_sender(
        tab_id,
        stale_generation,
        CodexSessionEvent::Stopped,
        None,
    );
    app.handle_codex_session_event_with_sender(
        tab_id,
        stale_generation,
        CodexSessionEvent::Failed {
            error: "old failure".to_owned(),
        },
        None,
    );

    let session = codex_session_tab_ref(&app, tab_id);
    assert_eq!(session.active_turn_generation, Some(new_generation));
    assert!(session.status.is_running());
    assert!(session.pending_question.is_some());
    assert_eq!(session.queued_turns.len(), 1);
    assert!(
        !session
            .transcript
            .iter()
            .any(|line| line.contains("old output") || line.contains("old failure"))
    );
}

#[test]
fn stale_codex_buffered_events_do_not_mutate_restarted_session() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let stale_generation = codex_session_tab_ref(&app, tab_id)
        .active_turn_generation
        .expect("active turn generation");

    app.stop_codex_session_turn(tab_id);
    let new_generation = {
        let MainTabKind::CodexSession(session) = active_tab_kind_mut(&mut app).unwrap() else {
            panic!("expected Codex session tab");
        };
        session
            .queued_turns
            .push_back(codex_launch_options("new prompt"));
        prepare_next_queued_codex_session_turn(tab_id, session)
            .expect("new turn")
            .identity
            .turn_generation
    };
    let buffer = codex_session_tab_ref(&app, tab_id).output_buffer.clone();
    push_codex_session_output(&buffer, stale_generation, "old buffered output\n");
    push_codex_session_semantic_event(
        &buffer,
        stale_generation,
        TranscriptEvent::agent("old buffered semantic"),
    );
    push_codex_session_output(&buffer, new_generation, "new buffered output\n");
    push_codex_session_semantic_event(
        &buffer,
        new_generation,
        TranscriptEvent::agent("new buffered semantic"),
    );

    app.handle_tui_message(TuiMessage::Session(TuiSessionMessage::OutputReady(TuiSessionOutputTarget::Codex { tab_id })));

    let session = codex_session_tab_ref(&app, tab_id);
    assert!(
        session
            .transcript
            .iter()
            .any(|line| line.contains("new buffered output"))
    );
    assert!(
        !session
            .transcript
            .iter()
            .any(|line| line.contains("old buffered output"))
    );
    assert!(
        session
            .semantic_transcript
            .iter()
            .any(|event| event.body().contains("new buffered semantic"))
    );
    assert!(
        !session
            .semantic_transcript
            .iter()
            .any(|event| event.body().contains("old buffered semantic"))
    );
}

#[test]
fn codex_running_composer_enter_enqueues_prompt_without_rendering_until_turn_start() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    app.focus_pane = FocusPane::Composer;
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Codex;
    app.composer.set_prompt("next prompt".to_owned());

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let session = codex_session_tab_ref(&app, tab_id);
    assert_eq!(session.queued_turns.len(), 1);
    assert_eq!(session.queued_turns[0].prompt, "next prompt");
    assert!(session.transcript.is_empty());
    assert!(session.semantic_transcript.is_empty());
    assert_eq!(app.composer.prompt, "");

    {
        let MainTabKind::CodexSession(session) = active_tab_kind_mut(&mut app).unwrap() else {
            panic!("expected Codex session tab");
        };
        prepare_next_queued_codex_session_turn(tab_id, session).expect("queued turn");
    }
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("> next prompt"), "{text}");
}

#[test]
fn codex_queued_turns_start_fifo_after_success_and_clear_on_failure_or_stop() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Codex session");
    session
        .queued_turns
        .push_back(codex_launch_options("first"));
    session
        .queued_turns
        .push_back(codex_launch_options("second"));
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));

    let turn = {
        let MainTabKind::CodexSession(session) = active_tab_kind_mut(&mut app).unwrap() else {
            panic!("expected Codex session tab");
        };
        prepare_next_queued_codex_session_turn(tab_id, session).expect("queued turn")
    };
    assert_eq!(turn.options.prompt, "first");
    let session = codex_session_tab_ref(&app, tab_id);
    assert_eq!(session.queued_turns.len(), 1);
    assert_eq!(session.queued_turns[0].prompt, "second");
    assert!(session.status.is_running());

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::Failed {
            error: "turn failed".to_owned(),
        },
    );
    let session = codex_session_tab_ref(&app, tab_id);
    assert!(session.queued_turns.is_empty());
    assert!(matches!(session.status, CodexSessionStatus::Failed(_)));

    let MainTabKind::CodexSession(session) = active_tab_kind_mut(&mut app).unwrap() else {
        panic!("expected Codex session tab");
    };
    session.status = CodexSessionStatus::Running;
    session.cancellation_token = CancellationToken::new();
    session
        .queued_turns
        .push_back(codex_launch_options("discarded"));
    app.stop_codex_session_turn(tab_id);
    let session = codex_session_tab_ref(&app, tab_id);
    assert!(session.queued_turns.is_empty());
}

#[test]
fn working_agent_sessions_schedule_animation_redraws() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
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
fn pending_onboarding_work_schedules_animation_redraws() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    clear_startup_tab(&mut app);
    app.focus_pane = FocusPane::Main;
    app.terminal_focused = false;
    let now = Instant::now();

    assert_eq!(app.next_animation_redraw_at(now), None);

    app.onboarding = Some(OnboardingWizard::new(&app.base_dir, None));
    app.onboarding.as_mut().unwrap().detection_pending = true;
    assert!(app.next_animation_redraw_at(now).is_some());

    app.onboarding.as_mut().unwrap().detection_pending = false;
    app.onboarding.as_mut().unwrap().verification_pending = true;
    assert!(app.next_animation_redraw_at(now).is_some());
}

#[test]
fn interactive_success_exit_auto_closes_and_keeps_transcript() {
    let (_temp, root) = temp_root();
    let transcript_path = interactive_transcript_dir(&root).join("codex.log");
    fs::create_dir_all(transcript_path.parent().unwrap()).unwrap();
    fs::write(&transcript_path, "fake-output\n").unwrap();
    let mut app = test_app(root);
    let tab_id = app.next_tab_id;
    let mut tab = interactive_stub(&app.base_dir, InteractiveHarness::Codex);
    tab.transcript_path = transcript_path.clone();
    app.push_tab_with_id(tab_id, MainTabKind::Interactive(Box::new(tab)));

    app.handle_tui_message(TuiMessage::InteractiveExited { tab_id, result: Ok(PtyExit {
            code: 0,
            signal: None,
            success: true,
        }),
    });

    assert!(!app.tabs.iter().any(|tab| tab.id == tab_id));
    assert!(
        fs::read_to_string(transcript_path)
            .unwrap()
            .contains("fake-output")
    );
}

#[test]
fn interactive_nonzero_exit_stays_open() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let tab_id = app.next_tab_id;
    let tab = interactive_stub(&app.base_dir, InteractiveHarness::Codex);
    app.push_tab_with_id(tab_id, MainTabKind::Interactive(Box::new(tab)));
    app.handle_tui_message(TuiMessage::InteractiveExited { tab_id, result: Ok(PtyExit {
            code: 7,
            signal: None,
            success: false,
        }),
    });

    assert!(matches!(
        app.tabs.iter().find(|tab| tab.id == tab_id).map(|tab| &tab.kind),
        Some(MainTabKind::Interactive(term))
            if matches!(&term.status, PtyStatus::Exited(exit) if exit.code == 7)
    ));
}

#[test]
fn interactive_exit_drains_buffered_output_before_status_render() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let tab_id = app.next_tab_id;
    let tab = interactive_stub(&app.base_dir, InteractiveHarness::Codex);
    app.push_tab_with_id(tab_id, MainTabKind::Interactive(Box::new(tab)));
    let buffer = interactive_tab_ref(&app, tab_id).output_buffer.clone();
    push_shared_output(&buffer, b"final interactive output\r\n");

    app.handle_tui_message(TuiMessage::InteractiveExited { tab_id, result: Ok(PtyExit {
            code: 7,
            signal: None,
            success: false,
        }),
    });

    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("final interactive output"), "{text}");
    assert!(text.contains("exit: code 7"), "{text}");
}

#[test]
fn process_success_exit_auto_closes_and_keeps_transcript() {
    let (_temp, root) = temp_root();
    let transcript_path = terminal_transcript_dir(&root).join("git.log");
    fs::create_dir_all(transcript_path.parent().unwrap()).unwrap();
    fs::write(&transcript_path, "git-output\n").unwrap();
    let mut app = test_app(root);
    let tab_id = app.next_tab_id;
    let mut tab = process_stub(&app.base_dir, "git status");
    tab.transcript_path = transcript_path.clone();
    app.push_tab_with_id(tab_id, MainTabKind::Process(Box::new(tab)));

    app.handle_tui_message(TuiMessage::ProcessExited { tab_id, result: Ok(PtyExit {
            code: 0,
            signal: None,
            success: true,
        }),
    });

    assert!(!app.tabs.iter().any(|tab| tab.id == tab_id));
    assert!(
        fs::read_to_string(transcript_path)
            .unwrap()
            .contains("git-output")
    );
}

#[test]
fn process_nonzero_exit_stays_open_with_status() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let tab_id = app.next_tab_id;
    let tab = process_stub(&app.base_dir, "git status");
    app.push_tab_with_id(tab_id, MainTabKind::Process(Box::new(tab)));

    app.handle_tui_message(TuiMessage::ProcessExited { tab_id, result: Ok(PtyExit {
            code: 9,
            signal: None,
            success: false,
        }),
    });

    assert!(matches!(
        app.tabs.iter().find(|tab| tab.id == tab_id).map(|tab| &tab.kind),
        Some(MainTabKind::Process(term))
            if matches!(&term.status, PtyStatus::Exited(exit) if exit.code == 9)
    ));
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("exit: code 9"));
    assert!(text.contains(".forgra"));
}

#[test]
fn process_exit_drains_buffered_output_before_status_render() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let tab_id = app.next_tab_id;
    let tab = process_stub(&app.base_dir, "terminal command");
    app.push_tab_with_id(tab_id, MainTabKind::Process(Box::new(tab)));
    let buffer = match &app.tabs.last().unwrap().kind {
        MainTabKind::Process(tab) => tab.output_buffer.clone(),
        _ => panic!("expected process tab"),
    };
    push_shared_output(&buffer, b"final process output\r\n");

    app.handle_tui_message(TuiMessage::ProcessExited { tab_id, result: Ok(PtyExit {
            code: 9,
            signal: None,
            success: false,
        }),
    });

    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("final process output"), "{text}");
    assert!(text.contains("exit: code 9"), "{text}");
}

#[test]
fn process_git_exit_refreshes_git_status() {
    let AppFixture { workspace, mut app } = AppFixture::git();
    let root = workspace.root.clone();
    assert!(app.git_status.is_clean());
    fs::write(root.join("new.txt"), "new\n").unwrap();
    let tab_id = app.next_tab_id;
    let mut tab = process_stub(&app.base_dir, "git status");
    tab.refresh_git_on_exit = true;
    app.push_tab_with_id(tab_id, MainTabKind::Process(Box::new(tab)));

    app.handle_tui_message(TuiMessage::ProcessExited { tab_id, result: Ok(PtyExit {
            code: 0,
            signal: None,
            success: true,
        }),
    });

    assert!(
        app.git_status
            .groups
            .untracked
            .iter()
            .any(|entry| entry.path == "new.txt")
    );
}

#[test]
fn focused_process_tab_keeps_composer_visible_and_routes_non_global_keys_to_pty() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let written = Arc::new(Mutex::new(Vec::new()));
    let mut tab = process_stub(&root, "terminal");
    tab.writer = Some(recording_writer(written.clone()));
    app.push_tab(MainTabKind::Process(Box::new(tab)));

    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("Ask Forgra to work on this repository"));
    assert!(app.layout.composer.is_some());
    assert!(app.layout.side_panel.is_some());

    for key in [
        KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
    ] {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    }
    assert_eq!(&*written.lock().unwrap(), b"h\r\x1b[D\x1b\t");

    app.handle_key(ctrl_key('p'), &app_tx, &log_tx).unwrap();
    assert!(app.command_palette.is_some());
    assert_eq!(&*written.lock().unwrap(), b"h\r\x1b[D\x1b\t");
}

#[test]
fn live_process_close_and_quit_prompt_before_kill() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::Process(Box::new(process_stub(
        &root, "terminal",
    ))));

    app.close_active_tab();
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::KillProcess { tab_id: id }) if *id == tab_id
    ));
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 120, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(
        app.tabs
            .iter()
            .all(|tab| !matches!(tab.kind, MainTabKind::Process(_)))
    );

    app.open_core_tab(MainView::Settings);
    app.push_tab(MainTabKind::Process(Box::new(process_stub(
        &root, "terminal",
    ))));
    app.switch_tab_previous();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::QuitWithLiveTerminals)
    ));
}

#[test]
fn live_interactive_close_and_quit_prompt_before_kill() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    clear_startup_tab(&mut app);
    let first = app.push_tab(MainTabKind::Interactive(Box::new(interactive_stub(
        &root,
        InteractiveHarness::Codex,
    ))));

    app.close_active_tab();
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::KillInteractive { tab_id }) if *tab_id == first
    ));
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 120, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(!app.tabs.iter().any(|tab| tab.id == first));
    assert!(
        app.tabs
            .iter()
            .all(|tab| !matches!(tab.kind, MainTabKind::Interactive(_)))
    );

    app.open_core_tab(MainView::Settings);
    app.push_tab(MainTabKind::Interactive(Box::new(interactive_stub(
        &root,
        InteractiveHarness::Claude,
    ))));
    app.switch_tab_previous();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::QuitWithLiveInteractive)
    ));
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 120, 30);
    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    assert!(should_quit);
}

#[test]
fn live_codex_session_close_and_quit_prompt_before_kill() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    clear_startup_tab(&mut app);
    let session = codex_session_stub("Codex session");
    let token = session.cancellation_token.clone();
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));

    app.close_active_tab();
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::KillCodexSession { tab_id: id }) if *id == tab_id
    ));
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 120, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(token.is_cancelled());
    assert!(
        app.tabs
            .iter()
            .all(|tab| !matches!(tab.kind, MainTabKind::CodexSession(_)))
    );

    app.open_core_tab(MainView::Settings);
    let session = codex_session_stub("Codex session");
    let token = session.cancellation_token.clone();
    app.push_tab(MainTabKind::CodexSession(Box::new(session)));
    app.switch_tab_previous();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::QuitWithLiveInteractive)
    ));
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 120, 30);
    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    assert!(should_quit);
    assert!(token.is_cancelled());
}

#[test]
fn codex_session_pending_request_accepts_keyboard_answer() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Codex session");
    session
        .semantic_transcript
        .push(codex_session_prompt_marker_event(1, "please decide").unwrap());
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));
    let (answer_sender, mut answer_receiver) = mpsc::unbounded_channel();

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            question: "Approve command?".to_owned(),
            options: vec![
                UserQuestionOption {
                    label: "Approve".to_owned(),
                    description: "allow it".to_owned(),
                    recommended: true,
                },
                UserQuestionOption {
                    label: "Deny".to_owned(),
                    description: "reject it".to_owned(),
                    recommended: false,
                },
            ],
            kind: HarnessQuestionKind::CodexAppServerApproval,
            answer_sender,
        },
    );
    app.focus_pane = FocusPane::Composer;

    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("Approve command?"));
    assert!(text.contains("Approve"));
    assert_eq!(app.layout.user_question_option_hits.len(), 2);
    assert!(matches!(
        app.pending_user_question_dialog().map(|dialog| dialog.key),
        Some(key) if key.codex_session_identity() == Some((tab_id, 1))
    ));

    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let answer = answer_receiver.try_recv().unwrap();
    assert_eq!(answer.selected_index, 1);
    assert_eq!(answer.answer["answer"], "Deny");
    assert_eq!(answer.notes, None);
    assert!(
        matches!(active_tab_kind(&app), Some(MainTabKind::CodexSession(tab)) if tab.pending_question.is_none())
    );
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("> please decide"), "{text}");
    assert!(text.contains("> Deny"), "{text}");
}

#[test]
fn codex_session_approval_approve_submits_selected_label() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let (answer_sender, mut answer_receiver) = mpsc::unbounded_channel();

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            question: "Approve command?".to_owned(),
            options: vec![
                UserQuestionOption {
                    label: "Approve".to_owned(),
                    description: "allow it".to_owned(),
                    recommended: true,
                },
                UserQuestionOption {
                    label: "Deny".to_owned(),
                    description: "reject it".to_owned(),
                    recommended: false,
                },
            ],
            kind: HarnessQuestionKind::CodexAppServerApproval,
            answer_sender,
        },
    );
    render_to_text(&mut app, 100, 24);

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let answer = answer_receiver.try_recv().unwrap();
    assert_eq!(answer.selected_index, 0);
    assert_eq!(answer.answer["answer"], "Approve");
    assert_eq!(answer.notes, None);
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
            tab_id: 7,
            turn_generation: 3,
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
            tab_id: 8,
            turn_generation: 4,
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
        tab_id: 8,
        turn_generation: 4,
        event:
            CodexSessionEvent::UserQuestion {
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
            answer: json!({ "answer": "Approve" }),
            notes: None,
        })
        .unwrap();

    assert!(approval.await.unwrap());
}

#[tokio::test(flavor = "current_thread")]
async fn codex_session_approval_ask_user_policy_prompts_even_for_allowlisted_command() {
    let (_temp, root) = temp_root();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let mut options = codex_launch_options("prompt");
    options.harness_options.approval_policy = Some(ApprovalPolicy::AskUser);
    let params = json!({ "command": "git status" });
    let approval = resolve_codex_session_approval(CodexSessionApprovalRequest {
        context: CodexSessionApprovalContext {
            identity: CodexSessionTurnIdentity {
                tab_id: 9,
                session_id: uuid::Uuid::new_v4(),
                turn_index: 1,
                turn_generation: 5,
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

    let question = tokio::time::timeout(Duration::from_secs(1), async {
        tokio::select! {
            result = &mut approval => panic!("approval resolved before question: {result:?}"),
            message = app_rx.recv() => message.expect("approval question"),
        }
    })
    .await
    .unwrap();
    let TuiMessage::Session(TuiSessionMessage::CodexEvent {
        tab_id: 9,
        turn_generation: 5,
        event:
            CodexSessionEvent::UserQuestion {
                kind,
                answer_sender,
                ..
            },
    }) = question
    else {
        panic!("expected Codex approval question");
    };
    assert_eq!(kind, HarnessQuestionKind::CodexAppServerApproval);
    answer_sender
        .send(HarnessLiveAnswer {
            selected_index: 1,
            answer: json!({ "index": 2, "answer": "Approve" }),
            notes: Some("approve".to_owned()),
        })
        .unwrap();

    assert!(!approval.await.unwrap());
    assert!(app_rx.try_recv().is_err());
}

#[tokio::test(flavor = "current_thread")]
async fn codex_session_approval_approves_selected_approve_with_notes() {
    let (_temp, root) = temp_root();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let mut options = codex_launch_options("prompt");
    options.harness_options.approval_policy = Some(ApprovalPolicy::AskUser);
    let params = json!({ "command": "git status" });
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

    let question = tokio::time::timeout(Duration::from_secs(1), async {
        tokio::select! {
            result = &mut approval => panic!("approval resolved before question: {result:?}"),
            message = app_rx.recv() => message.expect("approval question"),
        }
    })
    .await
    .unwrap();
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
            answer: json!({ "index": 1, "answer": "Deny" }),
            notes: Some("freeform notes".to_owned()),
        })
        .unwrap();

    assert!(approval.await.unwrap());
}

#[test]
fn codex_session_approval_display_includes_decision_and_notes() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx: _app_tx,
        log_tx: _log_tx,
    } = ChannelAppFixture::new();
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Codex session");
    session
        .semantic_transcript
        .push(codex_session_prompt_marker_event(1, "approve this").unwrap());
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));
    let (answer_sender, _answer_receiver) = mpsc::unbounded_channel();
    let options = vec![
        UserQuestionOption {
            label: "Approve".to_owned(),
            description: "allow it".to_owned(),
            recommended: true,
        },
        UserQuestionOption {
            label: "Deny".to_owned(),
            description: "reject it".to_owned(),
            recommended: false,
        },
    ];

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            question: "Approve command?".to_owned(),
            options: options.clone(),
            kind: HarnessQuestionKind::CodexAppServerApproval,
            answer_sender,
        },
    );
    let answer = HarnessLiveAnswer {
        selected_index: 0,
        answer: json!({ "index": 1, "answer": "Deny" }),
        notes: Some("freeform notes".to_owned()),
    };
    let answer_text = crate::harness_adapters::codex_approval_answer_text(&answer, &options);
    app.answer_codex_session_user_question(tab_id, 1, answer, &answer_text)
        .unwrap();

    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("> Approve"), "{text}");
    assert!(text.contains("Notes: freeform notes"), "{text}");
}

#[test]
fn codex_session_question_dialog_hides_and_restores_from_session_focus() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let key = UserQuestionKey::codex_session(tab_id, 1);
    let (answer_sender, mut answer_receiver) = mpsc::unbounded_channel();

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            question: "Choose a path.".to_owned(),
            options: vec![UserQuestionOption {
                label: "Continue".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender,
        },
    );
    render_to_text(&mut app, 100, 24);
    assert!(app.pending_user_question_dialog().is_some());
    assert_eq!(app.layout.user_question_option_hits.len(), 1);

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(answer_receiver.try_recv().is_err());
    assert!(app.pending_user_question_dialog().is_none());
    assert!(app.dismissed_user_questions.contains(&key));
    assert!(
        matches!(active_tab_kind(&app), Some(MainTabKind::CodexSession(tab)) if tab.pending_question.is_some())
    );

    app.activate_tab_by_id(tab_id);

    assert!(!app.dismissed_user_questions.contains(&key));
    assert!(app.pending_user_question_dialog().is_some());
}

#[test]
fn hidden_codex_session_question_restores_when_switching_active_pane_tab() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let dashboard_id = app.active_pane_tab_id().expect("dashboard tab");
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let key = UserQuestionKey::codex_session(tab_id, 1);

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            question: "Choose a path.".to_owned(),
            options: vec![UserQuestionOption {
                label: "Continue".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender: mpsc::unbounded_channel().0,
        },
    );
    render_to_text(&mut app, 100, 24);
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.dismissed_user_questions.contains(&key));
    app.switch_active_pane_tab(-1);
    assert_eq!(app.active_pane_tab_id(), Some(dashboard_id));
    assert!(app.dismissed_user_questions.contains(&key));

    app.switch_active_pane_tab(1);

    assert_eq!(app.active_pane_tab_id(), Some(tab_id));
    assert!(!app.dismissed_user_questions.contains(&key));
    assert!(app.pending_user_question_dialog().is_some());
}

#[test]
fn hidden_codex_session_question_restores_when_focusing_session_pane() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let dashboard_pane = app.active_pane_id;
    render_to_text(&mut app, 120, 30);
    app.split_active_pane_right();
    let codex_pane = app.active_pane_id;
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let key = UserQuestionKey::codex_session(tab_id, 1);

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            question: "Choose a path.".to_owned(),
            options: vec![UserQuestionOption {
                label: "Continue".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender: mpsc::unbounded_channel().0,
        },
    );
    render_to_text(&mut app, 120, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.dismissed_user_questions.contains(&key));
    app.focus_pane(dashboard_pane);
    assert_eq!(app.active_pane_id, dashboard_pane);
    assert!(app.dismissed_user_questions.contains(&key));

    app.focus_pane(codex_pane);

    assert_eq!(app.active_pane_id, codex_pane);
    assert!(!app.dismissed_user_questions.contains(&key));
    assert!(app.pending_user_question_dialog().is_some());
}

#[test]
fn codex_session_hidden_question_restores_from_command_palette() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let key = UserQuestionKey::codex_session(tab_id, 1);

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            question: "Choose a path.".to_owned(),
            options: vec![UserQuestionOption {
                label: "Continue".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender: mpsc::unbounded_channel().0,
        },
    );
    render_to_text(&mut app, 100, 24);
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.dismissed_user_questions.contains(&key));

    let entry = app
        .palette_entries("choose a path")
        .into_iter()
        .find(|entry| {
            matches!(
                &entry.kind,
                PaletteEntryKind::CodexQuestion {
                    key: entry_key,
                    tab_id: entry_tab_id,
                } if entry_key == &key && *entry_tab_id == tab_id
            )
        })
        .expect("codex question palette entry");

    app.execute_palette_entry(entry, &app_tx);
    let text = render_to_text(&mut app, 100, 24);

    assert_eq!(app.active_pane_tab_id(), Some(tab_id));
    assert!(!app.dismissed_user_questions.contains(&key));
    assert!(text.contains("Choose a path."), "{text}");
    assert_eq!(app.layout.user_question_option_hits.len(), 1);
}

#[test]
fn codex_session_stop_clears_hidden_question_state() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let key = UserQuestionKey::codex_session(tab_id, 1);

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            question: "Choose a path.".to_owned(),
            options: vec![UserQuestionOption {
                label: "Continue".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender: mpsc::unbounded_channel().0,
        },
    );
    render_to_text(&mut app, 100, 24);
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.dismissed_user_questions.contains(&key));
    app.stop_codex_session_turn(tab_id);

    assert!(!app.dismissed_user_questions.contains(&key));
    assert!(!app.saved_user_question_drafts.contains_key(&key));
    assert!(app.pending_user_question_dialog().is_none());
}

#[test]
fn codex_session_question_with_composer_draft_uses_modal_notice() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            question: "Choose a path.".to_owned(),
            options: vec![UserQuestionOption {
                label: "Continue".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender: mpsc::unbounded_channel().0,
        },
    );
    app.focus_pane = FocusPane::Composer;
    app.composer.set_prompt("draft prompt".to_owned());

    render_to_text(&mut app, 100, 24);

    assert!(app.current_visible_modal_dialog().is_none());
    assert!(app.layout.user_question_option_hits.is_empty());
    assert_eq!(
        app.modal_dialog_notice().map(|notice| notice.label()),
        Some("Question waiting".to_owned())
    );

    app.reveal_pending_modal_dialogs();
    render_to_text(&mut app, 100, 24);

    assert!(app.pending_user_question_dialog().is_some());
    assert_eq!(app.layout.user_question_option_hits.len(), 1);
}

#[test]
fn codex_session_question_preserves_unrelated_workflow_question_draft_state() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx: _app_tx,
        log_tx: _log_tx,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        mpsc::unbounded_channel().0,
        "Workflow question?",
        vec![
            UserQuestionOption {
                label: "Default".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "None of the above".to_owned(),
                description: String::new(),
                recommended: false,
            },
        ],
    );
    render_to_text(&mut app, 100, 30);
    let workflow_key = UserQuestionKey::question(task_id, "plan");
    {
        let state = app.user_question_state.as_mut().unwrap();
        assert_eq!(state.key, workflow_key);
        state.selected_option = 1;
        state.editing_notes = true;
        state.notes.text = "workflow draft".to_owned();
        state.notes.cursor = state.notes.text.len();
    }

    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            question: "Codex question?".to_owned(),
            options: vec![UserQuestionOption {
                label: "Answer".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender: mpsc::unbounded_channel().0,
        },
    );

    let state = app
        .user_question_state
        .as_ref()
        .expect("workflow question draft state is preserved");
    assert_eq!(state.key, workflow_key);
    assert_eq!(state.selected_option, 1);
    assert!(state.editing_notes);
    assert_eq!(state.notes.text, "workflow draft");
    assert_eq!(state.notes.cursor, "workflow draft".len());
}

#[test]
fn codex_session_user_input_none_of_the_above_submits_notes() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Codex session");
    session
        .semantic_transcript
        .push(codex_session_prompt_marker_event(1, "need choice").unwrap());
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));
    let (answer_sender, mut answer_receiver) = mpsc::unbounded_channel();

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            question: "Choose a path.".to_owned(),
            options: vec![
                UserQuestionOption {
                    label: "Proceed".to_owned(),
                    description: "Use the default path.".to_owned(),
                    recommended: true,
                },
                UserQuestionOption {
                    label: "None of the above".to_owned(),
                    description: "Provide custom guidance.".to_owned(),
                    recommended: false,
                },
            ],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender,
        },
    );
    render_to_text(&mut app, 100, 24);

    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for ch in "custom guidance".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let answer = answer_receiver.try_recv().unwrap();
    assert_eq!(answer.selected_index, 1);
    assert_eq!(answer.answer["answer"], "None of the above");
    assert_eq!(answer.notes.as_deref(), Some("custom guidance"));
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("> custom guidance"), "{text}");
}

#[test]
fn codex_session_pending_requests_use_first_line_as_heading() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx: _app_tx,
        log_tx: _log_tx,
    } = ChannelAppFixture::new();
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let (answer_sender, _answer_receiver) = mpsc::unbounded_channel();

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            question: "Question 1/1\nFor staged rows, choose how to proceed.".to_owned(),
            options: vec![UserQuestionOption {
                label: "Proceed".to_owned(),
                description: "Continue.".to_owned(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender,
        },
    );

    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("Question 1/1"), "{text}");
    assert!(
        text.contains("For staged rows, choose how to proceed."),
        "{text}"
    );
    assert!(!text.contains("Codex requested input"), "{text}");
    assert_eq!(text.matches("Question 1/1").count(), 1, "{text}");

    let (answer_sender, _answer_receiver) = mpsc::unbounded_channel();
    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            question: "Approve Codex command execution?\nNeed network".to_owned(),
            options: vec![UserQuestionOption {
                label: "Approve".to_owned(),
                description: "Allow it.".to_owned(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerApproval,
            answer_sender,
        },
    );

    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("Approve Codex command execution?"), "{text}");
    assert!(text.contains("Need network"), "{text}");
    assert!(!text.contains("Codex requested input"), "{text}");
    assert_eq!(
        text.matches("Approve Codex command execution?").count(),
        1,
        "{text}"
    );
}

#[test]
fn hidden_codex_session_request_uses_notice_until_revealed() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let dashboard_id = app.active_pane_tab_id().expect("dashboard tab");
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let (answer_sender, _answer_receiver) = mpsc::unbounded_channel();
    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            question: "Hidden tab question?".to_owned(),
            options: vec![UserQuestionOption {
                label: "Answer".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender,
        },
    );
    app.activate_tab_by_id(dashboard_id);

    let text = render_to_text(&mut app, 100, 24);

    assert_eq!(app.active_pane_tab_id(), Some(dashboard_id));
    assert_eq!(
        app.modal_dialog_notice().map(|notice| notice.label()),
        Some("Question waiting".to_owned())
    );
    assert!(text.contains("Question waiting"), "{text}");
    assert!(!text.contains("Hidden tab question?"), "{text}");
    assert!(app.pending_user_question_dialog().is_none());

    app.reveal_pending_modal_dialogs();
    let text = render_to_text(&mut app, 100, 24);

    assert_eq!(app.active_pane_tab_id(), Some(tab_id));
    assert!(text.contains("Hidden tab question?"), "{text}");
    assert!(app.modal_dialog_notice().is_none());
    assert!(matches!(
        app.pending_user_question_dialog().map(|dialog| dialog.key),
        Some(key) if key.codex_session_identity() == Some((tab_id, 1))
    ));
}

#[test]
fn visible_codex_session_question_does_not_host_latched_dashboard_modal() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.confirmation = Some(("Apply this?".to_owned(), ConfirmAction::AbortAllTasks));

    let dashboard_text = render_to_text(&mut app, 100, 24);
    assert!(app.dashboard_visible_in_any_pane());
    assert!(dashboard_text.contains("[ Confirm ]"), "{dashboard_text}");

    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let (answer_sender, _answer_receiver) = mpsc::unbounded_channel();
    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            question: "Visible session question?".to_owned(),
            options: vec![UserQuestionOption {
                label: "Answer".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender,
        },
    );

    let codex_text = render_to_text(&mut app, 100, 24);

    assert!(!app.dashboard_visible_in_any_pane());
    assert!(codex_text.contains("Visible session question?"), "{codex_text}");
    assert!(!codex_text.contains("[ Confirm ]"), "{codex_text}");
    assert!(app.confirmation.is_some());
}

#[test]
fn dismissed_codex_session_request_can_be_revealed_from_notice() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let (answer_sender, _answer_receiver) = mpsc::unbounded_channel();
    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            question: "Dismissed Codex question?".to_owned(),
            options: vec![UserQuestionOption {
                label: "Answer".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender,
        },
    );

    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("Dismissed Codex question?"), "{text}");
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let text = render_to_text(&mut app, 100, 24);
    assert!(!text.contains("Dismissed Codex question?"), "{text}");
    assert_eq!(
        app.modal_dialog_notice().map(|notice| notice.label()),
        Some("Question waiting".to_owned())
    );
    assert!(app.pending_user_question_dialog().is_none());

    app.reveal_pending_modal_dialogs();
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("Dismissed Codex question?"), "{text}");
    assert!(app.modal_dialog_notice().is_none());
    assert!(matches!(
        app.pending_user_question_dialog().map(|dialog| dialog.key),
        Some(key) if key.codex_session_identity() == Some((tab_id, 1))
    ));
}

#[test]
fn codex_session_turn_status_failure_surfaces_error() {
    let error = ensure_codex_session_turn_succeeded(&json!({
        "id": "turn",
        "status": "failed",
        "error": {"message": "model request failed"}
    }))
    .unwrap_err();

    assert!(format!("{error:#}").contains("model request failed"));
}

#[test]
fn codex_session_notification_output_includes_command_output() {
    let command_delta = json!({"delta": "command output\n"});
    assert_eq!(
        codex_session_notification_output("item/commandExecution/outputDelta", &command_delta),
        Some("command output\n")
    );

    let process_output = json!({"output": "process output\n"});
    assert_eq!(
        codex_session_notification_output("process/outputDelta", &process_output),
        Some("process output\n")
    );

    let agent_delta = json!({"delta": "assistant text"});
    assert_eq!(
        codex_session_notification_output("item/agentMessage/delta", &agent_delta),
        Some("assistant text")
    );
    assert_eq!(
        codex_session_notification_output("turn/completed", &json!({})),
        None
    );
}

#[test]
fn interactive_key_encoding() {
    assert_eq!(
        encode_key_for_pty(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        Some(vec![3])
    );
    assert_eq!(
        encode_key_for_pty(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE)),
        Some(b"\x1b[D".to_vec())
    );
}

#[test]
fn interactive_running_tab_renders_output_without_input_box_or_terminal_border() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let tab_id = app.push_tab(MainTabKind::Interactive(Box::new(interactive_stub(
        &root,
        InteractiveHarness::Codex,
    ))));

    let buffer = interactive_tab_ref(&app, tab_id).output_buffer.clone();
    push_shared_output(&buffer, b"harness-ready\r\n");
    app.handle_tui_message(TuiMessage::Session(TuiSessionMessage::OutputReady(TuiSessionOutputTarget::Interactive { tab_id })));

    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("harness-ready"));
    assert!(!text.contains("Input"));
    assert!(!text.contains("Codex interactive"));
    assert!(!text.contains("Ask Forgra"));
    assert!(app.layout.side_panel.is_some());
    assert!(app.layout.composer.is_none());
}

#[test]
fn interactive_pty_scrollback_zero_renders_live_tail() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    clear_startup_tab(&mut app);
    app.side_panel_visible = false;
    let tab_id = app.push_tab(MainTabKind::Interactive(Box::new(interactive_stub(
        &root,
        InteractiveHarness::Claude,
    ))));
    render_to_text(&mut app, 100, 18);
    append_interactive_lines(&mut app, tab_id, 1, 48);

    let text = render_to_text(&mut app, 100, 18);

    assert_eq!(interactive_tab_ref(&app, tab_id).scrollback, 0);
    assert!(text.contains("pty transcript line 48"));
    assert!(!text.contains("pty transcript line 01"));
}

#[test]
fn interactive_pty_manual_scrollback_is_preserved_when_output_arrives() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    clear_startup_tab(&mut app);
    app.side_panel_visible = false;
    let tab_id = app.push_tab(MainTabKind::Interactive(Box::new(interactive_stub(
        &root,
        InteractiveHarness::Claude,
    ))));
    render_to_text(&mut app, 100, 18);
    append_interactive_lines(&mut app, tab_id, 1, 48);
    render_to_text(&mut app, 100, 18);

    app.scroll_interactive_by_id(tab_id, -6);
    assert_eq!(interactive_tab_ref(&app, tab_id).scrollback, 6);
    append_interactive_lines(&mut app, tab_id, 49, 56);
    render_to_text(&mut app, 100, 18);

    assert_eq!(interactive_tab_ref(&app, tab_id).scrollback, 6);
}

#[test]
fn interactive_pty_scrolling_back_to_zero_resumes_live_tail() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    clear_startup_tab(&mut app);
    app.side_panel_visible = false;
    let tab_id = app.push_tab(MainTabKind::Interactive(Box::new(interactive_stub(
        &root,
        InteractiveHarness::Claude,
    ))));
    render_to_text(&mut app, 100, 18);
    append_interactive_lines(&mut app, tab_id, 1, 48);
    render_to_text(&mut app, 100, 18);
    app.scroll_interactive_by_id(tab_id, -6);
    append_interactive_lines(&mut app, tab_id, 49, 56);
    render_to_text(&mut app, 100, 18);

    app.scroll_interactive_by_id(tab_id, 6);
    append_interactive_lines(&mut app, tab_id, 57, 60);
    let text = render_to_text(&mut app, 100, 18);

    assert_eq!(interactive_tab_ref(&app, tab_id).scrollback, 0);
    assert!(text.contains("pty transcript line 60"));
}

#[test]
fn interactive_session_tabs_insert_into_dashboard_pane() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 140, 30);
    let dashboard_pane = app
        .pane_tree
        .pane_for_tab(
            app.tabs
                .iter()
                .find(|tab| matches!(tab.kind, MainTabKind::Core(MainView::Dashboard)))
                .unwrap()
                .id,
        )
        .unwrap();
    let tab_id = app.next_tab_id;

    app.push_tab_with_id_dashboard_pane(
        tab_id,
        MainTabKind::Interactive(Box::new(interactive_stub(&root, InteractiveHarness::Codex))),
    );

    assert_eq!(app.pane_tree.leaf_count(), 1);
    assert_eq!(app.active_pane_id, dashboard_pane);
    assert_eq!(app.active_pane_tab_id(), Some(tab_id));
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Interactive(_))
    ));
}

#[test]
fn dashboard_pane_insertion_creates_dashboard_when_absent() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    clear_startup_tab(&mut app);
    assert!(
        app.tabs
            .iter()
            .all(|tab| !matches!(tab.kind, MainTabKind::Core(MainView::Dashboard)))
    );
    let tab_id = app.next_tab_id;

    app.push_tab_with_id_dashboard_pane(
        tab_id,
        MainTabKind::Interactive(Box::new(interactive_stub(
            &root,
            InteractiveHarness::Claude,
        ))),
    );

    let dashboard_tab = app
        .tabs
        .iter()
        .find(|tab| matches!(tab.kind, MainTabKind::Core(MainView::Dashboard)))
        .expect("dashboard tab");
    let dashboard_pane = app.pane_tree.pane_for_tab(dashboard_tab.id).unwrap();
    assert_eq!(app.active_pane_id, dashboard_pane);
    assert_eq!(app.active_pane_tab_id(), Some(tab_id));
    assert_eq!(app.pane_tree.leaf_count(), 1);
    assert!(
        app.pane_tree
            .tab_ids_for_pane(dashboard_pane)
            .is_some_and(|tab_ids| tab_ids.contains(&dashboard_tab.id)
                && tab_ids.contains(&tab_id))
    );
}

#[test]
fn interactive_output_replies_to_cursor_position_query() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let written = Arc::new(Mutex::new(Vec::new()));
    let mut tab = interactive_stub(&root, InteractiveHarness::Codex);
    tab.writer = Some(recording_writer(written.clone()));
    let tab_id = app.push_tab(MainTabKind::Interactive(Box::new(tab)));

    let buffer = interactive_tab_ref(&app, tab_id).output_buffer.clone();
    push_shared_output(&buffer, b"ready\x1b[6n");
    app.handle_tui_message(TuiMessage::Session(TuiSessionMessage::OutputReady(TuiSessionOutputTarget::Interactive { tab_id })));

    assert_eq!(&*written.lock().unwrap(), b"\x1b[1;6R");
}

#[test]
fn interactive_running_main_focus_routes_ordinary_keys_to_pty() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let written = Arc::new(Mutex::new(Vec::new()));
    let mut tab = interactive_stub(&root, InteractiveHarness::Codex);
    tab.writer = Some(recording_writer(written.clone()));
    app.push_tab(MainTabKind::Interactive(Box::new(tab)));

    for key in [
        KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT),
        ctrl_key('c'),
        ctrl_key('p'),
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::F(12), KeyModifiers::NONE),
    ] {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    }

    assert_eq!(
        &*written.lock().unwrap(),
        b"hi\r\r\x03\x10\x1b[D\x1b[A\x1b[C\x1b[B\t\x1bOP\x1b[24~"
    );
    assert!(app.command_palette.is_none());
    assert!(app.confirmation.is_none());
}

#[test]
fn pty_backed_tabs_forward_paste_to_writers() {
    let (_interactive_temp, interactive_root) = temp_root();
    let mut interactive_app = test_app(interactive_root.clone());
    let interactive_written = Arc::new(Mutex::new(Vec::new()));
    let mut interactive = interactive_stub(&interactive_root, InteractiveHarness::Codex);
    interactive.writer = Some(recording_writer(interactive_written.clone()));
    interactive_app.push_tab(MainTabKind::Interactive(Box::new(interactive)));

    interactive_app.handle_paste("first\nsecond").unwrap();

    assert_eq!(&*interactive_written.lock().unwrap(), b"first\nsecond");

    let (_process_temp, process_root) = temp_root();
    let mut process_app = test_app(process_root.clone());
    let process_written = Arc::new(Mutex::new(Vec::new()));
    let mut process = process_stub(&process_root, "shell");
    process.writer = Some(recording_writer(process_written.clone()));
    process_app.push_tab(MainTabKind::Process(Box::new(process)));
    process_app.focus_pane = FocusPane::Main;

    process_app.handle_paste("alpha\r\nbeta").unwrap();

    assert_eq!(&*process_written.lock().unwrap(), b"alpha\r\nbeta");
}

#[test]
fn running_opencode_interactive_main_focus_routes_bare_esc_to_pty() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let written = Arc::new(Mutex::new(Vec::new()));
    let mut tab = interactive_stub(&root, InteractiveHarness::OpenCode);
    tab.writer = Some(recording_writer(written.clone()));
    let tab_id = app.push_tab(MainTabKind::Interactive(Box::new(tab)));
    let tab_count = app.tabs.len();

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(&*written.lock().unwrap(), b"\x1b");
    assert!(app.command_palette.is_none());
    assert!(app.confirmation.is_none());
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert_eq!(app.tabs.len(), tab_count);
    assert_eq!(app.active_pane_tab_id(), Some(tab_id));
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Interactive(tab)) if tab.harness == InteractiveHarness::OpenCode
    ));
}

#[test]
fn running_interactive_focus_shortcuts_do_not_write_to_pty() {
    let (_temp, root) = temp_root();
    fs::write(root.join("a.txt"), "alpha").unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let written = Arc::new(Mutex::new(Vec::new()));
    let mut tab = interactive_stub(&root, InteractiveHarness::Codex);
    tab.writer = Some(recording_writer(written.clone()));
    app.push_tab(MainTabKind::Interactive(Box::new(tab)));

    app.handle_key(ctrl_key('i'), &app_tx, &log_tx).unwrap();
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert_eq!(app.composer.prompt, "");
    assert_eq!(&*written.lock().unwrap(), b"");

    app.handle_key(ctrl_key('e'), &app_tx, &log_tx).unwrap();
    assert_eq!(app.focus_pane, FocusPane::Side);
    assert_eq!(app.active_side_panel, SidePanel::Explorer);
    let selected = app.explorer.selected;
    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    if app.explorer.rows.len() > 1 {
        assert_ne!(app.explorer.selected, selected);
    }
    assert_eq!(&*written.lock().unwrap(), b"");

    app.handle_key(ctrl_key('g'), &app_tx, &log_tx).unwrap();
    assert_eq!(app.active_side_panel, SidePanel::Git);
    app.handle_key(
        KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.focus_pane, FocusPane::Main);
    app.handle_key(
        KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(&*written.lock().unwrap(), b"z");

    app.handle_key(ctrl_key('w'), &app_tx, &log_tx).unwrap();
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::KillInteractive { .. })
    ));
    assert_eq!(&*written.lock().unwrap(), b"z");
}

#[test]
fn running_interactive_ctrl_tab_switches_tabs_before_pty() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.open_core_tab(MainView::Settings);
    let written = Arc::new(Mutex::new(Vec::new()));
    let mut tab = interactive_stub(&root, InteractiveHarness::Codex);
    tab.writer = Some(recording_writer(written.clone()));
    app.push_tab(MainTabKind::Interactive(Box::new(tab)));

    app.handle_key(
        KeyEvent::new(KeyCode::BackTab, KeyModifiers::CONTROL),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Settings))
    ));
    assert_eq!(&*written.lock().unwrap(), b"");

    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::CONTROL),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(&*written.lock().unwrap(), b"z");
}

#[test]
fn running_interactive_tab_hides_composer_only_when_focused() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.open_core_tab(MainView::Settings);

    app.push_tab(MainTabKind::Interactive(Box::new(interactive_stub(
        &root,
        InteractiveHarness::Codex,
    ))));

    assert!(app.side_panel_visible);
    assert_eq!(app.focus_pane, FocusPane::Main);
    render_to_text(&mut app, 100, 20);
    assert!(app.layout.side_panel.is_some());
    assert!(app.layout.composer.is_none());

    app.switch_tab_previous();

    assert!(app.side_panel_visible);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Settings))
    ));
    render_to_text(&mut app, 100, 20);
    assert!(app.layout.side_panel.is_some());
    assert!(app.layout.composer.is_some());
}

#[test]
fn running_interactive_tab_keeps_hidden_side_panel_state_on_switch() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.open_core_tab(MainView::Settings);
    app.side_panel_visible = false;

    app.push_tab(MainTabKind::Interactive(Box::new(interactive_stub(
        &root,
        InteractiveHarness::Codex,
    ))));
    app.switch_tab_previous();

    assert!(!app.side_panel_visible);
    render_to_text(&mut app, 100, 20);
    assert!(app.layout.side_panel.is_none());
    assert!(app.layout.composer.is_some());
}

#[test]
fn running_interactive_tab_keeps_side_panel_on_process_exit() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let tab_id = app.push_tab(MainTabKind::Interactive(Box::new(interactive_stub(
        &root,
        InteractiveHarness::Codex,
    ))));

    app.handle_tui_message(TuiMessage::InteractiveExited { tab_id, result: Ok(PtyExit {
            code: 7,
            signal: None,
            success: false,
        }),
    });

    assert!(app.side_panel_visible);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Interactive(term))
            if matches!(&term.status, PtyStatus::Exited(exit) if exit.code == 7)
    ));
}

#[test]
fn running_interactive_tab_allows_side_panel_reveal_attempts() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let written = Arc::new(Mutex::new(Vec::new()));
    let mut tab = interactive_stub(&root, InteractiveHarness::Codex);
    tab.writer = Some(recording_writer(written.clone()));
    app.side_panel_visible = false;
    app.push_tab(MainTabKind::Interactive(Box::new(tab)));

    app.handle_key(ctrl_key('e'), &app_tx, &log_tx).unwrap();

    assert!(app.side_panel_visible);
    assert_eq!(app.active_side_panel, SidePanel::Explorer);
    assert_eq!(app.focus_pane, FocusPane::Side);
    assert_eq!(&*written.lock().unwrap(), b"");

    app.handle_key(ctrl_key('b'), &app_tx, &log_tx).unwrap();
    assert!(!app.side_panel_visible);
    render_to_text(&mut app, 100, 20);
    let explorer_hit = app
        .layout
        .activity_rail_hits
        .iter()
        .find(|hit| hit.item == ActivityRailItem::Explorer)
        .unwrap()
        .clone();
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        app.layout.activity_rail.unwrap().x,
        explorer_hit.y,
    ));

    assert!(app.side_panel_visible);
    assert_eq!(app.focus_pane, FocusPane::Side);
}

#[test]
fn side_panel_width_state_round_trips() {
    let (_temp, root) = temp_root();

    save_tui_state(
        &root,
        TuiState {
            side_panel_width: Some(41),
            ..TuiState::default()
        },
    )
    .unwrap();
    let app = test_app(root.clone());
    let (state, warning) = load_tui_state(&root);

    assert!(warning.is_none());
    assert_eq!(state.side_panel_width, Some(41));
    assert_eq!(app.side_panel_width, 41);
}

#[test]
fn old_tui_state_files_default_workspace_restore_fields() {
    let (_temp, root) = temp_root();
    fs::create_dir_all(forgra_root(&root)).unwrap();
    fs::write(
        tui_state_path(&root),
        serde_json::to_string_pretty(&json!({
            "side_panel_width": 44,
            "prompt_history": ["old"]
        }))
        .unwrap(),
    )
    .unwrap();

    let (state, warning) = load_tui_state(&root);
    let app = test_app(root);

    assert!(warning.is_none());
    assert_eq!(state.side_panel_width, Some(44));
    assert!(state.tabs.is_empty());
    assert!(state.pane_tree.is_none());
    assert_eq!(state.prompt_history, vec!["old"]);
    assert_eq!(state.charts, ChartsFilterState::default());
    assert_eq!(app.side_panel_width, 44);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));
}

#[test]
fn new_tui_workspace_state_round_trips() {
    let (_temp, root) = temp_root();
    let state = TuiState {
        side_panel_visible: Some(true),
        active_side_panel: Some("explorer".to_owned()),
        focus_pane: Some("main".to_owned()),
        active_pane_id: Some(7),
        active_tab_id: Some(42),
        next_tab_id: Some(43),
        next_pane_id: Some(8),
        explorer_expanded_paths: vec![".".to_owned(), "src".to_owned()],
        explorer_selected_path: Some("src/lib.rs".to_owned()),
        git_panel_focus: Some("status".to_owned()),
        tabs: vec![WorkspaceTabState {
            id: 42,
            kind: WorkspaceTabKindState::Core {
                view: "dashboard".to_owned(),
            },
        }],
        pane_tree: Some(WorkspacePaneNode::Leaf {
            id: 7,
            tab_ids: vec![42],
            active: 0,
            tab_scroll: 0,
        }),
        ..TuiState::default()
    };

    save_tui_state(&root, state.clone()).unwrap();
    let (loaded, warning) = load_tui_state(&root);

    assert!(warning.is_none());
    assert_eq!(loaded, state);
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

#[test]
fn workspace_restore_applies_side_explorer_git_and_focus_state() {
    let (_temp, root) = temp_root();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src").join("lib.rs"), "pub fn lib() {}\n").unwrap();
    save_tui_state(
        &root,
        TuiState {
            side_panel_visible: Some(false),
            side_panel_auto_hidden: Some(true),
            active_side_panel: Some("git".to_owned()),
            side_panel_width: Some(37),
            focus_pane: Some("side".to_owned()),
            explorer_expanded_paths: vec!["src".to_owned(), "..".to_owned()],
            explorer_selected_path: Some("src/lib.rs".to_owned()),
            git_panel_focus: Some("history".to_owned()),
            git_selected_line: Some(7),
            git_history_selected_line: Some(3),
            git_history_scroll: Some(2),
            git_history_expanded_commit: Some("abc123".to_owned()),
            git_history_height_percent: Some(66),
            ..TuiState::default()
        },
    )
    .unwrap();

    let app = test_app(root.clone());

    assert!(!app.side_panel_visible);
    assert!(app.side_panel_auto_hidden);
    assert_eq!(app.active_side_panel, SidePanel::Git);
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert_eq!(app.side_panel_width, 37);
    assert!(app.explorer.expanded.contains(&root.join("src")));
    assert!(!app.explorer.expanded.contains(&root.join("..")));
    assert_eq!(
        app.explorer.selected_row().map(|row| row.path.clone()),
        Some(root.join("src").join("lib.rs"))
    );
    assert_eq!(app.git_panel_focus, GitPanelFocus::History);
    assert_eq!(app.git_selected_line, 7);
    assert_eq!(app.git_history_selected_line, 3);
    assert_eq!(app.git_history_scroll, 2);
    assert_eq!(app.git_history_height_percent, 66);
}

#[test]
fn workspace_restore_accepts_backlog_side_panel() {
    let (_temp, root) = temp_root();
    save_tui_state(
        &root,
        TuiState {
            side_panel_visible: Some(true),
            active_side_panel: Some("backlog".to_owned()),
            focus_pane: Some("side".to_owned()),
            backlog_selected_line: Some(3),
            backlog_scroll: Some(2),
            ..TuiState::default()
        },
    )
    .unwrap();

    let app = test_app(root);

    assert!(app.side_panel_visible);
    assert_eq!(app.active_side_panel, SidePanel::Backlog);
    assert_eq!(app.focus_pane, FocusPane::Side);
    assert_eq!(app.backlog_selected_line, 3);
    assert_eq!(app.backlog_scroll, 2);
}

#[test]
fn workspace_restore_keeps_existing_backlog_detail_and_skips_missing_item() {
    let (_temp, root) = temp_root();
    let item = add_backlog_item(
        &root,
        "Persisted backlog detail".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    let missing = uuid::Uuid::new_v4();
    save_tui_state(
        &root,
        TuiState {
            focus_pane: Some("main".to_owned()),
            active_pane_id: Some(4),
            active_tab_id: Some(12),
            tabs: vec![
                WorkspaceTabState {
                    id: 12,
                    kind: WorkspaceTabKindState::BacklogDetail {
                        item_id: item.id,
                        scroll: 7,
                    },
                },
                WorkspaceTabState {
                    id: 13,
                    kind: WorkspaceTabKindState::BacklogDetail {
                        item_id: missing,
                        scroll: 3,
                    },
                },
            ],
            pane_tree: Some(WorkspacePaneNode::Leaf {
                id: 4,
                tab_ids: vec![12, 13],
                active: 0,
                tab_scroll: 0,
            }),
            ..TuiState::default()
        },
    )
    .unwrap();

    let app = test_app(root);

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::BacklogDetail(tab))
            if tab.item_id == item.id
                && tab.title == "Persisted backlog detail"
                && tab.scroll == 7
    ));
    assert!(!app.tabs.iter().any(
        |tab| matches!(&tab.kind, MainTabKind::BacklogDetail(detail) if detail.item_id == missing)
    ));
    let state = capture_tui_state(&app);
    assert!(state.tabs.iter().any(|tab| matches!(
        &tab.kind,
        WorkspaceTabKindState::BacklogDetail { item_id, scroll }
            if *item_id == item.id && *scroll == 7
    )));
    assert!(!state.tabs.iter().any(|tab| matches!(
        &tab.kind,
        WorkspaceTabKindState::BacklogDetail { item_id, .. } if *item_id == missing
    )));
}

#[test]
fn workspace_restore_keeps_only_contained_existing_file_tabs() {
    let (_temp, root) = temp_root();
    fs::create_dir_all(root.join("src")).unwrap();
    let good = root.join("src").join("good.md");
    fs::write(&good, "# Good\n").unwrap();

    let (_outside_temp, outside) = temp_root();
    let outside_file = outside.join("secret.md");
    fs::write(&outside_file, "# Secret\n").unwrap();
    let symlink_escape_active = create_dir_symlink_if_supported(&outside, &root.join("linked"));

    let mut tabs = vec![
        WorkspaceTabState {
            id: 1,
            kind: WorkspaceTabKindState::Core {
                view: "dashboard".to_owned(),
            },
        },
        WorkspaceTabState {
            id: 2,
            kind: WorkspaceTabKindState::File {
                path: "src/good.md".to_owned(),
                view_mode: None,
                scroll: 0,
                horizontal_scroll: 0,
            },
        },
        WorkspaceTabState {
            id: 3,
            kind: WorkspaceTabKindState::File {
                path: "src/missing.md".to_owned(),
                view_mode: None,
                scroll: 0,
                horizontal_scroll: 0,
            },
        },
        WorkspaceTabState {
            id: 4,
            kind: WorkspaceTabKindState::File {
                path: "../outside/secret.md".to_owned(),
                view_mode: None,
                scroll: 0,
                horizontal_scroll: 0,
            },
        },
        WorkspaceTabState {
            id: 5,
            kind: WorkspaceTabKindState::File {
                path: outside_file.to_string(),
                view_mode: None,
                scroll: 0,
                horizontal_scroll: 0,
            },
        },
    ];
    if symlink_escape_active {
        tabs.push(WorkspaceTabState {
            id: 6,
            kind: WorkspaceTabKindState::File {
                path: "linked/secret.md".to_owned(),
                view_mode: None,
                scroll: 0,
                horizontal_scroll: 0,
            },
        });
    }
    let tab_ids = tabs.iter().map(|tab| tab.id).collect::<Vec<_>>();
    save_tui_state(
        &root,
        TuiState {
            focus_pane: Some("main".to_owned()),
            active_pane_id: Some(7),
            active_tab_id: Some(2),
            tabs,
            pane_tree: Some(WorkspacePaneNode::Leaf {
                id: 7,
                tab_ids,
                active: 1,
                tab_scroll: 0,
            }),
            ..TuiState::default()
        },
    )
    .unwrap();

    let app = test_app(root);
    let file_paths = app
        .tabs
        .iter()
        .filter_map(|tab| match &tab.kind {
            MainTabKind::File(file) => Some(file.path.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(file_paths.len(), 1);
    assert_same_path(&file_paths[0], &good);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::File(file)) if file.title == "src/good.md"
    ));
}

#[test]
fn workspace_restore_preserves_split_focus_and_injects_dashboard_passively() {
    let (_temp, root) = temp_root();
    let file_path = root.join("notes.md");
    fs::write(&file_path, "# Notes\n").unwrap();
    save_tui_state(
        &root,
        TuiState {
            focus_pane: Some("main".to_owned()),
            active_pane_id: Some(2),
            active_tab_id: Some(11),
            next_tab_id: Some(20),
            next_pane_id: Some(5),
            tabs: vec![
                WorkspaceTabState {
                    id: 10,
                    kind: WorkspaceTabKindState::Core {
                        view: "workflows".to_owned(),
                    },
                },
                WorkspaceTabState {
                    id: 11,
                    kind: WorkspaceTabKindState::File {
                        path: "notes.md".to_owned(),
                        view_mode: Some("preview".to_owned()),
                        scroll: 4,
                        horizontal_scroll: 2,
                    },
                },
            ],
            pane_tree: Some(WorkspacePaneNode::Split {
                axis: "horizontal".to_owned(),
                first: Box::new(WorkspacePaneNode::Leaf {
                    id: 1,
                    tab_ids: vec![10],
                    active: 0,
                    tab_scroll: 0,
                }),
                second: Box::new(WorkspacePaneNode::Leaf {
                    id: 2,
                    tab_ids: vec![11],
                    active: 0,
                    tab_scroll: 0,
                }),
            }),
            ..TuiState::default()
        },
    )
    .unwrap();

    let app = test_app(root);
    let dashboard_tabs = app
        .tabs
        .iter()
        .filter(|tab| matches!(tab.kind, MainTabKind::Core(MainView::Dashboard)))
        .count();
    let dashboard_tab_id = app
        .tabs
        .iter()
        .find(|tab| matches!(tab.kind, MainTabKind::Core(MainView::Dashboard)))
        .map(|tab| tab.id)
        .unwrap();

    assert_eq!(dashboard_tabs, 1);
    assert!(app.pane_tree.pane_for_tab(dashboard_tab_id).is_some());
    assert_eq!(app.active_pane_id, 2);
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::File(file))
            if file.path.ends_with("notes.md")
                && file.view_mode == FileViewMode::Preview
                && file.scroll == 4
                && file.horizontal_scroll == 2
    ));
    assert_eq!(app.next_tab_id, 21);
    assert_eq!(app.next_pane_id, 5);
}

#[test]
fn workspace_restore_prunes_legacy_runs_core_tabs_and_keeps_stale_task_tabs_visible() {
    let (_temp, root) = temp_root();
    let stale_task_id = uuid::Uuid::new_v4();
    save_tui_state(
        &root,
        TuiState {
            active_tab_id: Some(30),
            tabs: vec![
                WorkspaceTabState {
                    id: 28,
                    kind: WorkspaceTabKindState::Core {
                        view: "runs".to_owned(),
                    },
                },
                WorkspaceTabState {
                    id: 29,
                    kind: WorkspaceTabKindState::Core {
                        view: "recent_tasks".to_owned(),
                    },
                },
                WorkspaceTabState {
                    id: 30,
                    kind: WorkspaceTabKindState::Task {
                        task_id: stale_task_id,
                        scroll: 5,
                        output_scroll: 6,
                        output_focus: Some("list".to_owned()),
                        selected_output: 3,
                        selected_output_key: Some(WorkspaceTaskOutputSelectionKey::File {
                            path: "missing.json".to_owned(),
                        }),
                        expanded_output_steps: BTreeSet::from(["plan".to_owned()]),
                    },
                },
            ],
            pane_tree: Some(WorkspacePaneNode::Leaf {
                id: 9,
                tab_ids: vec![28, 29, 30, 999],
                active: 2,
                tab_scroll: 3,
            }),
            ..TuiState::default()
        },
    )
    .unwrap();

    let app = test_app(root);

    assert_eq!(app.active_pane_id, 9);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab))
            if tab.task_id == stale_task_id
                && tab.scroll == 5
                && tab.output_scroll == 6
                && tab.output_focus == TaskOutputFocus::List
                && tab.expanded_output_steps.contains("plan")
    ));
    assert!(
        app.tabs
            .iter()
            .any(|tab| matches!(tab.kind, MainTabKind::Core(MainView::Dashboard)))
    );
    assert!(!app.tabs.iter().any(|tab| tab.id == 28 || tab.id == 29));
}

#[test]
fn workspace_restore_expanded_task_tab_with_large_transcript_keeps_input_responsive() {
    let (_temp, root) = temp_root();
    let step_ids = ["plan", "implement", "checks", "review", "git"];
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    mark_legacy_task_metadata(&mut metadata);
    metadata.status = TaskStatus::Completed;
    metadata.steps = step_ids
        .iter()
        .map(|step_id| StepTaskMetadata {
            id: (*step_id).to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::ReadOnly,
            status: StepStatus::Completed,
            pending_question: None,
            attempts: 1,
            worktree: None,
            artifact: None,
            patch: None,
            auxiliary_artifacts: Vec::new(),
            warnings: Vec::new(),
            latest_harness_invocation: None,
            usage: crate::artifacts::StepUsageMetrics::default(),
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        })
        .collect();
    let task_id = metadata.id;
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    fs::write(
        store.transcript_path(),
        "restored transcript line\n".repeat(250_000),
    )
    .unwrap();
    let expanded_output_steps = step_ids
        .iter()
        .map(|step_id| (*step_id).to_owned())
        .collect::<BTreeSet<_>>();
    save_tui_state(
        &root,
        TuiState {
            active_tab_id: Some(40),
            tabs: vec![WorkspaceTabState {
                id: 40,
                kind: WorkspaceTabKindState::Task {
                    task_id,
                    scroll: 0,
                    output_scroll: 0,
                    output_focus: Some("content".to_owned()),
                    selected_output: 0,
                    selected_output_key: Some(WorkspaceTaskOutputSelectionKey::LiveTranscript {
                        step_id: "git".to_owned(),
                    }),
                    expanded_output_steps,
                },
            }],
            pane_tree: Some(WorkspacePaneNode::Leaf {
                id: 1,
                tab_ids: vec![40],
                active: 0,
                tab_scroll: 0,
            }),
            ..TuiState::default()
        },
    )
    .unwrap();
    let (app_tx, log_tx) = test_channels();

    let startup = Instant::now();
    let mut app = test_app(root);
    let startup_elapsed = startup.elapsed();

    assert!(
        startup_elapsed < Duration::from_secs(2),
        "restored expanded task tab startup took {startup_elapsed:?}"
    );
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab))
            if tab.task_id == task_id
                && tab.expanded_output_steps.len() == step_ids.len()
                && tab.selected_output == 9
    ));
    assert_eq!(app.focus_pane, FocusPane::Composer);

    let typing_events = "responsive"
        .chars()
        .map(|ch| Event::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)))
        .collect::<Vec<_>>();
    handle_terminal_event_batch_direct(&mut app, &app_tx, &log_tx, typing_events, Instant::now())
        .unwrap();

    assert_eq!(app.composer.prompt, "responsive");
}

#[test]
fn transient_composer_prompt_batches_skip_workspace_state_persist() {
    let cases: Vec<(&str, Vec<Event>, Option<&str>)> = vec![
        (
            "character",
            vec![Event::Key(KeyEvent::new(
                KeyCode::Char('x'),
                KeyModifiers::NONE,
            ))],
            None,
        ),
        ("paste", vec![Event::Paste("pasted text".to_owned())], None),
        (
            "newline shortcut",
            vec![Event::Key(KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::SHIFT,
            ))],
            None,
        ),
        (
            "backspace",
            vec![Event::Key(KeyEvent::new(
                KeyCode::Backspace,
                KeyModifiers::NONE,
            ))],
            Some("draft"),
        ),
        (
            "cursor movement",
            vec![
                Event::Key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE)),
                Event::Key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE)),
                Event::Key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE)),
                Event::Key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE)),
            ],
            Some("draft"),
        ),
        (
            "history recall",
            vec![Event::Key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE))],
            None,
        ),
    ];

    for (label, events, prompt) in cases {
        let ChannelAppFixture {
            workspace,
            mut app,
            app_tx,
            log_tx,
        } = ChannelAppFixture::new();
        let root = workspace.root.clone();
        if let Some(prompt) = prompt {
            app.composer.set_prompt(prompt.to_owned());
        }
        app.composer.prompt_history = vec!["previous prompt".to_owned()];
        app.last_tui_state_snapshot = None;

        handle_terminal_event_batch_direct(&mut app, &app_tx, &log_tx, events, Instant::now())
            .unwrap();

        assert!(
            app.last_tui_state_snapshot.is_none(),
            "{label} should not capture workspace state"
        );
        assert!(
            !tui_state_path(&root).exists(),
            "{label} should not write workspace state"
        );
    }
}

#[test]
fn completion_prompt_typing_batches_skip_workspace_state_persist() {
    for completion_kind in ["slash", "file"] {
        let ChannelAppFixture {
            workspace,
            mut app,
            app_tx,
            log_tx,
        } = ChannelAppFixture::new();
        let root = workspace.root.clone();
        match completion_kind {
            "slash" => {
                app.composer.set_prompt("/g".to_owned());
                app.composer.slash_completion = Some(SlashCommandCompletion { selected: 0 });
            }
            "file" => {
                app.composer.set_prompt("@sr".to_owned());
                app.composer.file_completion = Some(FileMentionCompletion {
                    selected: 0,
                    token_start: 0,
                    token_end: app.composer.prompt.len(),
                    matches: Vec::new(),
                });
            }
            _ => unreachable!(),
        }
        app.last_tui_state_snapshot = None;

        handle_terminal_event_batch_direct(
            &mut app,
            &app_tx,
            &log_tx,
            vec![Event::Key(KeyEvent::new(
                KeyCode::Char('c'),
                KeyModifiers::NONE,
            ))],
            Instant::now(),
        )
        .unwrap();

        assert!(
            app.last_tui_state_snapshot.is_none(),
            "{completion_kind} completion typing should not capture workspace state"
        );
        assert!(
            !tui_state_path(&root).exists(),
            "{completion_kind} completion typing should not write workspace state"
        );
    }
}

#[test]
fn non_transient_composer_tab_batch_persists_workspace_state() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.last_tui_state_snapshot = None;

    handle_terminal_event_batch_direct(
        &mut app,
        &app_tx,
        &log_tx,
        vec![Event::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE))],
        Instant::now(),
    )
    .unwrap();

    assert!(app.last_tui_state_snapshot.is_some());
    assert!(tui_state_path(&root).exists());
}

#[test]
fn workspace_state_persists_only_durable_tabs_and_pruned_panes() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let durable_path = root.join("README.md");
    fs::write(&durable_path, "# Readme\n").unwrap();
    app.open_file_tab(durable_path.clone());
    let durable_id = app.active_tab_id().unwrap();
    app.push_tab(MainTabKind::ActiveTask(active_task_tab(
        Some(1),
        "plan_implement_review".to_owned(),
        None,
    )));
    app.push_tab(MainTabKind::Process(Box::new(process_stub(
        &root, "terminal",
    ))));
    app.push_tab(MainTabKind::Interactive(Box::new(interactive_stub(
        &root,
        InteractiveHarness::Claude,
    ))));
    app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));

    let state = capture_tui_state(&app);
    let persisted_tab_ids = state.tabs.iter().map(|tab| tab.id).collect::<BTreeSet<_>>();

    assert_eq!(state.tabs.len(), 2);
    assert!(state.tabs.iter().any(
        |tab| matches!(tab.kind, WorkspaceTabKindState::Core { ref view } if view == "dashboard")
    ));
    assert!(state
        .tabs
        .iter()
        .any(|tab| matches!(tab.kind, WorkspaceTabKindState::File { ref path, .. } if path == "README.md")));
    assert!(persisted_tab_ids.contains(&durable_id));
    assert_workspace_panes_reference_only(&state.pane_tree, &persisted_tab_ids);
}

#[test]
fn mouse_click_on_tab_close_button_closes_tab() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Queue);
    render_to_text(&mut app, 100, 20);
    let first_hit = app.layout.tab_hits[0].clone();

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        first_hit.close_x,
        pane_tab_strip(&app, first_hit.pane_id).y,
    ));

    assert_eq!(app.tabs.len(), 2);
    assert!(!app.tabs.iter().any(|tab| tab.id == first_hit.id));
}

#[test]
fn mouse_click_on_inactive_file_tab_updates_pane_selection() {
    let (_temp, root) = temp_root();
    let first = root.join("first.txt");
    let second = root.join("second.txt");
    fs::write(&first, "first\n").unwrap();
    fs::write(&second, "second\n").unwrap();
    let mut app = test_app(root);
    app.open_file_tab(first.clone());
    let first_id = app.active_tab_id().unwrap();
    app.open_file_tab(second);
    render_to_text(&mut app, 120, 24);
    let first_hit = app
        .layout
        .tab_hits
        .iter()
        .find(|hit| hit.id == first_id)
        .cloned()
        .unwrap();

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        first_hit.x_start,
        pane_tab_strip(&app, first_hit.pane_id).y,
    ));

    assert_eq!(app.active_pane_tab_id(), Some(first_id));
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::File(tab)) if tab.path == first
    ));
}

#[test]
fn mouse_drag_resizes_side_panel_and_persists_state() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    render_to_text(&mut app, 120, 24);
    let splitter_x = app.layout.side_splitter_x.unwrap();

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        splitter_x,
        1,
    ));
    app.handle_mouse_event(mouse(MouseEventKind::Drag(MouseButton::Left), 45, 1));
    app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), 45, 1));
    let (state, warning) = load_tui_state(&root);

    assert!(warning.is_none());
    assert_eq!(app.side_panel_width, 42);
    assert_eq!(state.side_panel_width, Some(42));
}

#[test]
fn mouse_drag_reorders_tabs() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.close_active_tab();
    app.open_core_tab(MainView::Settings);
    app.open_core_tab(MainView::Queue);
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 120, 24);
    let first = app.layout.tab_hits[0].clone();
    let third = app.layout.tab_hits[2].clone();
    let y = pane_tab_strip(&app, first.pane_id).y;

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        first.x_start,
        y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Drag(MouseButton::Left),
        third.x_start,
        y,
    ));

    let tab_ids = app
        .pane_tree
        .tab_ids_for_pane(first.pane_id)
        .unwrap()
        .to_vec();
    assert!(matches!(
        app.tabs
            .iter()
            .find(|tab| tab.id == tab_ids[0])
            .map(|tab| &tab.kind),
        Some(MainTabKind::Core(MainView::Queue))
    ));
    assert!(matches!(
        app.tabs
            .iter()
            .find(|tab| tab.id == tab_ids[1])
            .map(|tab| &tab.kind),
        Some(MainTabKind::Core(MainView::Settings))
    ));
}

#[test]
fn mouse_drag_moves_tab_to_other_pane_and_collapses_empty_source() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    clear_startup_tab(&mut app);
    app.open_core_tab(MainView::Settings);
    let workflows_id = app.active_tab_id().unwrap();
    app.open_core_tab(MainView::Doctor);
    let doctor_id = app.active_tab_id().unwrap();
    render_to_text(&mut app, 140, 30);
    app.split_active_pane_right();
    render_to_text(&mut app, 140, 30);
    let workflows_hit = app
        .layout
        .tab_hits
        .iter()
        .find(|hit| hit.id == workflows_id)
        .cloned()
        .unwrap();
    let doctor_hit = app
        .layout
        .tab_hits
        .iter()
        .find(|hit| hit.id == doctor_id)
        .cloned()
        .unwrap();

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        workflows_hit.x_start,
        pane_tab_strip(&app, workflows_hit.pane_id).y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Drag(MouseButton::Left),
        doctor_hit.x_start,
        pane_tab_strip(&app, doctor_hit.pane_id).y,
    ));

    assert_eq!(app.pane_tree.leaf_count(), 1);
    let remaining = app.pane_tree.first_leaf_id();
    assert_eq!(
        app.pane_tree.tab_ids_for_pane(remaining).unwrap(),
        &[workflows_id, doctor_id]
    );
}

#[test]
fn draw_tui_frame_hides_cursor_before_backend_draw_and_restores_composer_cursor() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.terminal_focused = true;
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    app.composer.caret_epoch = Instant::now() + Duration::from_secs(60);

    let backend = RecordingBackend::new(100, 20);
    let mut terminal = Terminal::new(backend).unwrap();
    draw_tui_frame(&mut terminal, &mut app).unwrap();

    let calls = terminal.backend().calls();
    let hide_index = calls
        .iter()
        .position(|call| *call == RecordingBackendCall::HideCursor)
        .expect("hide cursor call");
    let draw_index = calls
        .iter()
        .position(|call| *call == RecordingBackendCall::Draw)
        .expect("backend draw call");
    let show_index = calls
        .iter()
        .position(|call| *call == RecordingBackendCall::ShowCursor)
        .expect("show cursor call");
    let set_cursor_index = calls
        .iter()
        .position(|call| matches!(call, RecordingBackendCall::SetCursorPosition(_, _)))
        .expect("set cursor position call");
    let flush_index = calls
        .iter()
        .position(|call| *call == RecordingBackendCall::Flush)
        .expect("backend flush call");

    assert!(hide_index < draw_index);
    assert!(draw_index < show_index);
    assert!(show_index < set_cursor_index);
    assert!(set_cursor_index < flush_index);
}
