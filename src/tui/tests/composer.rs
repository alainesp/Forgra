use super::*;

#[test]
fn composer_delete_forward_deletes_and_removes_adjacent_collapsed_paste() {
    let mut composer = ComposerState::from_config_with_history(ComposerConfig::default(), vec![]);
    composer.prompt = "aébc".to_owned();
    composer.cursor = 1;
    assert!(composer.delete_at_cursor());
    assert_eq!(composer.prompt, "abc");
    assert_eq!(composer.cursor, 1);

    // Deleting the LAST ASCII character and the LAST multi-byte UTF-8 character.
    composer.cursor = 2;
    assert!(composer.delete_at_cursor());
    assert_eq!(composer.prompt, "ab");
    assert_eq!(composer.cursor, 2);
    composer.prompt = "aé".to_owned();
    composer.cursor = 1;
    assert!(composer.delete_at_cursor());
    assert_eq!(composer.prompt, "a");
    assert_eq!(composer.cursor, 1);
    assert!(!composer.delete_at_cursor());
    assert_eq!(composer.prompt, "a");

    // Deleting an active selection.
    composer.prompt = "hello world".to_owned();
    composer.cursor = 5;
    composer.selection = Some(ComposerTextSelection {
        anchor: 0,
        focus: 5,
        dragging: false,
    });
    assert!(composer.delete_at_cursor());
    assert_eq!(composer.prompt, " world");
    assert_eq!(composer.cursor, 0);

    // Atomically deleting an adjacent collapsed paste block when cursor is immediately before it.
    composer.prompt = "xyPASTEz".to_owned();
    composer.collapsed_pastes = vec![CollapsedPasteBlock {
        start: 2,
        end: 7,
        line_count: 3,
    }];
    composer.cursor = 2;
    assert!(composer.delete_at_cursor());
    assert_eq!(composer.prompt, "xyz");
    assert!(composer.collapsed_pastes.is_empty());

    // Live workflow steering editor `KeyCode::Delete` forward-deletes including last char.
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    app.composer.set_prompt("ab".to_owned());
    app.composer.cursor = 1;
    app.handle_key(
        KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "a");
}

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
        ComposerFocus::Model
    );
    assert_eq!(
        previous_composer_focus_for_mode(ComposerFocus::Prompt, ComposerMode::Interactive),
        ComposerFocus::Speed
    );
    let order = [
        ComposerFocus::Prompt,
        ComposerFocus::Mode,
        ComposerFocus::Target,
        ComposerFocus::Plan,
        ComposerFocus::ReplanDifficulty,
        ComposerFocus::Implement,
        ComposerFocus::RefactorDifficulty,
        ComposerFocus::Review,
        ComposerFocus::Prompt,
    ];
    for pair in order.windows(2) {
        assert_eq!(
            next_composer_focus_for_mode(pair[0], ComposerMode::Workflow),
            pair[1]
        );
        assert_eq!(
            previous_composer_focus_for_mode(pair[1], ComposerMode::Workflow),
            pair[0]
        );
    }
    assert_eq!(
        next_composer_focus_for_mode(ComposerFocus::Model, ComposerMode::Workflow),
        ComposerFocus::Prompt
    );
    assert_eq!(
        previous_composer_focus_for_mode(ComposerFocus::Effort, ComposerMode::Workflow),
        ComposerFocus::Review
    );
}

