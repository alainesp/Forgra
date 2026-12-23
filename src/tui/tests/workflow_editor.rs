use super::*;

#[test]
fn passive_composer_selection_and_workflow_overrides_are_blocked() {
    let (_temp, root) = temp_root();
    let owner = test_app(root.clone());
    assert!(owner.owns_workspace());
    let (app_tx, log_tx) = test_channels();
    let mut passive = test_app(root.clone());
    assert!(!passive.owns_workspace());

    let mode_before = passive.composer.mode;
    passive.composer.popover = Some(ComposerPopover::Mode { selected: 1 });
    passive.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(passive.composer.mode, mode_before);
    assert!(matches!(
        passive.composer.popover,
        Some(ComposerPopover::Mode { selected: 1 })
    ));
    assert_passive_error(&passive);

    passive.error_message = None;
    passive.composer.prompt = "/ask keep this prompt".to_owned();
    passive
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    assert_eq!(passive.composer.prompt, "/ask keep this prompt");
    assert_eq!(passive.composer.mode, mode_before);
    assert_passive_error(&passive);

    passive.error_message = None;
    let model_before = passive.composer.active_target_config().model.clone();
    passive.composer.popover = Some(ComposerPopover::Model {
        value: "passive-model".to_owned(),
        open_effort_after_selection: false,
        selected_preset: None,
    });
    passive.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(passive.composer.active_target_config().model, model_before);
    assert!(matches!(
        &passive.composer.popover,
        Some(ComposerPopover::Model { value, selected_preset: None, .. })
            if value == "passive-model"
    ));
    assert_passive_error(&passive);

    passive.error_message = None;
    passive.composer.mode = ComposerMode::Workflow;
    passive.composer.workflow_id = "plan_implement_review".to_owned();
    passive.composer.popover = Some(ComposerPopover::WorkflowModel {
        step_id: "plan".to_owned(),
        value: "workflow-passive-model".to_owned(),
        selected_entry: None,
    });
    passive.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(passive.workflow_overrides.is_empty());
    assert!(matches!(
        &passive.composer.popover,
        Some(ComposerPopover::WorkflowModel { step_id, value, selected_entry: None })
            if step_id == "plan" && value == "workflow-passive-model"
    ));
    assert_passive_error(&passive);

    passive.error_message = None;
    passive.composer.popover = Some(ComposerPopover::WorkflowApproval {
        step_id: "plan".to_owned(),
        selected: 2,
    });
    passive.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(passive.workflow_overrides.is_empty());
    assert!(matches!(
        passive.composer.popover,
        Some(ComposerPopover::WorkflowApproval {
            ref step_id,
            selected: 2,
        }) if step_id == "plan"
    ));
    assert_passive_error(&passive);

    passive.error_message = None;
    passive.composer.popover = Some(ComposerPopover::WorkflowTitleMenu {
        step_id: "git".to_owned(),
        selected: 5,
    });
    passive.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(passive.workflow_git_delivery.is_empty());
    assert!(matches!(
        passive.composer.popover,
        Some(ComposerPopover::WorkflowTitleMenu { ref step_id, selected: 5 }) if step_id == "git"
    ));
    assert_passive_error(&passive);

    passive.error_message = None;
    passive.composer.popover = Some(ComposerPopover::WorkflowAddCommand {
        step_id: "tests".to_owned(),
        value: String::new(),
    });
    passive.handle_paste("cargo test").unwrap();
    passive.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(passive.workflow_overrides.is_empty());
    assert!(matches!(
        &passive.composer.popover,
        Some(ComposerPopover::WorkflowAddCommand { step_id, value })
            if step_id == "tests" && value == "cargo test"
    ));
    assert_passive_error(&passive);

    assert!(
        !tui_config_path(&root).exists(),
        "passive composer changes must not create tui config"
    );
}

#[test]
fn workflow_composer_wrap_tracks_typing_navigation_and_newlines() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.mode = ComposerMode::Workflow;
    render_to_text(&mut app, 100, 24);
    let area = rendered_composer_prompt_area(&app);
    let x = area.x + COMPOSER_PROMPT_PREFIX_WIDTH as u16;
    let width = usize::from(area.right() - x);
    let prefix = "a".repeat(width - 2);
    app.composer.set_prompt(prefix.clone());

    for (key, suffix, row, col) in [
        (KeyCode::Char('b'), "b", 1, width - 1),
        (KeyCode::Char('c'), "bc", 1, 0),
        (KeyCode::Left, "bc", 0, width - 1),
        (KeyCode::Right, "bc", 1, 0),
        (KeyCode::Char('d'), "bcd", 1, 1),
        (KeyCode::Left, "bcd", 1, 0),
        (KeyCode::End, "bcd", 1, 1),
        (KeyCode::Backspace, "bc", 1, 0),
        (KeyCode::Char(' '), "bc ", 1, 0),
        (KeyCode::Char('d'), "bc d", 1, 1),
        (KeyCode::Backspace, "bc ", 1, 0),
        (KeyCode::Backspace, "bc", 1, 0),
        (KeyCode::Enter, "bc\n", 1, 0),
        (KeyCode::Backspace, "bc", 1, 0),
        (KeyCode::Backspace, "b", 1, width - 1),
    ] {
        let modifiers = if key == KeyCode::Enter {
            KeyModifiers::SHIFT
        } else {
            KeyModifiers::NONE
        };
        app.handle_key(KeyEvent::new(key, modifiers), &app_tx, &log_tx)
            .unwrap();
        app.composer.caret_epoch = Instant::now() + Duration::from_secs(60);
        let (buffer, visible, position) = render_to_backend_state(&mut app, 100, 24);
        assert_eq!(app.composer.prompt, format!("{prefix}{suffix}"));
        assert!(visible);
        assert_eq!(position, (x + col as u16, area.y + row), "{key:?}");
        if suffix.starts_with("bc") {
            assert_eq!(buffer[(area.right() - 1, area.y)].symbol(), "c");
        }
    }
}

#[test]
fn workflow_composer_graph_preview_uses_catalog_prompt_id() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow_id = app.composer.workflow_id.clone();
    app.composer.prompt = "typed composer task".to_owned();

    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    assert_eq!(
        graph.step("plan").unwrap().prompt_catalog_id,
        "workflow.plan_implement_review.plan"
    );
}

#[test]
fn workflow_composer_preview_uses_tight_labels_when_full_does_not_fit() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);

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
    assert!(strip_text.contains("Codex/Astra 6.3/xhigh"));
    assert!(!strip_text.contains("Codex / Astra 6.3 / xhigh"));
    for step_title in ["PLAN", "IMPLEMENT", "TESTS", "REVIEW", "GIT"] {
        assert!(strip_text.contains(step_title), "missing {step_title}");
    }

    for field in [
        ComposerWorkflowField::Harness,
        ComposerWorkflowField::Model,
        ComposerWorkflowField::Effort,
    ] {
        composer_workflow_field_hit(&app, "plan", field);
    }
    let title = composer_workflow_title_hit(&app, "plan");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        title.area.x,
        title.area.y,
    ));
    let menu = render_to_text(&mut app, terminal_width, 30);
    assert!(!menu.contains("Harness: Codex"));
    assert!(!menu.contains("Model: Astra 6.3"));
    assert!(!menu.contains("Effort: xhigh"));
    assert!(menu.contains("Skill:"));
}

#[test]
fn workflow_composer_preview_uses_minimal_labels_and_title_menu_edits_hidden_harness() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);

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
    assert!(strip_text.contains("Astra 6.3/xhigh"));
    assert!(!strip_text.contains("Codex/Astra 6.3/xhigh"));
    assert!(!strip_text.contains("Codex / Astra 6.3 / xhigh"));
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
    assert!(!text.contains("Model: Astra 6.3"));
    assert!(!text.contains("Effort: xhigh"));
    assert!(text.contains("Approval: Ask the User"));
    assert!(text.contains("Skill:"));

    app.composer.popover = Some(ComposerPopover::WorkflowTitleMenu {
        step_id: "plan".to_owned(),
        selected: 2,
    });
    let wide = render_to_text(&mut app, 260, 30);
    assert!(!wide.contains("Harness: Codex"));
    assert!(!wide.contains("Model: Astra 6.3"));
    assert!(!wide.contains("Effort: xhigh"));
    assert!(wide.contains("Skill:"));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowTitleMenu {
            ref step_id,
            selected: 2,
        }) if step_id == "plan"
    ));
    popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowTitleMenuEntry(1))
    });

    let narrow = render_to_text(&mut app, terminal_width, 30);
    assert!(narrow.contains("Harness: Codex"));
    assert!(!narrow.contains("Model: Astra 6.3"));
    assert!(!narrow.contains("Effort: xhigh"));
    popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowTitleMenuEntry(1))
    });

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

    let assert_harness_picker = |app: &TuiApp, anchor: Rect, width| {
        let codex = popover_hit(app, |kind| {
            matches!(kind, PopoverHitKind::ComposerWorkflowHarnessEntry(0))
        });
        let picker_height = (HarnessKind::REAL_HARNESSES.len() as u16 + 2).clamp(4, 10);
        let popup = anchored_rect(anchor, 24, picker_height, Rect::new(0, 0, width, 30));
        assert_eq!(codex.area, Rect::new(popup.x + 1, popup.y + 1, 22, 1));
        codex
    };
    render_to_text(&mut app, terminal_width, 30);
    assert_harness_picker(&app, title.area, terminal_width);

    render_to_text(&mut app, 260, 30);
    let inline = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Harness);
    assert_harness_picker(&app, inline.area, 260);

    render_to_text(&mut app, terminal_width, 30);
    let codex = assert_harness_picker(&app, title.area, terminal_width);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        codex.area.x,
        codex.area.y,
    ));
    assert!(app.composer.popover.is_none());
    assert_eq!(
        app.workflow_node_override(&workflow_id, "plan")
            .unwrap()
            .harness,
        Some(HarnessKind::Codex)
    );
    let buffer = render_to_buffer(&mut app, 260, 30);
    let harness = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Harness);
    assert_eq!(
        buffer_row_text(&buffer, harness.area.y, harness.area.x, harness.area.width),
        "Codex"
    );
}

#[test]
fn workflow_composer_progressive_labels_match_every_expansion_boundary() {
    let (_temp, root) = temp_root();
    let app = test_app(root);
    let workflow_id = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let step_index = |step_id: &str| {
        graph
            .steps()
            .iter()
            .position(|step| step.id == step_id)
            .unwrap()
    };
    let eligible_steps = ["plan", "replan", "implement", "refactor", "review", "git"];
    let resolver = app.composer_workflow_layout_resolver(&workflow_id, &graph);
    assert_eq!(
        resolver.eligible_step_indices().to_vec(),
        eligible_steps
            .iter()
            .map(|step_id| step_index(step_id))
            .collect::<Vec<_>>()
    );
    let mut densities = vec![ComposerWorkflowLabelDensity::Minimal; graph.steps().len()];
    let mut states = vec![resolver.layout(&graph, &densities)];
    for target in [
        ComposerWorkflowLabelDensity::Tight,
        ComposerWorkflowLabelDensity::Full,
    ] {
        for step_id in eligible_steps {
            densities[step_index(step_id)] = target;
            states.push(resolver.layout(&graph, &densities));
        }
    }
    assert_eq!(states.len(), 13);
    let tests_index = step_index("tests");
    for state in &states {
        assert_eq!(state.nodes[tests_index].title, "TESTS");
        assert_eq!(state.nodes[tests_index].detail, "run tests");
        assert!(state.nodes[tests_index].detail_segments.is_empty());
    }
    assert_eq!(
        states[0].nodes[step_index("plan")].detail,
        "Astra 6.3/xhigh"
    );
    assert_eq!(
        states[0].nodes[step_index("implement")].detail,
        "Multiple/Multiple"
    );
    assert_eq!(
        states[0].nodes[step_index("review")].detail,
        "Astra 6.3/High"
    );
    assert_eq!(states[0].nodes[step_index("git")].detail, "Sol 6.2/high");
    assert_eq!(
        states[6].nodes[step_index("plan")].detail,
        "Codex/Astra 6.3/xhigh"
    );
    assert_eq!(
        states[6].nodes[step_index("git")].detail,
        "Codex/Sol 6.2/high"
    );
    assert_eq!(
        states[7].nodes[step_index("plan")].detail,
        "Codex / Astra 6.3 / xhigh"
    );
    assert_eq!(
        states[12].nodes[step_index("git")].detail,
        "Codex / Sol 6.2 / high"
    );

    for (index, state) in states.iter().enumerate().skip(1) {
        let previous = &states[index - 1];
        let width = composer_workflow_preview_content_width_for_test(&graph, state);
        let previous_width = composer_workflow_preview_content_width_for_test(&graph, previous);
        assert!(
            width > previous_width,
            "state {index}: width {width} should exceed {previous_width}"
        );
        let exact = app.composer_workflow_graph_layout_for_preview(
            &workflow_id,
            &graph,
            u16::try_from(width).unwrap(),
        );
        assert_eq!(exact, *state, "exact fit for state {index}");
        let below = app.composer_workflow_graph_layout_for_preview(
            &workflow_id,
            &graph,
            u16::try_from(width - 1).unwrap(),
        );
        assert_eq!(below, *previous, "one column below state {index}");
    }

    let minimal_width = composer_workflow_preview_content_width_for_test(&graph, &states[0]);
    let below_minimal = app.composer_workflow_graph_layout_for_preview(
        &workflow_id,
        &graph,
        u16::try_from(minimal_width - 1).unwrap(),
    );
    assert_eq!(below_minimal, states[0]);
    let full_icon = composer_workflow_final_automation_icon(&graph, &states[10]).unwrap();
    assert!(
        full_icon.x.saturating_add(full_icon.width) >= states[10].layout.width,
        "final automation icon must be included in the fit width"
    );
}