#[test]
fn stale_composer_aliases_are_rejected() {
    assert!(
        parse_tui_config(
            r#"{
            "composer": {
                "selected_workflow": "ask",
                "selected_interactive_harness": "antigravity"
            }
        }"#,
        )
        .is_err()
    );

    assert!(
        parse_tui_config(
            r#"{
            "composer": {
                "workflow": "ask",
                "selected_workflow": "plan_implement_review",
                "interactive_harness": "antigravity",
                "selected_interactive_harness": "antigravity"
            }
        }"#,
        )
        .is_err()
    );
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
fn interactive_composer_plan_and_review_presets_use_read_only_intent() {
    let (_temp, root) = temp_root();
    let (plan, _) = catalog_interactive_launch_options(
        &root,
        InteractiveLaunchOptions {
            question_auto_answer: crate::harness_config::ModelQuestionMode::WaitForUser,
            skill_source: None,
            permissions: None,
            agent_selection: None,
            provider_command: false,
            text_files: vec![],
            review: None,
            compact: false,
            selections: None,
            native_thread: None,
            display_prompt: None,
            submitted: None,
            prompt: "inspect changes".to_owned(),
            skill: None,
            preset: InteractivePreset::Plan,
            harness_options: HarnessOptions {
                opencode_agent: None,
                model: Some("model-a".to_owned()),
                effort: Some("high".to_owned()),
                codex_service_tier: None,
                codex_sandbox: None,
                approval_policy: None,
            },
            image_attachments: Vec::new(),
        },
    )
    .unwrap();
    let (review, _) = catalog_interactive_launch_options(
        &root,
        InteractiveLaunchOptions {
            question_auto_answer: crate::harness_config::ModelQuestionMode::WaitForUser,
            skill_source: None,
            permissions: None,
            agent_selection: None,
            provider_command: false,
            text_files: vec![],
            review: None,
            compact: false,
            selections: None,
            native_thread: None,
            display_prompt: None,
            submitted: None,
            prompt: String::new(),
            skill: None,
            preset: InteractivePreset::Review,
            harness_options: HarnessOptions::default(),
            image_attachments: Vec::new(),
        },
    )
    .unwrap();

    assert!(plan.preset.read_only_intent());
    assert!(review.preset.read_only_intent());
    assert!(
        review
            .prompt
            .starts_with("## Objective\nReview the requested repository surface")
    );
    assert_eq!(
        crate::acp::command_args(plan.preset.read_only_intent(), &plan.harness_options),
        ["acp", "--sandbox"]
    );
    assert_eq!(
        crate::acp::command_args(review.preset.read_only_intent(), &review.harness_options),
        ["acp", "--sandbox"]
    );

    let mut full = review;
    full.harness_options.approval_policy = Some(ApprovalPolicy::FullAccess);
    let (prepared, _) = catalog_interactive_launch_options(&root, full).unwrap();
    assert_eq!(
        crate::acp::command_args(false, &prepared.harness_options),
        ["acp", "--dangerously-skip-permissions"]
    );
    assert_eq!(
        codex_session_thread_start_params(&root, &prepared, &prepared.turn_approval().0)["sandbox"],
        "danger-full-access"
    );
    let turn = codex_session_turn_start_params(
        &root,
        &prepared,
        "thread_fake",
        &prepared.turn_approval().0,
    )
    .unwrap();
    assert_eq!(turn["sandboxPolicy"]["type"], "dangerFullAccess");
}