#[test]
fn workflow_composer_progressive_labels_do_not_bypass_blocked_providers_or_space_early() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow_id = app.composer.workflow_id.clone();
    set_manual_workflow_step_profile(
        &mut app,
        &workflow_id,
        "plan",
        HarnessKind::OpenCode,
        "opencode-go/long-earlier-model",
        "high",
    );
    set_manual_workflow_step_profile(
        &mut app,
        &workflow_id,
        "implement",
        HarnessKind::Codex,
        "gpt-6.3-astra",
        "xhigh",
    );
    set_manual_workflow_step_profile(
        &mut app,
        &workflow_id,
        "review",
        HarnessKind::Antigravity,
        "Gemini Neon",
        "low",
    );
    set_manual_workflow_step_profile(
        &mut app,
        &workflow_id,
        "git",
        HarnessKind::Codex,
        "gpt-6.2-sol",
        "high",
    );
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let step_index = |step_id: &str| {
        graph
            .steps()
            .iter()
            .position(|step| step.id == step_id)
            .unwrap()
    };
    let resolver = app.composer_workflow_layout_resolver(&workflow_id, &graph);
    let minimal = vec![ComposerWorkflowLabelDensity::Minimal; graph.steps().len()];
    let all_minimal = resolver.layout(&graph, &minimal);
    let plan_tight = resolver.layout(
        &graph,
        &workflow_composer_density_vector(
            &graph,
            ComposerWorkflowLabelDensity::Minimal,
            &[("plan", ComposerWorkflowLabelDensity::Tight)],
        ),
    );
    let review_tight_only = resolver.layout(
        &graph,
        &workflow_composer_density_vector(
            &graph,
            ComposerWorkflowLabelDensity::Minimal,
            &[("review", ComposerWorkflowLabelDensity::Tight)],
        ),
    );
    let git_tight_only = resolver.layout(
        &graph,
        &workflow_composer_density_vector(
            &graph,
            ComposerWorkflowLabelDensity::Minimal,
            &[("git", ComposerWorkflowLabelDensity::Tight)],
        ),
    );
    let plan_tight_width = composer_workflow_preview_content_width_for_test(&graph, &plan_tight);
    let available = plan_tight_width - 1;
    assert!(composer_workflow_preview_content_width_for_test(&graph, &all_minimal) <= available);
    assert!(
        composer_workflow_preview_content_width_for_test(&graph, &review_tight_only) <= available,
        "a later Antigravity step would fit on its own"
    );
    assert!(
        composer_workflow_preview_content_width_for_test(&graph, &git_tight_only) <= available,
        "a later Git step would fit on its own"
    );
    let blocked = app.composer_workflow_graph_layout_for_preview(
        &workflow_id,
        &graph,
        u16::try_from(available).unwrap(),
    );
    assert_eq!(blocked, all_minimal);
    assert_eq!(
        blocked.nodes[step_index("plan")].detail,
        "long-earlier-model/high"
    );
    assert_eq!(
        blocked.nodes[step_index("implement")].detail,
        "Astra 6.3/xhigh"
    );
    assert_eq!(blocked.nodes[step_index("review")].detail, "Neon/Low");
    assert_eq!(blocked.nodes[step_index("git")].detail, "Sol 6.2/high");
    for step_id in ["plan", "implement", "review", "git"] {
        assert!(
            !blocked.nodes[step_index(step_id)].detail.contains(" / "),
            "spacing began before every provider was visible for {step_id}"
        );
    }

    let all_tight = resolver.layout(
        &graph,
        &vec![ComposerWorkflowLabelDensity::Tight; graph.steps().len()],
    );
    let all_tight_width = composer_workflow_preview_content_width_for_test(&graph, &all_tight);
    for step_id in ["plan", "implement", "review", "git"] {
        let detail = &all_tight.nodes[step_index(step_id)].detail;
        assert!(detail.contains('/'), "{step_id}: {detail}");
        assert!(!detail.contains(" / "), "{step_id}: {detail}");
    }
    assert_eq!(
        app.composer_workflow_graph_layout_for_preview(
            &workflow_id,
            &graph,
            u16::try_from(all_tight_width).unwrap(),
        ),
        all_tight
    );
    let all_tight_minus_one = app.composer_workflow_graph_layout_for_preview(
        &workflow_id,
        &graph,
        u16::try_from(all_tight_width - 1).unwrap(),
    );
    for step_id in ["plan", "implement", "review", "git"] {
        assert!(
            !all_tight_minus_one.nodes[step_index(step_id)]
                .detail
                .contains(" / "),
            "Full spacing must wait until every provider is visible: {step_id}"
        );
    }

    let plan_full_layout = resolver.layout(
        &graph,
        &workflow_composer_density_vector(
            &graph,
            ComposerWorkflowLabelDensity::Tight,
            &[("plan", ComposerWorkflowLabelDensity::Full)],
        ),
    );
    let plan_full_width =
        composer_workflow_preview_content_width_for_test(&graph, &plan_full_layout);
    let exact_plan_full = app.composer_workflow_graph_layout_for_preview(
        &workflow_id,
        &graph,
        u16::try_from(plan_full_width).unwrap(),
    );
    assert_eq!(exact_plan_full, plan_full_layout);
    assert_eq!(
        exact_plan_full.nodes[step_index("plan")].detail,
        "OpenCode / long-earlier-model / high"
    );
    let below_plan_full = app.composer_workflow_graph_layout_for_preview(
        &workflow_id,
        &graph,
        u16::try_from(plan_full_width - 1).unwrap(),
    );
    assert_eq!(below_plan_full, all_tight);
    for step_id in ["plan", "implement", "review", "git"] {
        assert!(
            !below_plan_full.nodes[step_index(step_id)]
                .detail
                .contains(" / "),
            "spacing began one column before the first Full upgrade fit for {step_id}"
        );
    }
}

#[test]
fn replan_disabled_has_no_controls_on_cold_or_warm_render() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::Disabled;
    let id = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&id).unwrap();
    let step = graph.step("replan").unwrap();
    let _guard = super::super::guarded_fs::forbid_io();
    for width in [80, 260] {
        for _ in 0..2 {
            render_to_buffer(&mut app, width, 30);
            let layout = app.composer_workflow_graph_layout(&id, &graph);
            let node = layout.nodes.iter().find(|n| n.step_id == "replan").unwrap();
            assert!(node.disabled && node.detail_segments.is_empty());
            assert!(app.workflow_effort_entries_for_step(&id, step).is_empty());
            assert!(app.workflow_model_entries_for_step(&id, step).is_empty());
        }
    }
}

#[test]
fn workflow_composer_progressive_labels_skip_disabled_review() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.forgra_config.review.minimum_impact = ReviewMinimum::Disabled;
    let workflow_id = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let step_index = |step_id: &str| {
        graph
            .steps()
            .iter()
            .position(|step| step.id == step_id)
            .unwrap()
    };
    let eligible_steps = ["plan", "replan", "implement", "refactor", "git"];
    let resolver = app.composer_workflow_layout_resolver(&workflow_id, &graph);
    assert_eq!(
        resolver.eligible_step_indices().to_vec(),
        eligible_steps
            .iter()
            .map(|step_id| step_index(step_id))
            .collect::<Vec<_>>()
    );
    let mut densities = vec![ComposerWorkflowLabelDensity::Minimal; graph.steps().len()];
    let mut states = vec![resolver.layout(&graph, &densities)];
    for target in [
        ComposerWorkflowLabelDensity::Tight,
        ComposerWorkflowLabelDensity::Full,
    ] {
        for step_id in eligible_steps {
            densities[step_index(step_id)] = target;
            states.push(resolver.layout(&graph, &densities));
        }
    }
    assert_eq!(states.len(), 11);
    let review_index = step_index("review");
    for state in &states {
        assert_eq!(state.nodes[review_index].title, "REVIEW");
        assert_eq!(state.nodes[review_index].detail, "Disabled");
        assert!(state.nodes[review_index].detail_segments.is_empty());
    }
    for (index, state) in states.iter().enumerate().skip(1) {
        let previous = &states[index - 1];
        let width = composer_workflow_preview_content_width_for_test(&graph, state);
        let twice_previous = composer_workflow_preview_content_width_for_test(&graph, previous);
        assert!(width > twice_previous);
        assert_eq!(
            app.composer_workflow_graph_layout_for_preview(
                &workflow_id,
                &graph,
                u16::try_from(width).unwrap(),
            ),
            *state,
            "exact fit for disabled-review state {index}"
        );
        assert_eq!(
            app.composer_workflow_graph_layout_for_preview(
                &workflow_id,
                &graph,
                u16::try_from(width - 1).unwrap(),
            ),
            *previous,
            "one column below disabled-review state {index}"
        );
    }
    let full_width = composer_workflow_preview_content_width_for_test(&graph, &states[8]);
    let terminal_width = terminal_width_for_composer_workflow_preview_content(&mut app, full_width);
    render_to_text(&mut app, terminal_width, 30);
    assert!(
        app.layout
            .composer_workflow_field_hits
            .iter()
            .all(|hit| hit.step_id != "review")
    );
    assert!(
        app.layout
            .composer_workflow_title_hits
            .iter()
            .all(|hit| hit.step_id != "review")
    );
}

#[test]
fn workflow_composer_partial_expansion_controls_follow_selected_layout() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow_id = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let resolver = app.composer_workflow_layout_resolver(&workflow_id, &graph);
    let plan_tight = resolver.layout(
        &graph,
        &workflow_composer_density_vector(
            &graph,
            ComposerWorkflowLabelDensity::Minimal,
            &[("plan", ComposerWorkflowLabelDensity::Tight)],
        ),
    );
    let width = composer_workflow_preview_content_width_for_test(&graph, &plan_tight);
    let terminal_width = terminal_width_for_composer_workflow_preview_content(&mut app, width);
    let text = render_to_text(&mut app, terminal_width, 30);
    let preview = app.layout.composer_workflow_preview_area.unwrap();
    assert_eq!(usize::from(preview.width), width);
    assert_eq!(preview.height, COMPOSER_WORKFLOW_PREVIEW_ROWS);
    assert_eq!(app.composer.workflow_preview_scroll_x, 0);
    let strip_text = composer_workflow_preview_strip_text(&app, &text);
    assert!(strip_text.contains("Codex/Astra 6.3/xhigh"), "{strip_text}");
    assert!(strip_text.contains("Multiple/Multiple"), "{strip_text}");
    assert!(
        !strip_text.contains("Codex/Multiple/Multiple"),
        "{strip_text}"
    );
    assert!(strip_text.contains("Sol 6.2/high"), "{strip_text}");

    let plan_harness = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Harness);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        plan_harness.area.x,
        plan_harness.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowHarness { ref step_id, .. }) if step_id == "plan"
    ));
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

    assert!(
        !app.layout.composer_workflow_field_hits.iter().any(|hit| {
            hit.step_id == "implement" && hit.field == ComposerWorkflowField::Harness
        })
    );
    let implement_model =
        composer_workflow_field_hit(&app, "implement", ComposerWorkflowField::Model);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        implement_model.area.x,
        implement_model.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowModel { ref step_id, .. }) if step_id == "implement"
    ));
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

    let implement_title = composer_workflow_title_hit(&app, "implement");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        implement_title.area.x,
        implement_title.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowTitleMenu { ref step_id, .. }) if step_id == "implement"
    ));
    let implement_entries = app.composer_workflow_title_menu_entries_for_step_id("implement");
    let menu_debug = format!("{implement_entries:?}");
    assert!(menu_debug.contains("Harness: Codex"), "{menu_debug}");
    assert!(!menu_debug.contains("Model: Multiple"), "{menu_debug}");
    assert!(!menu_debug.contains("Effort: Multiple"), "{menu_debug}");
    let plan_debug = format!(
        "{:?}",
        app.composer_workflow_title_menu_entries_for_step_id("plan")
    );
    assert!(!plan_debug.contains("Harness:"), "{plan_debug}");
    assert!(!plan_debug.contains("Model:"), "{plan_debug}");
    assert!(!plan_debug.contains("Effort:"), "{plan_debug}");
    let harness_index = implement_entries
        .iter()
        .position(|entry| format!("{entry:?}").contains("Harness: Codex"))
        .unwrap();
    app.composer.popover = Some(ComposerPopover::WorkflowTitleMenu {
        step_id: "implement".to_owned(),
        selected: harness_index,
    });
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowHarness { ref step_id, .. }) if step_id == "implement"
    ));
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

    render_to_text(&mut app, terminal_width, 30);
    for step_id in ["implement", "review"] {
        let title = composer_workflow_title_hit(&app, step_id);
        let profile =
            profile_header_hit(&app, step_id, ComposerWorkflowProfileAction::OpenProfiles);
        let title_center = title.area.x + title.area.width / 2;
        let profile_center = profile.area.x + profile.area.width / 2;
        assert!(
            profile_center.abs_diff(title_center) <= 1,
            "{step_id}: profile center {profile_center} vs title center {title_center}"
        );
    }

    let git_automation =
        composer_workflow_field_hit(&app, "git", ComposerWorkflowField::Automation);
    let buffer = render_to_buffer(&mut app, terminal_width, 30);
    assert_eq!(
        buffer_row_text(
            &buffer,
            git_automation.area.y,
            git_automation.area.x,
            git_automation.area.width
        )
        .trim_end(),
        "⚡"
    );
    let icon = composer_workflow_final_automation_icon(&graph, &plan_tight).unwrap();
    assert_eq!(icon.x.saturating_add(icon.width), width);
    let profile_header = app
        .layout
        .composer_workflow_profile_hits
        .iter()
        .find(|hit| hit.step_id == "implement")
        .unwrap();
    assert!(profile_header.area.width > 0);
}

#[test]
fn workflow_composer_progressive_layout_keeps_icon_modes_and_truncation() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow_id = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let step_index = |step_id: &str| {
        graph
            .steps()
            .iter()
            .position(|step| step.id == step_id)
            .unwrap()
    };
    for (icon_mode, plan_icon, tests_icon, git_icon) in [
        (IconMode::Unicode, "✋", "⚡", "⚡"),
        (IconMode::Nerd, "✋", "⚡", "⚡"),
        (IconMode::Ascii, "M", "A", "A"),
    ] {
        app.icon_mode = icon_mode;
        let resolver = app.composer_workflow_layout_resolver(&workflow_id, &graph);
        let partial = resolver.layout(
            &graph,
            &workflow_composer_density_vector(
                &graph,
                ComposerWorkflowLabelDensity::Minimal,
                &[
                    ("plan", ComposerWorkflowLabelDensity::Tight),
                    ("replan", ComposerWorkflowLabelDensity::Tight),
                    ("implement", ComposerWorkflowLabelDensity::Tight),
                ],
            ),
        );
        let width = composer_workflow_preview_content_width_for_test(&graph, &partial);
        assert_eq!(
            app.composer_workflow_graph_layout_for_preview(
                &workflow_id,
                &graph,
                u16::try_from(width).unwrap(),
            ),
            partial,
            "exact fit in {icon_mode:?}"
        );
        assert!(partial.layout.height <= COMPOSER_WORKFLOW_PREVIEW_ROWS as usize);
        assert_eq!(partial.nodes[step_index("plan")].connector_label, plan_icon);
        assert_eq!(
            partial.nodes[step_index("tests")].connector_label,
            tests_icon
        );
        let terminal_width = terminal_width_for_composer_workflow_preview_content(&mut app, width);
        let buffer = render_to_buffer(&mut app, terminal_width, 30);
        let preview = app.layout.composer_workflow_preview_area.unwrap();
        assert_eq!(preview.height, COMPOSER_WORKFLOW_PREVIEW_ROWS);
        let git = composer_workflow_field_hit(&app, "git", ComposerWorkflowField::Automation);
        assert_eq!(
            buffer_row_text(&buffer, git.area.y, git.area.x, git.area.width).trim_end(),
            git_icon,
            "final automation icon in {icon_mode:?}"
        );
        assert!(app.composer.workflow_preview_scroll_x == 0);
    }

    app.icon_mode = IconMode::Unicode;
    set_manual_workflow_step_profile(
        &mut app,
        &workflow_id,
        "plan",
        HarnessKind::Codex,
        "abcdefghijklmnopqrstuvwxyz1234",
        "xhigh",
    );
    let resolver = app.composer_workflow_layout_resolver(&workflow_id, &graph);
    let minimal = resolver.layout(
        &graph,
        &workflow_composer_density_vector(&graph, ComposerWorkflowLabelDensity::Minimal, &[]),
    );
    let tight = resolver.layout(
        &graph,
        &workflow_composer_density_vector(&graph, ComposerWorkflowLabelDensity::Tight, &[]),
    );
    let full = resolver.layout(
        &graph,
        &workflow_composer_density_vector(&graph, ComposerWorkflowLabelDensity::Full, &[]),
    );
    let plan_index = step_index("plan");
    assert_eq!(
        UnicodeWidthStr::width(minimal.nodes[plan_index].detail.as_str()),
        36
    );
    assert_eq!(
        UnicodeWidthStr::width(tight.nodes[plan_index].detail.as_str()),
        42
    );
    assert!(full.nodes[plan_index].detail.ends_with("..."));
    assert_eq!(
        UnicodeWidthStr::width(full.nodes[plan_index].detail.as_str()),
        COMPOSER_WORKFLOW_NODE_ROW_MAX_WIDTH
    );
    for layout in [&minimal, &tight, &full] {
        for segment in &layout.nodes[plan_index].detail_segments {
            assert!(segment.end <= COMPOSER_WORKFLOW_NODE_ROW_MAX_WIDTH);
            assert!(segment.start < segment.end);
        }
        assert!(layout.layout.height <= COMPOSER_WORKFLOW_PREVIEW_ROWS as usize);
    }
    assert_eq!(
        full.nodes[plan_index]
            .detail_segments
            .last()
            .map(|segment| segment.field),
        Some(ComposerWorkflowDetailField::Effort)
    );
}