#[test]
fn scrolled_list_popovers_register_offset_adjusted_hitboxes() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root.clone());

    // 1. Command Palette scrolled past first page.
    let total_palette = app.palette_entries("").len();
    assert!(
        total_palette > 8,
        "expected >8 palette entries, got {total_palette}"
    );
    app.command_palette = Some(CommandPalette {
        query: String::new(),
        selected: total_palette - 1,
    });
    render_to_text(&mut app, 100, 14);
    let palette_hits: Vec<usize> = app
        .layout
        .popover_hits
        .iter()
        .filter_map(|hit| match hit.kind {
            PopoverHitKind::CommandPaletteEntry(index) => Some(index),
            _ => None,
        })
        .collect();
    assert!(
        palette_hits.first().is_some_and(|&first| first > 0),
        "scrolled command palette hitboxes must start at state.offset() > 0: {palette_hits:?}"
    );
    assert!(
        palette_hits.contains(&(total_palette - 1)),
        "{palette_hits:?}"
    );
    app.command_palette = None;

    // 2. `@` File Mentions scrolled past first page.
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    app.set_shared_composer_expanded(true);
    let matches: Vec<FileMentionCandidate> = (0..18)
        .map(|i| FileMentionCandidate {
            path: format!("src/file_{i:02}.rs"),
            changed: false,
        })
        .collect();
    app.composer.set_prompt("@src".to_owned());
    app.composer.cursor = 4;
    app.composer.file_completion = Some(FileMentionCompletion {
        token_start: 0,
        token_end: 4,
        matches,
        selected: 17,
    });
    render_to_text(&mut app, 100, 16);
    let mention_hits: Vec<usize> = app
        .layout
        .popover_hits
        .iter()
        .filter_map(|hit| match hit.kind {
            PopoverHitKind::ComposerFileMention(index) => Some(index),
            _ => None,
        })
        .collect();
    assert!(
        mention_hits.first().is_some_and(|&first| first > 0),
        "scrolled file mentions hitboxes must start at state.offset() > 0: {mention_hits:?}"
    );
    assert!(mention_hits.contains(&17), "{mention_hits:?}");
    app.composer.file_completion = None;

    // 3. Composer list popover (`Target` in a short viewport).
    app.composer.mode = ComposerMode::Interactive;
    let target_count = InteractiveHarness::all().count();
    assert!(
        target_count > 4,
        "expected >4 target entries, got {target_count}"
    );
    app.composer.popover = Some(ComposerPopover::Target {
        selected: target_count - 1,
    });
    render_to_text(&mut app, 100, 6);
    let target_hits: Vec<usize> = app
        .layout
        .popover_hits
        .iter()
        .filter_map(|hit| match hit.kind {
            PopoverHitKind::ComposerTargetEntry(index) => Some(index),
            _ => None,
        })
        .collect();
    assert!(
        target_hits.first().is_some_and(|&first| first > 0),
        "scrolled composer list popover hitboxes must start at state.offset() > 0: {target_hits:?}"
    );
    assert!(target_hits.contains(&(target_count - 1)), "{target_hits:?}");

    // 4. Workflow step list popover (`WorkflowHarness` in a short viewport).
    app.composer.mode = ComposerMode::Workflow;
    app.composer.workflow_id = "plan_implement_review".to_owned();
    let harness_count = settings_harness_entries().len();
    assert!(harness_count > 4);
    app.composer.popover = Some(ComposerPopover::WorkflowHarness {
        step_id: "plan".to_owned(),
        selected: harness_count - 1,
    });
    render_to_text(&mut app, 120, 6);
    let workflow_harness_hits: Vec<usize> = app
        .layout
        .popover_hits
        .iter()
        .filter_map(|hit| match hit.kind {
            PopoverHitKind::ComposerWorkflowHarnessEntry(index) => Some(index),
            _ => None,
        })
        .collect();
    assert!(
        workflow_harness_hits
            .first()
            .is_some_and(|&first| first > 0),
        "scrolled workflow harness popover must start at state.offset() > 0: {workflow_harness_hits:?}"
    );
    assert!(
        workflow_harness_hits.contains(&(harness_count - 1)),
        "{workflow_harness_hits:?}"
    );

    // 5. Workflow title list popover (`WorkflowSkill` with >12 skills).
    app.cached_skill_names = (0..16).map(|i| format!("skill-{i:02}")).collect();
    let skill_count = app.workflow_skill_entries("plan").len();
    assert!(skill_count > 12);
    app.composer.popover = Some(ComposerPopover::WorkflowSkill {
        step_id: "plan".to_owned(),
        selected: skill_count - 1,
    });
    render_to_text(&mut app, 120, 14);
    let skill_hits: Vec<usize> = app
        .layout
        .popover_hits
        .iter()
        .filter_map(|hit| match hit.kind {
            PopoverHitKind::ComposerWorkflowSkillEntry(index) => Some(index),
            _ => None,
        })
        .collect();
    assert!(
        skill_hits.first().is_some_and(|&first| first > 0),
        "scrolled workflow skill popover must start at state.offset() > 0: {skill_hits:?}"
    );
    assert!(skill_hits.contains(&(skill_count - 1)), "{skill_hits:?}");
}