#[test]
fn workflow_composer_field_pickers_fall_back_to_their_step_title_then_center() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let area = Rect::new(0, 0, 260, 30);
    render_to_text(&mut app, area.width, area.height);

    let fields = [
        ComposerWorkflowField::Harness,
        ComposerWorkflowField::Model,
        ComposerWorkflowField::Effort,
    ];
    let step = "implement";
    let rect = |app: &TuiApp, field| app.composer_workflow_dropdown_rect(step, field, 32, 5, area);
    for field in fields {
        let inline = composer_workflow_field_hit(&app, step, field);
        assert_eq!(rect(&app, field), anchored_rect(inline.area, 32, 5, area));
    }

    app.layout
        .composer_workflow_field_hits
        .retain(|hit| hit.step_id != step);
    let title = app
        .layout
        .composer_workflow_title_hits
        .iter_mut()
        .find(|hit| hit.step_id == step)
        .unwrap();
    title.area = Rect::new(257, 1, 3, 1);
    for field in fields {
        assert_eq!(rect(&app, field), Rect::new(228, 2, 32, 5));
    }

    app.layout
        .composer_workflow_title_hits
        .retain(|hit| hit.step_id != step);
    for field in fields {
        assert_eq!(rect(&app, field), centered_rect(32, 5, area));
    }
}

#[test]
fn workflow_composer_title_menu_treats_partial_field_hits_as_visible() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    render_to_text(&mut app, 260, 30);

    app.layout.composer_workflow_field_hits.retain(|hit| {
        hit.workflow_id == app.composer.workflow_id
            && hit.step_id == "plan"
            && hit.field == ComposerWorkflowField::Model
    });
    let model_hit = app
        .layout
        .composer_workflow_field_hits
        .first_mut()
        .expect("visible model hit");
    model_hit.area.width = 1;
    let anchor = model_hit.area;
    let area = Rect::new(0, 0, 260, 30);
    assert_eq!(
        app.composer_workflow_dropdown_rect("plan", ComposerWorkflowField::Model, 32, 5, area),
        anchored_rect(anchor, 32, 5, area)
    );

    let entries = format!(
        "{:?}",
        app.composer_workflow_title_menu_entries_for_step_id("plan")
    );
    assert!(entries.contains("Harness: Codex"), "{entries}");
    assert!(!entries.contains("Model: Astra 6.3"), "{entries}");
    assert!(entries.contains("Effort: xhigh"), "{entries}");
    assert!(entries.contains("Skill:"), "{entries}");
}

#[test]
fn workflow_composer_git_node_uses_git_role_profile() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "commit": {
                    "harness": "codex",
                    "model": "gpt-commit",
                    "effort": "high"
                },
                "resolver": {
                    "harness": "codex",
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
    let tests_node = layout
        .nodes
        .iter()
        .find(|node| node.step_id == "tests")
        .unwrap();

    assert_eq!(git_node.detail, "Codex / gpt-commit / high");
    assert_eq!(tests_node.detail, "run tests");
    assert!(
        layout
            .nodes
            .iter()
            .all(|node| !node.detail.contains("resolver-model"))
    );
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

    assert_eq!(git_node.detail, "AGY / Flash 3.5 / Medium");
}

#[test]
fn workflow_composer_connector_icons_follow_automation_overrides() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow_id = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();

    let layout = app.composer_workflow_graph_layout(&workflow_id, &graph);
    assert!(layout.nodes[1].title.contains("Follows Plan"));
    assert_eq!(layout.nodes[0].connector_label, "✋");
    assert_eq!(layout.nodes[4].connector_label, "⚡");

    let overrides = app
        .workflow_overrides
        .entry(workflow_id.clone())
        .or_default();
    overrides.entry("plan".to_owned()).or_default().automation =
        Some(StepAutomationMode::Automatic);
    overrides.entry("tests".to_owned()).or_default().automation = Some(StepAutomationMode::Manual);

    let layout = app.composer_workflow_graph_layout(&workflow_id, &graph);
    assert!(layout.nodes[1].title.contains("Follows Plan"));
    assert_eq!(layout.nodes[0].connector_label, "⚡");
    assert_eq!(layout.nodes[4].connector_label, "✋");

    app.icon_mode = IconMode::Ascii;
    let ascii = app.composer_workflow_graph_layout(&workflow_id, &graph);
    assert_eq!(ascii.nodes[0].connector_label, "A");
    assert_eq!(ascii.nodes[4].connector_label, "M");
    assert!(
        ascii
            .layout
            .lines
            .iter()
            .all(|line| line.to_string().is_ascii())
    );

    app.icon_mode = IconMode::Nerd;
    let nerd = app.composer_workflow_graph_layout(&workflow_id, &graph);
    assert_eq!(nerd.nodes[0].connector_label, "⚡");
    assert_eq!(nerd.nodes[4].connector_label, "✋");
}

#[test]
fn workflow_composer_automation_hits_follow_icon_modes() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow_id = app.composer.workflow_id.clone();

    for (icon_mode, plan_icon, tests_icon, git_icon) in [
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
        assert_eq!(hits.len(), layout.layout.edges.len());
        assert!(!hits.iter().any(|hit| hit.step_id == "replan"));
        assert!(hits.iter().any(|hit| hit.step_id == "plan"));
        assert!(hits.iter().any(|hit| hit.step_id == "tests"));
        assert!(hits.iter().any(|hit| hit.step_id == "git"));

        let plan = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Automation);
        let tests = composer_workflow_field_hit(&app, "tests", ComposerWorkflowField::Automation);
        let git = composer_workflow_field_hit(&app, "git", ComposerWorkflowField::Automation);
        assert_eq!(
            buffer_row_text(&buffer, plan.area.y, plan.area.x, plan.area.width).trim_end(),
            plan_icon
        );
        assert_eq!(
            buffer_row_text(&buffer, tests.area.y, tests.area.x, tests.area.width).trim_end(),
            tests_icon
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
    let (_temp, root) = temp_root();
    let app = test_app(root);
    let graph = WorkflowGraph::builder()
        .step(
            crate::workflows::types::Step::tool::<RunTestsResult>(
                "start",
                ToolSpec::RunTests {
                    commands: Vec::new(),
                },
                Vec::new(),
                StepMode::ReadOnly,
            )
            .unwrap()
            .with_description("x"),
        )
        .step(
            crate::workflows::types::Step::tool::<RunTestsResult>(
                "left",
                ToolSpec::RunTests {
                    commands: Vec::new(),
                },
                vec!["start".to_owned()],
                StepMode::ReadOnly,
            )
            .unwrap()
            .with_description("x"),
        )
        .step(
            crate::workflows::types::Step::tool::<RunTestsResult>(
                "right",
                ToolSpec::RunTests {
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
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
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
    let tests = composer_workflow_field_hit(&app, "tests", ComposerWorkflowField::Automation);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        tests.area.x,
        tests.area.y,
    ));
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "tests"),
        Some(StepAutomationMode::Manual)
    );

    render_to_text(&mut app, 260, 30);
    let tests = composer_workflow_field_hit(&app, "tests", ComposerWorkflowField::Automation);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        tests.area.x,
        tests.area.y,
    ));
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "tests"),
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
fn workflow_composer_preview_scroll_reveals_later_steps() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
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
    // Keep the same panel width used to calibrate the preview above.
    app.reconcile_side_panel(render_width);
    app.set_side_panel_visible(true);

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
fn workflow_composer_header_segments_open_mode_and_target_selectors() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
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
fn workflow_composer_step_fields_open_popovers() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    render_to_text(&mut app, 260, 24);
    let workflow_id = app.composer.workflow_id.clone();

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
        }) if step_id == "plan" && value == "gpt-6.3-astra"
    ));
    let picker = render_to_text(&mut app, 260, 24);
    assert!(picker.contains("Astra 6.3"));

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
            selected_entry: Some(3),
        }) if step_id == "plan" && value == "xhigh"
    ));
    let picker = render_to_text(&mut app, 260, 24);
    assert!(picker.contains("xhigh"));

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
        }) if step_id == "git" && value == "gpt-6.2-sol"
    ));
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    assert_eq!(
        app.workflow_model_entries_for_step(&workflow_id, graph.step("git").unwrap())
            .iter()
            .map(|entry| entry.value.as_str())
            .collect::<Vec<_>>(),
        ["gpt-6.2-sol", "gpt-6.3-astra"]
    );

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
            selected_entry: Some(2),
        }) if step_id == "git" && value == "high"
    ));
}

#[test]
fn workflow_composer_git_preview_matches_target_repo_launch_with_partial_overrides() {
    let (_temp, root) = temp_git_root();
    let nested = root.join("nested");
    let subdir = nested.join("src");
    fs::create_dir_all(&subdir).unwrap();
    init_git_repo(&nested);
    write_forgra_config(
        &nested,
        r#"{
            "harness_profiles": {"commit": {"harness": "codex", "model": "gpt-6.2-astra"}},
            "roles": {"git": "commit"}
        }"#,
    );
    let catalog = serde_json::from_value(json!({"harnesses": {"codex": {"models": [
        {"value": "gpt-6.2-sol", "efforts": ["high", "medium"]},
        {"value": "gpt-6.2-astra", "efforts": ["high", "medium"]},
        {"value": "limited", "efforts": ["medium"]}
    ]}}}))
    .unwrap();
    crate::harness_catalog::save_tui_model_catalog(&nested, &catalog).unwrap();
    let mut app = test_app(root);
    app.explorer.replace_rows(vec![ExplorerRow {
        name: "src".to_owned(),
        path: subdir,
        depth: 0,
        is_dir: true,
        expanded: false,
    }]);
    app.set_target_from_selected_explorer();
    let workflow_id = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let step = graph.step("git").unwrap();
    let entries = app.workflow_model_entries_for_step(&workflow_id, step);
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.value.as_str())
            .collect::<Vec<_>>(),
        ["gpt-6.2-sol", "gpt-6.2-astra", "limited"]
    );
    let target_config = crate::harness_config::load_validated_forgra_config(&nested).unwrap();
    let model_picker = |selected_entry| ComposerPopover::WorkflowModel {
        step_id: "git".to_owned(),
        value: String::new(),
        selected_entry,
    };
    for (edit, model, effort, expected_effort) in [
        (
            ComposerPopover::WorkflowHarness {
                step_id: "git".to_owned(),
                selected: 0,
            },
            None,
            None,
            "high",
        ),
        (model_picker(Some(2)), Some("limited"), None, "medium"),
        (model_picker(None), None, None, "high"),
        (
            ComposerPopover::WorkflowEffort {
                step_id: "git".to_owned(),
                value: "medium".to_owned(),
                selected_entry: None,
            },
            None,
            Some("medium"),
            "medium",
        ),
    ] {
        app.composer.popover = Some(edit);
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let saved = app.workflow_node_override(&workflow_id, "git").unwrap();
        assert_eq!(saved.harness, Some(HarnessKind::Codex));
        assert_eq!(saved.model.as_deref(), model);
        assert_eq!(saved.effort.as_deref(), effort);
        let preview = app.effective_workflow_step_profile(&workflow_id, step);
        let (_, launched) = crate::task_runner::resolved_step_harness_options(
            step,
            step.harness_role,
            &app.workflow_options(&workflow_id),
            &target_config,
            &catalog,
        );
        assert_eq!(preview.harness_options(), launched);
        assert_eq!(launched.model.as_deref(), model.or(Some("gpt-6.2-astra")));
        assert_eq!(launched.effort.as_deref(), Some(expected_effort));
    }
}

#[test]
fn workflow_composer_harness_selection_clears_stale_model_for_acp() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
        "harness_profiles":{"plan":{"harness":"codex","model":"gpt-6.2-sol","effort":"high"}},
        "roles":{"plan":"plan"}
    }"#,
    );
    let mut app = test_app(root);
    let workflow_id = app.composer.workflow_id.clone();
    app.workflow_overrides
        .entry(workflow_id.clone())
        .or_default()
        .entry("plan".to_owned())
        .or_default()
        .model = Some("stale-model".to_owned());

    app.composer.popover = Some(ComposerPopover::WorkflowHarness {
        step_id: "plan".to_owned(),
        selected: 1,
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
    assert!(override_config.model.is_none());
    assert!(override_config.effort.is_none());

    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let (harness, options) = crate::task_runner::resolved_step_harness_options(
        graph.step("plan").unwrap(),
        graph.step("plan").unwrap().harness_role,
        &app.workflow_options(&workflow_id),
        &app.forgra_config,
        &app.model_catalog,
    );
    assert_eq!(harness, HarnessKind::Antigravity);
    assert_eq!((options.model, options.effort), (None, None));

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
        "Neon"
    );
    assert_eq!(
        buffer_row_text(&buffer, effort.area.y, effort.area.x, effort.area.width),
        "High"
    );
}

#[test]
fn workflow_composer_diagram_picker_mouse_clicks_commit_and_close() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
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
        matches!(kind, PopoverHitKind::ComposerWorkflowHarnessEntry(1))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        antigravity.area.x,
        antigravity.area.y,
    ));
    assert!(app.composer.popover.is_none());
    let override_config = app
        .workflow_overrides
        .get(&workflow_id)
        .and_then(|steps| steps.get("plan"))
        .unwrap();
    assert_eq!(override_config.harness, Some(HarnessKind::Antigravity));
    assert!(override_config.model.is_none());
    assert!(override_config.effort.is_none());

    assert!(render_to_text(&mut app, 260, 30).contains("Agy loading"));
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
        "Neon"
    );
    assert_eq!(
        buffer_row_text(&buffer, effort.area.y, effort.area.x, effort.area.width),
        "High"
    );

    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let step = graph.step("plan").unwrap();
    let model_entries = app.workflow_model_entries_for_step(&workflow_id, step);
    let model_index = model_entries
        .iter()
        .position(|entry| entry.value == "Gemini Carbon")
        .unwrap();
    assert_eq!(model_entries[model_index].label, "(built-in) Carbon");
    app.fresh_catalogs.push(HarnessKind::Antigravity);
    let model_entries = app.workflow_model_entries_for_step(&workflow_id, step);
    assert_eq!(model_entries[model_index].label, "Carbon");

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
    assert!(app.composer.popover.is_none());
    assert_eq!(
        app.workflow_overrides
            .get(&workflow_id)
            .and_then(|steps| steps.get("plan"))
            .and_then(|override_config| override_config.model.as_deref()),
        Some("Gemini Carbon")
    );
    let buffer = render_to_buffer(&mut app, 260, 30);
    let model = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Model);
    assert_eq!(
        buffer_row_text(&buffer, model.area.y, model.area.x, model.area.width).trim_end(),
        "Carbon"
    );

    let effort_entries = app.workflow_effort_entries_for_step(&workflow_id, step);
    let effort_index = effort_entries
        .iter()
        .position(|entry| entry.value == "High")
        .unwrap();
    let effort_value = effort_entries[effort_index].value.clone();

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
    assert!(app.composer.popover.is_none());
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
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    render_to_text(&mut app, 260, 24);

    let title = composer_workflow_title_hit(&app, "plan");
    let harness = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Harness);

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
}

#[test]
fn workflow_composer_step_title_menu_hides_visible_profile_fields_and_keeps_other_rows() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow_id = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let full = app.composer_workflow_graph_layout_with_density(
        &workflow_id,
        &graph,
        ComposerWorkflowLabelDensity::Full,
    );
    let full_width = composer_workflow_preview_content_width_for_test(&graph, &full);
    let terminal_width = terminal_width_for_composer_workflow_preview_content(&mut app, full_width);
    render_to_text(&mut app, terminal_width, 24);
    for field in [
        ComposerWorkflowField::Harness,
        ComposerWorkflowField::Model,
        ComposerWorkflowField::Effort,
    ] {
        composer_workflow_field_hit(&app, "plan", field);
    }

    let title = composer_workflow_title_hit(&app, "plan");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        title.area.x,
        title.area.y,
    ));
    let text = render_to_text(&mut app, terminal_width, 24);

    assert!(!text.contains("Automation:"));
    assert!(!text.contains("Reset automation"));
    assert!(!text.contains("Strategy:"));
    assert!(!text.contains("Harness: Codex"));
    assert!(!text.contains("Model: Astra 6.3"));
    assert!(!text.contains("Effort: xhigh"));
    assert!(text.contains("Approval: Ask the User"));
    assert!(text.contains("Skill:"));
    assert!(!text.contains("bypass"));
    assert!(!text.contains("View profiles"));
    assert!(!text.contains("Use manual settings"));
    assert!(!text.contains("Use profiles"));

    let skill = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowTitleMenuEntry(1))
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
fn workflow_composer_approval_rows_follow_effective_harness_support() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow_id = app.composer.workflow_id.clone();

    let plan = format!(
        "{:?}",
        app.composer_workflow_title_menu_entries_for_step_id("plan")
    );
    let git = format!(
        "{:?}",
        app.composer_workflow_title_menu_entries_for_step_id("git")
    );
    let tests = format!(
        "{:?}",
        app.composer_workflow_title_menu_entries_for_step_id("tests")
    );
    assert!(plan.contains("Approval: Ask the User"), "{plan}");
    assert!(git.contains("Approval: Ask the User"), "{git}");
    assert!(!tests.contains("Approval:"), "{tests}");

    app.update_workflow_node_override(&workflow_id, "plan", |override_config| {
        override_config.harness = Some(HarnessKind::Antigravity);
    });
    let entries = format!(
        "{:?}",
        app.composer_workflow_title_menu_entries_for_step_id("plan")
    );
    assert!(entries.contains("Approval: Ask the User"), "{entries}");
}

#[test]
fn workflow_composer_speed_picker_persists_and_clears_on_non_codex_switch() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let workflow_id = app.composer.workflow_id.clone();
    let entries = app.composer_workflow_title_menu_entries_for_step_id("plan");
    assert!(
        format!("{entries:?}").contains("Speed: Standard"),
        "{entries:?}"
    );

    app.composer.popover = Some(ComposerPopover::WorkflowTitleMenu {
        step_id: "plan".to_owned(),
        selected: entries.len() - 1,
    });
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowSpeed {
            ref step_id,
            selected: 0,
        }) if step_id == "plan"
    ));

    app.composer.popover = Some(ComposerPopover::WorkflowSpeed {
        step_id: "plan".to_owned(),
        selected: 1,
    });
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.workflow_node_override(&workflow_id, "plan")
            .and_then(|override_config| override_config.codex_service_tier),
        Some(CodexServiceTierOverride::Fast)
    );
    assert_eq!(
        app.workflow_options(&workflow_id)
            .harness_override_for_step("plan")
            .and_then(|override_config| override_config.codex_service_tier),
        Some(CodexServiceTierOverride::Fast)
    );
    let config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(
        config["workflow_overrides"][workflow_id.as_str()]["plan"]["codex_service_tier"],
        "fast"
    );

    let selected = settings_harness_entries()
        .iter()
        .position(|harness| *harness == HarnessKind::Antigravity)
        .unwrap();
    app.composer.popover = Some(ComposerPopover::WorkflowHarness {
        step_id: "plan".to_owned(),
        selected,
    });
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.workflow_node_override(&workflow_id, "plan")
            .and_then(|override_config| override_config.codex_service_tier),
        None
    );
    let config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert!(
        config["workflow_overrides"][workflow_id.as_str()]["plan"]
            .get("codex_service_tier")
            .is_none()
    );
}

#[test]
fn workflow_composer_approval_picker_persists_and_harness_switches_apply_policy_rules() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let workflow_id = app.composer.workflow_id.clone();

    render_to_text(&mut app, 180, 24);
    let title = composer_workflow_title_hit(&app, "plan");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        title.area.x,
        title.area.y,
    ));
    let menu = render_to_buffer(&mut app, 180, 24);
    let (x, y) = text_position(&menu, "Approval: Ask the User").unwrap();
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowApproval {
            ref step_id,
            selected: 0,
        }) if step_id == "plan"
    ));

    render_to_text(&mut app, 180, 24);
    let full_access = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowApprovalEntry(3))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        full_access.area.x,
        full_access.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowApproval {
            ref step_id,
            selected: 3,
        }) if step_id == "plan"
    ));
    assert_eq!(
        app.workflow_node_override(&workflow_id, "plan")
            .and_then(|override_config| override_config.approval_policy),
        Some(ApprovalPolicy::FullAccess)
    );
    assert_eq!(
        app.workflow_options(&workflow_id)
            .harness_override_for_step("plan")
            .and_then(|override_config| override_config.approval_policy),
        Some(ApprovalPolicy::FullAccess)
    );
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(
        value["workflow_overrides"][workflow_id.as_str()]["plan"]["approval_policy"],
        "full_access"
    );

    app.composer.popover = Some(ComposerPopover::WorkflowApproval {
        step_id: "plan".to_owned(),
        selected: 1,
    });
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.composer.popover.is_none());
    assert_eq!(
        app.workflow_node_override(&workflow_id, "plan")
            .and_then(|override_config| override_config.approval_policy),
        Some(ApprovalPolicy::Auto)
    );

    for harness in [HarnessKind::Antigravity, HarnessKind::Codex] {
        let selected = settings_harness_entries()
            .iter()
            .position(|entry| *entry == harness)
            .unwrap();
        app.composer.popover = Some(ComposerPopover::WorkflowHarness {
            step_id: "plan".to_owned(),
            selected,
        });
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(
            app.workflow_node_override(&workflow_id, "plan")
                .and_then(|override_config| override_config.approval_policy),
            Some(ApprovalPolicy::Auto),
            "unexpected policy after switching to {harness:?}"
        );
    }
    let plan_step = app
        .workflow_graph_for_id(&workflow_id)
        .unwrap()
        .step("plan")
        .unwrap()
        .clone();
    assert_eq!(
        app.effective_workflow_step_profile(&workflow_id, &plan_step)
            .approval_policy
            .unwrap_or(ApprovalPolicy::AskUser),
        ApprovalPolicy::Auto
    );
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
    let menu = render_to_buffer(&mut app, 180, 24);
    let (x, y) = text_position(&menu, "Skill:").unwrap();
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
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
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow_id = app.composer.workflow_id.clone();
    app.github_settings.pr_mode = GitHubPrMode::DirectApply;
    app.remote_push_after_task_delivery = false;

    render_to_text(&mut app, 280, 30);
    let title = composer_workflow_title_hit(&app, "git");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        title.area.x,
        title.area.y,
    ));
    render_to_text(&mut app, 280, 30);

    let pr = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowTitleMenuEntry(3))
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
            selected: 3,
        }) if step_id == "git"
    ));
    let text = render_to_text(&mut app, 280, 30);
    assert!(text.contains("Commit to: task branch"));
    assert!(text.contains("Push: on"));
    assert!(text.contains("PR: on"));

    let commit = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowTitleMenuEntry(1))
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
            selected: 1,
        }) if step_id == "git"
    ));
    let text = render_to_text(&mut app, 280, 30);
    assert!(text.contains("Commit to: current branch"));
    assert!(text.contains("Push: on"));
    assert!(text.contains("PR: off"));

    let push = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowTitleMenuEntry(2))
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
            selected: 2,
        }) if step_id == "git"
    ));
    let text = render_to_text(&mut app, 280, 30);
    assert!(text.contains("Commit to: current branch"));
    assert!(text.contains("Push: off"));
    assert!(text.contains("PR: off"));
}

#[test]
fn workflow_composer_git_title_menu_toggles_delivery_options() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let workflow_id = app.composer.workflow_id.clone();
    let entries = app.composer_workflow_title_menu_entries_for_step_id("git");
    let entries = format!("{entries:?}");
    assert!(entries.contains("Harness: Codex"), "{entries}");
    assert!(entries.contains("Model: Sol 6.2"), "{entries}");
    assert!(entries.contains("Effort: high"), "{entries}");
    assert!(entries.contains("Approval: Ask the User"), "{entries}");
    assert!(entries.contains("Commit to: current branch"), "{entries}");
    assert!(entries.contains("Push: on"), "{entries}");
    assert!(entries.contains("PR: off"), "{entries}");

    render_to_text(&mut app, 280, 30);
    let title = composer_workflow_title_hit(&app, "git");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        title.area.x,
        title.area.y,
    ));
    render_to_text(&mut app, 280, 30);

    let pr = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowTitleMenuEntry(3))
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
        selected: 1,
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
        selected: 3,
    });
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.effective_workflow_git_delivery(&workflow_id),
        TaskDeliveryOptions::pull_request()
    );

    app.composer.popover = Some(ComposerPopover::WorkflowTitleMenu {
        step_id: "git".to_owned(),
        selected: 2,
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
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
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
    let menu = render_to_buffer(&mut app, 180, 24);
    let text = buffer_to_text(&menu);
    assert!(!text.contains("Automation:"));
    assert!(!text.contains("Reset automation"));
    assert!(!text.contains("Reset strategy"));

    let (x, y) = text_position(&menu, "Reset skill").unwrap();
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));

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
fn workflow_composer_run_test_title_menu_edits_removes_adds_and_reports_invalid_commands() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let workflow_id = app.composer.workflow_id.clone();
    app.workflow_overrides
        .entry(workflow_id.clone())
        .or_default()
        .entry("tests".to_owned())
        .or_default()
        .commands = Some(vec![vec!["cargo".to_owned(), "test".to_owned()]]);

    render_to_text(&mut app, 260, 30);
    let title = composer_workflow_title_hit(&app, "tests");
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
        }) if step_id == "tests" && value == "cargo test"
    ));

    app.composer.popover = Some(ComposerPopover::WorkflowCommand {
        step_id: "tests".to_owned(),
        command_index: 0,
        value: "cargo fmt".to_owned(),
    });
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.workflow_overrides
            .get(&workflow_id)
            .and_then(|steps| steps.get("tests"))
            .and_then(|override_config| override_config.commands.as_ref())
            .unwrap()[0],
        vec!["cargo".to_owned(), "fmt".to_owned()]
    );
    let config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(
        config["workflow_overrides"][workflow_id.as_str()]["tests"]["commands"][0],
        json!(["cargo", "fmt"])
    );

    render_to_text(&mut app, 260, 30);
    let title = composer_workflow_title_hit(&app, "tests");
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
            .and_then(|steps| steps.get("tests"))
            .and_then(|override_config| override_config.commands.as_ref())
            .is_some_and(Vec::is_empty)
    );
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowTitleMenu {
            ref step_id,
            selected: 0,
        }) if step_id == "tests"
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
        Some(ComposerPopover::WorkflowAddCommand { ref step_id, .. }) if step_id == "tests"
    ));
    for ch in "cargo clippy".chars() {
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
    }
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.workflow_overrides
            .get(&workflow_id)
            .and_then(|steps| steps.get("tests"))
            .and_then(|override_config| override_config.commands.as_ref())
            .unwrap()
            .last()
            .unwrap(),
        &vec!["cargo".to_owned(), "clippy".to_owned()]
    );

    app.composer.popover = Some(ComposerPopover::WorkflowCommand {
        step_id: "tests".to_owned(),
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
fn workflow_composer_run_options_include_step_overrides_without_role_overrides() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "planner": {
                    "harness": "antigravity",
                    "model": "Gemini 4 Neon",
                    "effort": "high"
                },
                "reviewer": {
                    "harness": "antigravity",
                    "model": "Gemini 4 Neon",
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
                remembered_opencode: None,
                role_selection: None,
                follow_opencode_role: false,
                harness: Some(HarnessKind::Antigravity),
                model: Some("node-gemini".to_owned()),
                effort: Some("max".to_owned()),
                codex_service_tier: None,
                approval_policy: Some(ApprovalPolicy::Auto),
                skill: None,
                commands: None,
                automation: None,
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
            .is_some_and(|override_config| override_config.harness
                == Some(HarnessKind::Antigravity)
                && override_config.model.as_deref() == Some("node-gemini")
                && override_config.effort.as_deref() == Some("max")
                && override_config.approval_policy == Some(ApprovalPolicy::Auto))
    );
    assert!(
        options
            .harness_override_for_step("git")
            .is_some_and(|override_config| override_config.harness.is_none()
                && override_config.model.as_deref() == Some("git-commit-model")
                && override_config.effort.as_deref() == Some("high"))
    );
    assert_eq!(
        options.git_delivery().copied(),
        Some(TaskDeliveryOptions::task_branch(true))
    );
}

#[test]
fn workflow_composer_launch_snapshots_git_delivery_in_metadata_and_manifest() {
    for (saved, expected) in [
        (None, TaskDeliveryOptions::current_branch(true)),
        (
            Some(TaskDeliveryOptions::task_branch(true)),
            TaskDeliveryOptions::task_branch(true),
        ),
    ] {
        let (_temp, root) = temp_git_root();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        app.max_active_tasks = 0;
        let workflow_id = app.composer.workflow_id.clone();
        if let Some(saved) = saved {
            app.update_workflow_git_delivery(&workflow_id, |delivery| *delivery = saved);
        }
        app.composer.prompt = "deliver this change".to_owned();

        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

        let active = app.active_tasks.values().next().unwrap();
        let metadata = read_active_task_metadata(active);
        assert_eq!(metadata.git_delivery, Some(expected));
        let manifest =
            super::super::scheduler::read_tui_launch_manifest(active.task_dir.as_ref().unwrap())
                .unwrap();
        assert_eq!(
            manifest
                .workflow_options()
                .and_then(|options| options.git_delivery().copied()),
            Some(expected)
        );
    }
}
