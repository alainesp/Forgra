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
    assert!(strip_text.contains("Codex/Astra 6.3/high"));
    assert!(!strip_text.contains("Codex / Astra 6.3 / high"));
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
    assert!(!menu.contains("Effort: high"));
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
    assert!(strip_text.contains("Astra 6.3/high"));
    assert!(!strip_text.contains("Codex/Astra 6.3/high"));
    assert!(!strip_text.contains("Codex / Astra 6.3 / high"));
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
    assert!(!text.contains("Effort: high"));
    assert!(text.contains("Approval: Ask the User"));
    assert!(text.contains("Skill:"));

    app.composer.popover = Some(ComposerPopover::WorkflowTitleMenu {
        step_id: "plan".to_owned(),
        selected: 2,
    });
    let wide = render_to_text(&mut app, 260, 30);
    assert!(!wide.contains("Harness: Codex"));
    assert!(!wide.contains("Model: Astra 6.3"));
    assert!(!wide.contains("Effort: high"));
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
    assert!(!narrow.contains("Effort: high"));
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
    let mut app = test_app(root);
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    expand_workflow_collapsible_steps(&mut app);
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
    assert_eq!(states[0].nodes[step_index("plan")].detail, "Astra 6.3/high");
    assert_eq!(
        states[0].nodes[step_index("implement")].detail,
        "Astra 6.3/Multiple"
    );
    assert_eq!(
        states[0].nodes[step_index("review")].detail,
        "Astra 6.3/Multiple"
    );
    assert_eq!(states[0].nodes[step_index("git")].detail, "Astra 6.3/low");
    assert_eq!(
        states[6].nodes[step_index("plan")].detail,
        "Codex/Astra 6.3/high"
    );
    assert_eq!(
        states[6].nodes[step_index("git")].detail,
        "Codex/Astra 6.3/low"
    );
    assert_eq!(
        states[7].nodes[step_index("plan")].detail,
        "Codex / Astra 6.3 / high"
    );
    assert_eq!(
        states[12].nodes[step_index("git")].detail,
        "Codex / Astra 6.3 / low"
    );

    for (index, state) in states.iter().enumerate().skip(1) {
        let previous = &states[index - 1];
        let width = composer_workflow_preview_content_width_for_test(&graph, state);
        let previous_width = composer_workflow_preview_content_width_for_test(&graph, previous);
        assert!(
            width >= previous_width,
            "state {index}: width {width} should be at least {previous_width}"
        );
        let exact = app.composer_workflow_graph_layout_for_preview(
            &workflow_id,
            &graph,
            u16::try_from(width).unwrap(),
        );
        let best = states
            .iter()
            .rev()
            .find(|candidate| {
                composer_workflow_preview_content_width_for_test(&graph, candidate) <= width
            })
            .unwrap();
        assert_eq!(exact, *best, "exact fit for state {index}");
        if width == previous_width {
            continue;
        }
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
fn workflow_composer_disabled_replan_keeps_profile_on_cold_or_warm_render() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    expand_workflow_collapsible_steps(&mut app);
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
            assert!(node.disabled && !node.detail_segments.is_empty());
            assert!(app.workflow_effort_entries_for_step(&id, step).is_empty());
            assert!(app.workflow_model_entries_for_step(&id, step).is_empty());
        }
    }
}

#[test]
fn workflow_composer_progressive_labels_skip_disabled_review() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    expand_workflow_collapsible_steps(&mut app);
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
    assert!(strip_text.contains("Codex/Astra 6.3/high"), "{strip_text}");
    assert!(strip_text.contains("Astra 6.3/Multiple"), "{strip_text}");
    assert!(
        !strip_text.contains("Codex/Multiple/Multiple"),
        "{strip_text}"
    );
    assert!(strip_text.contains("Astra 6.3/low"), "{strip_text}");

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
    assert!(entries.contains("Effort: high"), "{entries}");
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
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    expand_workflow_collapsible_steps(&mut app);
    let workflow_id = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();

    let layout = app.composer_workflow_graph_layout(&workflow_id, &graph);
    assert!(layout.nodes[1].title.ends_with(" 7+"));
    assert_eq!(layout.nodes[1].connector_label, "✋");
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
    assert!(layout.nodes[1].title.ends_with(" 7+"));
    // Plan changing to Auto leaves the independent Replan icon Manual.
    assert_eq!(layout.nodes[1].connector_label, "✋");
    assert_eq!(layout.nodes[0].connector_label, "⚡");
    assert_eq!(layout.nodes[4].connector_label, "✋");

    let overrides = app
        .workflow_overrides
        .entry(workflow_id.clone())
        .or_default();
    overrides.entry("replan".to_owned()).or_default().automation =
        Some(StepAutomationMode::Automatic);

    let layout = app.composer_workflow_graph_layout(&workflow_id, &graph);
    assert_eq!(layout.nodes[1].connector_label, "⚡");
    assert_eq!(layout.nodes[0].connector_label, "⚡");
    assert_eq!(layout.nodes[4].connector_label, "✋");

    app.icon_mode = IconMode::Ascii;
    let ascii = app.composer_workflow_graph_layout(&workflow_id, &graph);
    assert_eq!(ascii.nodes[0].connector_label, "A");
    assert_eq!(ascii.nodes[1].connector_label, "A");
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
    assert_eq!(nerd.nodes[1].connector_label, "⚡");
    assert_eq!(nerd.nodes[4].connector_label, "✋");
}

#[test]
fn workflow_composer_replan_automation_control_without_io() {
    use crate::harness_config::RefactorMinimum::{Disabled, High};

    for icon in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
        // Replan defaults to Manual in a fresh workspace.
        let expected_icon = match icon {
            IconMode::Ascii => "M",
            IconMode::Unicode | IconMode::Nerd => "✋",
        };
        for minimum in [High, Disabled] {
            for expanded in [false, true] {
                let (_temp, root) = temp_root();
                let mut app = test_app(root);
                app.icon_mode = icon;
                app.workflow_overrides.clear();
                app.replan_expanded = expanded;
                app.forgra_config.replan.minimum_difficulty = minimum;
                app.forgra_config.refactor.minimum_difficulty = minimum;
                let id = app.composer.workflow_id.clone();
                let graph = app.workflow_graph_for_id(&id).unwrap();
                let _guard = super::super::guarded_fs::forbid_io();
                // Cold and warm renders must agree without touching disk.
                for _ in 0..2 {
                    let buffer = render_to_buffer(&mut app, 260, 30);
                    let layout = app.composer_workflow_graph_layout(&id, &graph);
                    let node = composer_workflow_node_for_step(&layout, "replan");
                    assert_eq!(node.connector_label, expected_icon);
                    assert_eq!(node.disabled, minimum == Disabled);
                    let hits =
                        composer_workflow_field_hits(&app, ComposerWorkflowField::Automation);
                    assert!(hits.iter().any(|hit| hit.step_id == "plan"));
                    if minimum == High {
                        assert_eq!(hits.len(), 7);
                        let replan = composer_workflow_field_hit(
                            &app,
                            "replan",
                            ComposerWorkflowField::Automation,
                        );
                        assert_eq!(
                            buffer_row_text(
                                &buffer,
                                replan.area.y,
                                replan.area.x,
                                replan.area.width
                            )
                            .trim_end(),
                            expected_icon
                        );
                        assert_eq!(buffer[(replan.area.x, replan.area.y)].fg, app.palette.text);
                    } else {
                        // Disabled Replan matches Refactor: the icon stays
                        // visible with its saved mode, but no hit is offered.
                        assert_eq!(hits.len(), 5);
                        assert!(hits.iter().all(|hit| hit.step_id != "replan"));
                        assert!(hits.iter().all(|hit| hit.step_id != "refactor"));
                    }
                }
            }
        }
    }
}

#[test]
fn workflow_composer_automation_hits_follow_icon_modes() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    app.palette.text = Color::Rgb(101, 102, 103);
    app.palette.muted = Color::Rgb(201, 202, 203);
    let workflow_id = app.composer.workflow_id.clone();

    for (icon_mode, plan_icon, replan_icon, tests_icon, git_icon) in [
        (IconMode::Unicode, "✋", "✋", "⚡", "⚡"),
        (IconMode::Nerd, "✋", "✋", "⚡", "⚡"),
        (IconMode::Ascii, "M", "M", "A", "A"),
    ] {
        app.icon_mode = icon_mode;
        app.workflow_overrides.clear();
        let buffer = render_to_buffer(&mut app, 260, 30);
        let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
        let layout = app.composer_workflow_graph_layout(&workflow_id, &graph);
        let hits = composer_workflow_field_hits(&app, ComposerWorkflowField::Automation);
        // One hit per connector edge plus the final Git icon.
        assert_eq!(hits.len(), layout.layout.edges.len() + 1);
        assert!(hits.iter().any(|hit| hit.step_id == "replan"));
        assert!(hits.iter().any(|hit| hit.step_id == "plan"));
        assert!(hits.iter().any(|hit| hit.step_id == "tests"));
        assert!(hits.iter().any(|hit| hit.step_id == "git"));

        let plan = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Automation);
        let replan = composer_workflow_field_hit(&app, "replan", ComposerWorkflowField::Automation);
        let tests = composer_workflow_field_hit(&app, "tests", ComposerWorkflowField::Automation);
        let git = composer_workflow_field_hit(&app, "git", ComposerWorkflowField::Automation);
        assert_eq!(
            buffer_row_text(&buffer, plan.area.y, plan.area.x, plan.area.width).trim_end(),
            plan_icon
        );
        assert_eq!(
            buffer_row_text(&buffer, replan.area.y, replan.area.x, replan.area.width).trim_end(),
            replan_icon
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
        // The Replan icon sits on its connector between the Replan and
        // Implement nodes, like every other connector icon.
        let replan_node = layout
            .layout
            .nodes
            .iter()
            .find(|node| node.step_index == 1)
            .unwrap();
        let implement_node = layout
            .layout
            .nodes
            .iter()
            .find(|node| node.step_index == 2)
            .unwrap();
        let replan_content_x = usize::from(replan.area.x.saturating_sub(preview.x))
            .saturating_add(app.composer.workflow_preview_scroll_x);
        assert!(
            replan_content_x >= replan_node.x + replan_node.width
                && replan_content_x < implement_node.x,
            "replan automation hit at content x {replan_content_x} not between \
             replan end {} and implement start {} in {icon_mode:?}",
            replan_node.x + replan_node.width,
            implement_node.x
        );
        for hit in hits {
            assert_eq!(
                buffer[(hit.area.x, hit.area.y)].fg,
                app.palette.text,
                "automation icon for {} in {icon_mode:?}",
                hit.step_id
            );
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
fn workflow_composer_replan_automation_collapsed_expanded_narrow_scrolled_without_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    app.icon_mode = IconMode::Unicode;
    let workflow_id = app.composer.workflow_id.clone();

    // Rendering stays disk-free, cold and warm, in both expansion states.
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for expanded in [false, true] {
            app.replan_expanded = expanded;
            app.composer.workflow_preview_scroll_x = 0;
            for width in [260u16, 120] {
                for _ in 0..2 {
                    let buffer = render_to_buffer(&mut app, width, 30);
                    let hits =
                        composer_workflow_field_hits(&app, ComposerWorkflowField::Automation);
                    if width == 260 {
                        assert_eq!(hits.len(), 7, "expanded={expanded}");
                    } else {
                        // Narrow previews clip off-screen hit targets.
                        assert!(hits.len() < 7, "expanded={expanded}");
                    }
                    let hit = composer_workflow_field_hit(
                        &app,
                        "replan",
                        ComposerWorkflowField::Automation,
                    );
                    assert_eq!(
                        buffer_row_text(&buffer, hit.area.y, hit.area.x, hit.area.width).trim_end(),
                        "✋",
                        "expanded={expanded} width={width}"
                    );
                    assert_eq!(buffer[(hit.area.x, hit.area.y)].fg, app.palette.text);
                }
            }

            // Horizontal scrolling still works: scrolling to the far end
            // clamps the offset and clips the Replan hit away...
            app.composer.workflow_preview_scroll_x = 10_000;
            let _ = render_to_buffer(&mut app, 120, 30);
            assert!(app.composer.workflow_preview_scroll_x > 0);
            let hits = composer_workflow_field_hits(&app, ComposerWorkflowField::Automation);
            assert!(!hits.is_empty());
            assert!(
                hits.iter().all(|hit| hit.step_id != "replan"),
                "expanded={expanded}: scrolled-off replan hit must be clipped"
            );

            // ...and scrolling back restores it.
            app.composer.workflow_preview_scroll_x = 0;
            let _ = render_to_buffer(&mut app, 120, 30);
            assert_eq!(app.composer.workflow_preview_scroll_x, 0);
            assert!(
                composer_workflow_field_hits(&app, ComposerWorkflowField::Automation)
                    .iter()
                    .any(|hit| hit.step_id == "replan"),
                "expanded={expanded}: replan hit must return after scrolling back"
            );
        }
    }

    // Clicking the narrow-screen icon toggles and persists normally in
    // both expansion states. Clicks write config, so they run outside
    // the no-I/O guard above.
    for expanded in [false, true] {
        app.workflow_overrides.clear();
        app.replan_expanded = expanded;
        app.composer.workflow_preview_scroll_x = 0;
        let _ = render_to_buffer(&mut app, 120, 30);
        let hit = composer_workflow_field_hit(&app, "replan", ComposerWorkflowField::Automation);
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ));
        assert_eq!(
            workflow_step_automation_override(&app, &workflow_id, "replan"),
            Some(StepAutomationMode::Automatic),
            "expanded={expanded}"
        );
        assert_eq!(
            app.status_message.as_deref(),
            Some("Replan set to Auto for future checks across this workspace.")
        );
    }
}

#[test]
fn workflow_composer_disabled_replan_automation_matches_refactor_and_recovers() {
    use crate::harness_config::RefactorMinimum::{Disabled, High};

    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let workflow_id = app.composer.workflow_id.clone();
    app.update_workflow_node_override(&workflow_id, "replan", |node| {
        node.automation = Some(StepAutomationMode::Automatic);
    });
    app.update_workflow_node_override(&workflow_id, "refactor", |node| {
        node.automation = Some(StepAutomationMode::Manual);
    });
    app.forgra_config.replan.minimum_difficulty = Disabled;
    app.forgra_config.refactor.minimum_difficulty = Disabled;

    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let _ = render_to_buffer(&mut app, 260, 30);
    let layout = app.composer_workflow_graph_layout(&workflow_id, &graph);
    for (step_id, label) in [("replan", "⚡"), ("refactor", "✋")] {
        let node = composer_workflow_node_for_step(&layout, step_id);
        assert!(node.disabled, "{step_id}");
        // The saved choice stays visible while interaction is disabled.
        assert_eq!(node.connector_label, label, "{step_id}");
    }
    let hits = composer_workflow_field_hits(&app, ComposerWorkflowField::Automation);
    assert_eq!(hits.len(), 5);
    assert!(hits.iter().all(|hit| hit.step_id != "replan"));
    assert!(hits.iter().all(|hit| hit.step_id != "refactor"));
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "replan"),
        Some(StepAutomationMode::Automatic)
    );
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "refactor"),
        Some(StepAutomationMode::Manual)
    );

    // Re-enabling restores interaction with both saved choices intact;
    // only an explicit click changes them.
    app.forgra_config.replan.minimum_difficulty = High;
    app.forgra_config.refactor.minimum_difficulty = High;
    render_to_text(&mut app, 260, 30);
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "replan"),
        Some(StepAutomationMode::Automatic)
    );
    for step_id in ["replan", "refactor"] {
        let hit = composer_workflow_field_hit(&app, step_id, ComposerWorkflowField::Automation);
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ));
    }
    // Replan keeps an explicit Manual; Refactor returning to its Auto
    // default clears the override.
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "replan"),
        Some(StepAutomationMode::Manual)
    );
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "refactor"),
        None
    );
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(
        value["workflow_overrides"][&workflow_id]["replan"]["automation"],
        "manual"
    );
    assert_eq!(
        value["workflow_overrides"][&workflow_id]["refactor"]["automation"],
        serde_json::Value::Null
    );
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
fn workflow_composer_plan_replan_automation_clicks_are_independent() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    let workflow_id = app.composer.workflow_id.clone();
    let live = app.live_automation.subscribe();

    fn click_automation(app: &mut TuiApp, step_id: &str) {
        render_to_text(app, 260, 30);
        let hit = composer_workflow_field_hit(app, step_id, ComposerWorkflowField::Automation);
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ));
    }

    click_automation(&mut app, "replan");
    assert_eq!(
        app.status_message.as_deref(),
        Some("Replan set to Auto for future checks across this workspace.")
    );
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "replan"),
        Some(StepAutomationMode::Automatic)
    );
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "plan"),
        None
    );
    assert_eq!(
        live.borrow()[&workflow_id]["replan"],
        StepAutomationMode::Automatic
    );
    assert_eq!(
        live.borrow()[&workflow_id]["plan"],
        StepAutomationMode::Manual
    );
    let buffer = render_to_buffer(&mut app, 260, 30);
    let replan_hit = composer_workflow_field_hit(&app, "replan", ComposerWorkflowField::Automation);
    assert_eq!(
        buffer_row_text(
            &buffer,
            replan_hit.area.y,
            replan_hit.area.x,
            replan_hit.area.width
        )
        .trim_end(),
        "⚡"
    );

    click_automation(&mut app, "plan");
    assert_eq!(
        app.status_message.as_deref(),
        Some("Plan set to Auto for future checks across this workspace.")
    );
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "plan"),
        Some(StepAutomationMode::Automatic)
    );
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "replan"),
        Some(StepAutomationMode::Automatic)
    );
    assert_eq!(
        app.workflow_options(&workflow_id)
            .step_automation_override("plan"),
        Some(StepAutomationMode::Automatic)
    );
    assert_eq!(
        app.workflow_options(&workflow_id)
            .step_automation_override("replan"),
        Some(StepAutomationMode::Automatic)
    );

    click_automation(&mut app, "replan");
    assert_eq!(
        app.status_message.as_deref(),
        Some("Replan set to Manual for future checks across this workspace.")
    );
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "replan"),
        Some(StepAutomationMode::Manual)
    );
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "plan"),
        Some(StepAutomationMode::Automatic)
    );
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(
        value["workflow_overrides"][&workflow_id]["replan"]["automation"],
        "manual"
    );
    assert_eq!(
        value["workflow_overrides"][&workflow_id]["plan"]["automation"],
        "auto"
    );

    click_automation(&mut app, "plan");
    assert_eq!(
        app.status_message.as_deref(),
        Some("Plan set to Manual for future checks across this workspace.")
    );
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "plan"),
        None
    );
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "replan"),
        Some(StepAutomationMode::Manual)
    );
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(
        value["workflow_overrides"][&workflow_id]["plan"]["automation"],
        serde_json::Value::Null
    );
    assert_eq!(
        value["workflow_overrides"][&workflow_id]["replan"]["automation"],
        "manual"
    );
}

#[test]
fn workflow_replan_automation_toggles_independently_through_programmatic_api() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let workflow_id = app.composer.workflow_id.clone();
    let live = app.live_automation.subscribe();
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let plan = graph.step("plan").unwrap().clone();
    let replan = graph.step("replan").unwrap().clone();

    assert_eq!(
        live.borrow()[&workflow_id]["plan"],
        StepAutomationMode::Manual
    );
    assert_eq!(
        live.borrow()[&workflow_id]["replan"],
        StepAutomationMode::Manual
    );
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "plan"),
        None
    );
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "replan"),
        None
    );
    assert_eq!(
        app.workflow_options(&workflow_id)
            .step_automation_override("plan"),
        None
    );
    assert_eq!(
        app.workflow_options(&workflow_id)
            .step_automation_override("replan"),
        None
    );

    app.toggle_workflow_automation(&workflow_id, &replan);
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "replan"),
        Some(StepAutomationMode::Automatic)
    );
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "plan"),
        None
    );
    assert_eq!(
        live.borrow()[&workflow_id]["replan"],
        StepAutomationMode::Automatic
    );
    assert_eq!(
        live.borrow()[&workflow_id]["plan"],
        StepAutomationMode::Manual
    );
    assert_eq!(
        app.workflow_options(&workflow_id)
            .step_automation_override("replan"),
        Some(StepAutomationMode::Automatic)
    );
    assert_eq!(
        app.workflow_options(&workflow_id)
            .step_automation_override("plan"),
        None
    );

    app.toggle_workflow_automation(&workflow_id, &plan);
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "plan"),
        Some(StepAutomationMode::Automatic)
    );
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "replan"),
        Some(StepAutomationMode::Automatic)
    );
    assert_eq!(
        live.borrow()[&workflow_id]["plan"],
        StepAutomationMode::Automatic
    );

    app.toggle_workflow_automation(&workflow_id, &replan);
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "replan"),
        Some(StepAutomationMode::Manual)
    );
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "plan"),
        Some(StepAutomationMode::Automatic)
    );
    assert_eq!(
        live.borrow()[&workflow_id]["replan"],
        StepAutomationMode::Manual
    );
    assert_eq!(
        app.workflow_options(&workflow_id)
            .step_automation_override("replan"),
        Some(StepAutomationMode::Manual)
    );

    app.toggle_workflow_automation(&workflow_id, &plan);
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "plan"),
        None
    );
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "replan"),
        Some(StepAutomationMode::Manual)
    );
    assert_eq!(
        app.workflow_options(&workflow_id)
            .step_automation_override("plan"),
        None
    );

    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(
        value["workflow_overrides"][&workflow_id]["replan"]["automation"],
        "manual"
    );
    assert_eq!(
        value["workflow_overrides"][&workflow_id]["plan"]["automation"],
        serde_json::Value::Null
    );
}

#[test]
fn replan_automation_fresh_plan_auto_first_edit_persists_manual_replan() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let workflow_id = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let plan = graph.step("plan").unwrap().clone();
    let replan = graph.step("replan").unwrap().clone();

    // Plan to Auto is the first automation edit in a fresh workspace.
    app.toggle_workflow_automation(&workflow_id, &plan);
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "plan"),
        Some(StepAutomationMode::Automatic)
    );
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "replan"),
        Some(StepAutomationMode::Manual)
    );
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(
        value["workflow_overrides"][&workflow_id]["plan"]["automation"],
        "auto"
    );
    assert_eq!(
        value["workflow_overrides"][&workflow_id]["replan"]["automation"],
        "manual"
    );
    drop(app);

    let mut app = test_app(root.clone());
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "plan"),
        Some(StepAutomationMode::Automatic)
    );
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "replan"),
        Some(StepAutomationMode::Manual)
    );
    assert_eq!(
        app.workflow_options(&workflow_id)
            .step_automation_override("replan"),
        Some(StepAutomationMode::Manual)
    );

    // Later Plan changes leave the saved Replan choice unchanged.
    app.toggle_workflow_automation(&workflow_id, &plan);
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "plan"),
        None
    );
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "replan"),
        Some(StepAutomationMode::Manual)
    );
    app.toggle_workflow_automation(&workflow_id, &replan);
    app.toggle_workflow_automation(&workflow_id, &plan);
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "replan"),
        Some(StepAutomationMode::Automatic)
    );
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "plan"),
        Some(StepAutomationMode::Automatic)
    );
    app.toggle_workflow_automation(&workflow_id, &replan);
    app.toggle_workflow_automation(&workflow_id, &plan);
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "replan"),
        Some(StepAutomationMode::Manual)
    );
    assert_eq!(
        workflow_step_automation_override(&app, &workflow_id, "plan"),
        None
    );
}

#[test]
fn replan_automation_deleted_choice_recopies_from_current_plan_on_restart() {
    let (_temp, root) = temp_root();
    let workflow_id = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
    write_tui_config(
        &root,
        &serde_json::json!({
            "icons": "ascii",
            "workflow_overrides": {"plan_implement_review": {
                "plan": {"automation": "auto"},
                "replan": {"automation": "manual"}
            }}
        })
        .to_string(),
    );
    let app = test_app(root.clone());
    drop(app);

    // Remove only the saved Replan automation; the next owner copies the
    // current Plan choice (Auto) instead of reviving the deleted Manual.
    write_tui_config(
        &root,
        &serde_json::json!({
            "icons": "ascii",
            "workflow_overrides": {"plan_implement_review": {
                "plan": {"automation": "auto"}
            }}
        })
        .to_string(),
    );
    let app = test_app(root.clone());
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(value["icons"], "ascii");
    assert_eq!(
        value["workflow_overrides"][workflow_id]["replan"]["automation"],
        "auto"
    );
    assert_eq!(
        workflow_step_automation_override(&app, workflow_id, "replan"),
        Some(StepAutomationMode::Automatic)
    );
}

#[test]
fn replan_automation_survives_minimum_difficulty_disable_and_plan_edits() {
    use crate::harness_config::RefactorMinimum;

    let (_temp, root) = temp_root();
    let workflow_id = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
    write_tui_config(
        &root,
        &serde_json::json!({
            "workflow_overrides": {"plan_implement_review": {
                "replan": {"automation": "auto", "model": "gpt-5.4"}
            }}
        })
        .to_string(),
    );
    let app = test_app(root.clone());
    crate::harness_config::update_replan_minimum(&app.state_dir, RefactorMinimum::Disabled)
        .unwrap();
    drop(app);

    let mut app = test_app(root.clone());
    let node = app.workflow_node_override(workflow_id, "replan").unwrap();
    assert_eq!(node.automation, Some(StepAutomationMode::Automatic));
    assert_eq!(node.model.as_deref(), Some("gpt-5.4"));
    let graph = app.workflow_graph_for_id(workflow_id).unwrap();
    let plan = graph.step("plan").unwrap().clone();
    app.toggle_workflow_automation(workflow_id, &plan);
    assert_eq!(
        workflow_step_automation_override(&app, workflow_id, "replan"),
        Some(StepAutomationMode::Automatic)
    );
    crate::harness_config::update_replan_minimum(&app.state_dir, RefactorMinimum::Low).unwrap();
    drop(app);

    let app = test_app(root.clone());
    let node = app.workflow_node_override(workflow_id, "replan").unwrap();
    assert_eq!(node.automation, Some(StepAutomationMode::Automatic));
    assert_eq!(node.model.as_deref(), Some("gpt-5.4"));
    assert_eq!(
        crate::harness_config::load_validated_forgra_config(&root)
            .unwrap()
            .replan
            .minimum_difficulty,
        RefactorMinimum::Low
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
            selected_entry: Some(2),
        }) if step_id == "plan" && value == "high"
    ));
    let picker = render_to_text(&mut app, 260, 24);
    assert!(picker.contains("high"));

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
            selected_entry: Some(1),
        }) if step_id == "git" && value == "gpt-6.3-astra"
    ));
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    assert_eq!(
        app.workflow_model_entries_for_step(&workflow_id, graph.step("git").unwrap())
            .iter()
            .map(|entry| entry.value.as_str())
            .collect::<Vec<_>>(),
        ["gpt-6.2-sol", "gpt-6.3-astra", "gpt-6-luna"]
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
            selected_entry: Some(0),
        }) if step_id == "git" && value == "low"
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
            "medium",
        ),
        (model_picker(Some(2)), Some("limited"), None, "medium"),
        (model_picker(None), None, None, "medium"),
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
    assert_eq!(
        (options.model, options.effort),
        (Some("Gemini Neon".to_owned()), Some("XHigh".to_owned()))
    );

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
        "XHigh"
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
        "XHigh"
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
    assert!(!text.contains("Effort: high"));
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
        .workflow_skill_entries("implement")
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
    assert!(entries.contains("Model: Astra 6.3"), "{entries}");
    assert!(entries.contains("Effort: low"), "{entries}");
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

fn open_minimum(app: &mut TuiApp, step: &str) {
    render_to_text(app, 300, 32);
    let hit = composer_workflow_field_hit(app, step, ComposerWorkflowField::Difficulty);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::Difficulty(_))
    ));
}

#[test]
fn difficulty_composer_focus_tracks_resize_and_clipped_clicks() {
    use crate::harness_config::RefactorMinimum::Disabled;
    let (_temp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Implement;
    app.forgra_config.refactor.minimum_difficulty = Disabled;
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
            .unwrap()
    };
    let click = |app: &mut TuiApp, x, y| {
        app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y))
    };
    let _guard = super::super::guarded_fs::forbid_io();
    render_to_text(&mut app, 300, 30);
    key(&mut app, KeyCode::Tab);
    assert_eq!(app.composer.focus, ComposerFocus::RefactorDifficulty);
    let field = ComposerWorkflowField::Difficulty;
    for width in [300, 48, 36] {
        let buffer = render_to_buffer(&mut app, width, 30);
        let hit = composer_workflow_field_hit(&app, "refactor", field).area;
        assert_eq!(hit.width, 10);
        assert!(buffer_area_text(&buffer, hit).ends_with(" Disabled"));
        assert!(
            !buffer[(hit.x - 1, hit.y)]
                .modifier
                .contains(Modifier::UNDERLINED)
        );
        for x in hit.x..hit.right() {
            assert!(buffer[(x, hit.y)].modifier.contains(Modifier::UNDERLINED));
        }
    }
    key(&mut app, KeyCode::Enter);
    assert!(render_to_text(&mut app, 48, 30).contains("> Disabled"));
    let narrow = render_to_buffer(&mut app, 14, 30);
    for (option_index, label) in ["1+ (all)", "4+", "7+", "9+"].into_iter().enumerate() {
        let row = popover_hit(
            &app,
            |kind| matches!(kind, PopoverHitKind::ComposerWorkflowDifficulty(i) if *i == option_index),
        );
        let row_text = buffer_area_text(&narrow, row.area);
        assert!(row_text.contains(label), "{row_text:?}");
    }
    key(&mut app, KeyCode::Char('r'));
    app.handle_paste("ignored").unwrap();
    key(&mut app, KeyCode::Up);
    assert!(render_to_text(&mut app, 48, 30).contains("> 9+"));
    key(&mut app, KeyCode::Esc);
    assert!(app.composer.prompt.is_empty());
    assert_eq!(app.forgra_config.refactor.minimum_difficulty, Disabled);

    // Scroll until only the last letter is visible, then click it.
    let preview = app.layout.composer_workflow_preview_area.unwrap();
    let hit = composer_workflow_field_hit(&app, "refactor", field).area;
    let last_column =
        app.composer.workflow_preview_scroll_x + usize::from(hit.right() - preview.x) - 1;
    app.scroll_composer_workflow_preview(1);
    app.composer.workflow_preview_scroll_x = last_column;
    let buffer = render_to_buffer(&mut app, 48, 30);
    let clipped = composer_workflow_field_hit(&app, "refactor", field).area;
    assert_eq!(clipped, Rect::new(preview.x, hit.y, 1, 1));
    assert_eq!(buffer_area_text(&buffer, clipped), "d");
    click(&mut app, clipped.x, clipped.y);
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::Difficulty(_))
    ));
    key(&mut app, KeyCode::Esc);

    render_to_text(&mut app, 300, 30);
    let name = composer_workflow_title_hit(&app, "replan").area;
    click(&mut app, name.right(), name.y);
    assert!(app.composer.popover.is_none());
    click(&mut app, name.right() - 1, name.y);
    assert!(
        matches!(app.composer.popover, Some(ComposerPopover::WorkflowTitleMenu { ref step_id, .. }) if step_id == "replan")
    );
}

fn assert_no_replan_hits(app: &TuiApp) {
    assert!(
        app.layout
            .composer_workflow_field_hits
            .iter()
            .all(|hit| hit.step_id != "replan")
    );
    assert!(
        app.layout
            .composer_workflow_title_hits
            .iter()
            .all(|hit| hit.step_id != "replan")
    );
    assert!(
        app.layout
            .composer_workflow_collapse_hits
            .iter()
            .all(|hit| hit.step_id != "replan")
    );
}

#[test]
fn difficulty_composer_columns_disabled_and_cancel() {
    use crate::harness_config::RefactorMinimum::*;
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root);
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    expand_workflow_collapsible_steps(&mut app);
    app.composer.set_prompt("draft".into());
    app.composer.cursor = 2;
    let image = ComposerImageAttachment {
        name: "example.png".into(),
        width: 1,
        height: 1,
        size_bytes: 1,
        png_bytes: vec![1],
    };
    app.composer.image_attachments.push(image.clone());
    app.composer.focus = ComposerFocus::Target;
    let _guard = super::super::guarded_fs::forbid_io();
    for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
        app.icon_mode = mode;
        for (index, value) in [Low, Medium, High, XHigh, Disabled].into_iter().enumerate() {
            app.forgra_config.replan.minimum_difficulty = value;
            app.forgra_config.refactor.minimum_difficulty = value;
            let buffer = render_to_buffer(&mut app, 300, 32);
            let preview = app.layout.composer_workflow_preview_area.unwrap();
            assert_eq!(preview.height, 4);
            let strip = buffer_area_text(&buffer, preview);
            assert!(!strip.contains("Follows Plan"));
            if mode == IconMode::Ascii {
                assert!(strip.is_ascii(), "{strip}");
            }
            for step in ["replan", "refactor"] {
                if step == "replan" && value == Disabled {
                    assert!(!strip.contains("REPLAN"), "{strip}");
                    assert_no_replan_hits(&app);
                    continue;
                }
                let hit =
                    composer_workflow_field_hit(&app, step, ComposerWorkflowField::Difficulty).area;
                let icon = activity_icon(ActivityRailItem::Settings, mode)
                    .chars()
                    .next()
                    .unwrap();
                let expected = format!("{icon} {}", value.threshold());
                assert_eq!(usize::from(hit.width), crate::tui::display_width(&expected));
                assert_eq!(buffer_area_text(&buffer, hit), expected);
                assert!(strip.contains(&format!("{} {expected}", step.to_uppercase())));
                if value == Disabled {
                    assert!(
                        app.layout
                            .composer_workflow_field_hits
                            .iter()
                            .all(|h| h.step_id != step
                                || h.field == ComposerWorkflowField::Difficulty)
                    );
                    assert!(
                        !app.layout
                            .composer_workflow_title_hits
                            .iter()
                            .any(|h| h.step_id == step)
                    );
                } else {
                    let name = composer_workflow_title_hit(&app, step).area;
                    assert_eq!(name.right() + 1, hit.x);
                    assert_eq!(name.width as usize, step.len());
                }
                app.handle_mouse_event(mouse(
                    MouseEventKind::Down(MouseButton::Left),
                    hit.right() - 1,
                    hit.y,
                ));
                let buffer = render_to_buffer(&mut app, 300, 32);
                let text = buffer_to_text(&buffer);
                assert!(text.contains(&format!("Minimum {step} difficulty")));
                let selected = popover_hit(
                    &app,
                    |kind| matches!(kind, PopoverHitKind::ComposerWorkflowDifficulty(i) if *i == index),
                );
                assert!(buffer_area_text(&buffer, selected.area).starts_with("> "));
                let labels = ["1+ (all)", "4+", "7+", "9+", "Disabled"];
                for (option_index, label) in labels.into_iter().enumerate() {
                    assert!(text.contains(label));
                    let row = popover_hit(&app, |kind| {
                        matches!(
                            kind,
                            PopoverHitKind::ComposerWorkflowDifficulty(i) if *i == option_index
                        )
                    });
                    let row_text = buffer_area_text(&buffer, row.area);
                    let marker = if option_index == index { "> " } else { "  " };
                    assert_eq!(row_text.trim_end(), format!("{marker}{label}"));
                }
                app.handle_composer_paste("ignored");
                app.handle_composer_popover_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
                render_to_text(&mut app, 60, 12);
                app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
                assert_eq!(app.composer.focus, ComposerFocus::Target);
                assert_eq!(app.composer.prompt, "draft");
                assert_eq!(app.composer.cursor, 2);
                assert_eq!(app.composer.image_attachments, std::slice::from_ref(&image));
                render_to_text(&mut app, 300, 32);
            }
        }
    }
}

#[tokio::test]
async fn difficulty_composer_nested_owner_validation_retry() {
    use crate::harness_config::{RefactorMinimum::*, config_path};
    let (_temp, root) = temp_git_root();
    let nested = root.join("nested");
    let sub = nested.join("src");
    fs::create_dir_all(&sub).unwrap();
    init_git_repo(&nested);
    let initial =
        r#"{"replan":{"minimum_difficulty":"high"},"refactor":{"minimum_difficulty":"medium"}}"#;
    write_forgra_config(&nested, initial);
    let catalog = serde_json::from_value(json!({"harnesses":{"codex":{"models":[
        {"value":"target-model","efforts":["medium"]}
    ]}}}))
    .unwrap();
    crate::harness_catalog::save_tui_model_catalog(&nested, &catalog).unwrap();
    let mut app = test_app(root.clone());
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    app.explorer.replace_rows(vec![ExplorerRow {
        name: "src".into(),
        path: sub.clone(),
        depth: 0,
        is_dir: true,
        expanded: false,
    }]);
    app.set_target_from_selected_explorer();
    let path = config_path(&nested);
    let original_catalog = app
        .workflow_target_settings_cache
        .as_ref()
        .unwrap()
        .catalog
        .clone();
    let (tx, mut rx) = mpsc::unbounded_channel();
    assert!(app.start_project_refresh_worker_if_needed(&tx, Instant::now()));
    let stale = rx.recv().await.unwrap();
    {
        let _guard = super::super::guarded_fs::forbid_io();
        open_minimum(&mut app, "refactor");
        let buffer = render_to_buffer(&mut app, 160, 30);
        let (x, y) = text_position(&buffer, "Saves to nested for new tasks").unwrap();
        assert!(buffer_to_text(&buffer).contains("> 4+"));
        app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
        assert!(app.composer.popover.is_some());
    }
    let lock = TuiOwnerLock::acquire(&nested, &sub).owner.unwrap();
    app.confirm_difficulty(4);
    let error = render_to_text(&mut app, 160, 30);
    assert!(error.contains("Another TUI owns the target workspace"));
    assert!(error.contains("> Disabled"));
    assert!(app.owns_workspace());
    assert_eq!(fs::read_to_string(&path).unwrap(), initial);
    drop(lock);
    for invalid in [
        "{",
        r#"{"refactor":1}"#,
        r#"{"refactor":["low"]}"#,
        r#"{"refactor":{"minimum_difficulty":"bad"}}"#,
        r#"{"queue":{"tests":[[]]}}"#,
    ] {
        fs::write(&path, invalid).unwrap();
        app.confirm_difficulty(4);
        assert!(app.composer.popover.is_some());
        assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
        assert_eq!(
            app.workflow_target_settings_cache
                .as_ref()
                .unwrap()
                .config
                .refactor
                .minimum_difficulty,
            Medium
        );
        assert!(TuiOwnerLock::acquire(&nested, &sub).owner.is_some());
    }
    let valid = r#"{"queue":{"tests":[["cargo","test"]]}}"#;
    fs::write(&path, valid).unwrap();
    {
        let _fault = crate::artifacts::set_before_persist_fault_hook(|path| {
            if path.ends_with("config.json") {
                anyhow::bail!("injected failure");
            }
            Ok(())
        });
        app.confirm_difficulty(4);
        assert_eq!(fs::read_to_string(&path).unwrap(), valid);
        assert!(app.composer.popover.is_some());
    }
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.composer.popover.is_none());
    assert!(TuiOwnerLock::acquire(&nested, &sub).owner.is_some());
    assert!(
        fs::read_to_string(nested.join(".git/info/exclude"))
            .unwrap()
            .lines()
            .any(|line| line == ".forgra/")
    );
    assert!(!nested.join(".gitignore").exists());
    assert_eq!(
        app.workflow_target_settings_cache
            .as_ref()
            .unwrap()
            .config
            .refactor
            .minimum_difficulty,
        Disabled
    );
    assert_eq!(app.forgra_config.refactor.minimum_difficulty, High);
    let saved = crate::harness_config::load_validated_forgra_config(&nested).unwrap();
    assert_eq!(saved.refactor.minimum_difficulty, Disabled);
    assert_eq!(saved.queue.tests[0][1], "test");
    assert!(!config_path(&sub).exists());
    open_minimum(&mut app, "replan");
    app.confirm_difficulty(0);
    assert!(app.composer.popover.is_none());
    app.handle_tui_message(stale);
    let cached = app.workflow_target_settings_cache.as_ref().unwrap();
    assert_eq!(cached.catalog, original_catalog);
    assert_eq!(cached.config.replan.minimum_difficulty, Low);
    assert_eq!(cached.config.refactor.minimum_difficulty, Disabled);
    assert_eq!(app.forgra_config.replan.minimum_difficulty, High);
    write_forgra_config(&nested, "{");
    app.refresh_project_state();
    assert_eq!(
        app.workflow_target_settings_cache
            .as_ref()
            .unwrap()
            .config
            .refactor
            .minimum_difficulty,
        Disabled
    );
    fs::write(&path, valid).unwrap();
    open_minimum(&mut app, "refactor");
    let cache = app.workflow_target_settings_cache.take();
    app.confirm_difficulty(1);
    assert!(app.composer.popover.is_some());
    app.workflow_target_settings_cache = cache;
    app.target_input = root.to_string();
    app.confirm_difficulty(1);
    assert!(app.composer.popover.is_some());
    app.target_input = sub.to_string();
    fs::remove_dir(&sub).unwrap();
    app.confirm_difficulty(1);
    assert!(app.composer.popover.is_some());
    assert_eq!(fs::read_to_string(&path).unwrap(), valid);
    fs::create_dir(&sub).unwrap();
    init_git_repo(&sub);
    app.confirm_difficulty(1);
    assert!(render_to_text(&mut app, 160, 30).contains("Git repository changed"));
    assert!(!config_path(&sub).exists());
    assert_eq!(fs::read_to_string(&path).unwrap(), valid);
}

#[test]
fn difficulty_composer_managed_worktree_shares_owner() {
    let (_temp, root) = temp_git_root();
    let tree = GitRepo::require(&root)
        .unwrap()
        .acquire_pooled_worktree(uuid::Uuid::new_v4(), "implement")
        .unwrap();
    write_forgra_config(&tree, r#"{"replan":{"minimum_difficulty":"high"}}"#);
    let mut app = test_app(tree.clone());
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    assert_eq!(app.state_dir, root);
    open_minimum(&mut app, "replan");
    app.confirm_difficulty(0);
    assert!(app.composer.popover.is_none());
    let saved: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(crate::harness_config::config_path(&tree)).unwrap(),
    )
    .unwrap();
    assert_eq!(saved, json!({"replan":{"minimum_difficulty":"low"}}));
}

#[tokio::test]
async fn difficulty_composer_refresh_and_task_snapshots() {
    use crate::harness_config::RefactorMinimum::*;
    let (_temp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    let launch = |app: &mut TuiApp| {
        app.composer.set_prompt("snapshot".into());
        app.composer.focus = ComposerFocus::Prompt;
        app.focus_pane = FocusPane::Composer;
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
    };
    // The subtask threshold is configured through the project writer; the
    // queued launch preparation resolves it from the target repository.
    crate::harness_config::update_subtasks_minimum(&root, Low).unwrap();
    crate::harness_config::update_replan_minimum(&root, High).unwrap();
    app.forgra_config.replan.minimum_difficulty = High;
    launch(&mut app);
    let first = *app.active_tasks.keys().next().unwrap();
    let (refresh, mut rx) = mpsc::unbounded_channel();
    assert!(app.start_project_refresh_worker_if_needed(&refresh, Instant::now()));
    let stale = rx.recv().await.unwrap();
    open_minimum(&mut app, "replan");
    app.confirm_difficulty(1);
    open_minimum(&mut app, "refactor");
    app.confirm_difficulty(4);
    app.handle_tui_message(stale);
    assert_eq!(app.forgra_config.replan.minimum_difficulty, Medium);
    assert_eq!(app.forgra_config.refactor.minimum_difficulty, Disabled);
    crate::harness_config::update_subtasks_minimum(&root, XHigh).unwrap();
    launch(&mut app);
    assert_eq!(app.active_tasks.len(), 2);
    // Later preference changes never rewrite already-prepared launches.
    crate::harness_config::update_subtasks_minimum(&root, Disabled).unwrap();
    for (id, task) in &app.active_tasks {
        let options = read_active_task_metadata(task).runtime_options.unwrap();
        let expected = if *id == first {
            (High, High, Low)
        } else {
            (Medium, Disabled, XHigh)
        };
        assert_eq!(
            (
                options.replan_minimum,
                options.refactor_minimum,
                options.subtasks_minimum
            ),
            expected
        );
        let manifest =
            super::super::scheduler::read_tui_launch_manifest(task.task_dir.as_ref().unwrap())
                .unwrap();
        assert_eq!(
            manifest.workflow_options().unwrap().subtasks_minimum,
            expected.2
        );
    }
    write_forgra_config(&root, "{");
    app.refresh_project_state();
    assert_eq!(app.forgra_config.replan.minimum_difficulty, Medium);
}

#[test]
fn difficulty_composer_unresolved_target_cannot_write_preview_defaults() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    let path = crate::harness_config::config_path(&root);
    let original = fs::read(&path).ok();
    {
        let _guard = super::super::guarded_fs::forbid_io();
        open_minimum(&mut app, "replan");
        let buffer = render_to_buffer(&mut app, 160, 30);
        let (x, y) = text_position(&buffer, "Git target settings unavailable").unwrap();
        app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
        assert!(app.composer.popover.is_some());
    }
    app.confirm_difficulty(0);
    let text = render_to_text(&mut app, 160, 30);
    assert!(text.contains("Git target unavailable"));
    assert!(text.contains("> 1+ (all)"));
    assert_eq!(fs::read(&path).ok(), original);
}

#[test]
fn difficulty_composer_short_picker_mouse_and_passive_owner() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root.clone());
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    let mut passive = test_app(root.clone());
    passive.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    open_minimum(&mut passive, "replan");
    passive.confirm_difficulty(4);
    assert!(render_to_text(&mut passive, 180, 30).contains("Passive TUI"));
    app.composer.focus = ComposerFocus::Mode;
    open_minimum(&mut app, "replan");
    app.handle_composer_popover_key(KeyEvent::new_with_kind(
        KeyCode::Enter,
        KeyModifiers::NONE,
        KeyEventKind::Release,
    ));
    assert!(app.composer.popover.is_some());
    render_to_text(&mut app, 180, 30);
    let body = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowDifficultyBody)
    })
    .area;
    let click = |app: &mut TuiApp, x, y| {
        app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y))
    };
    click(&mut app, body.x, body.y);
    assert!(app.composer.popover.is_some());
    app.tree.hit = Some(Rect::new(0, 0, 1, 1));
    click(&mut app, 0, 0);
    assert!(!app.tree.open);
    assert!(app.composer.popover.is_none());
    assert_eq!(app.composer.focus, ComposerFocus::Mode);
    open_minimum(&mut app, "replan");
    for _ in 0..2 {
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    }
    let mut terminal = Terminal::new(TestBackend::new(35, 5)).unwrap();
    app.layout.popover_hits.clear();
    terminal
        .draw(|frame| app.render_composer_popover(frame, frame.area()))
        .unwrap();
    let last = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowDifficulty(4))
    })
    .area;
    assert_eq!(last.y, 3);
    let buffer = terminal.backend().buffer().clone();
    for (option_index, marker, label) in [(2, "  ", "7+"), (3, "  ", "9+"), (4, "> ", "Disabled")] {
        let row = popover_hit(&app, |kind| {
            matches!(kind, PopoverHitKind::ComposerWorkflowDifficulty(i) if *i == option_index)
        })
        .area;
        let row_text = buffer_area_text(&buffer, row);
        assert_eq!(row_text.trim_end(), format!("{marker}{label}"));
    }
    click(&mut app, last.x, last.y);
    assert!(app.composer.popover.is_none());
    assert_eq!(
        app.forgra_config.replan.minimum_difficulty,
        crate::harness_config::RefactorMinimum::Disabled
    );
}

#[test]
fn difficulty_composer_disabled_profiles_restore_overrides_and_block_stale_editor() {
    use crate::harness_config::RefactorMinimum::*;
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root);
    app.forgra_config.replan.minimum_difficulty = High;
    app.forgra_config.refactor.minimum_difficulty = High;
    expand_workflow_collapsible_steps(&mut app);
    app.palette.muted = Color::Rgb(121, 122, 123);
    let workflow = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow).unwrap();
    for step in ["replan", "refactor"] {
        app.update_workflow_node_override(&workflow, step, |node| {
            node.harness = Some(HarnessKind::Codex);
            node.model = Some("custom-model".into());
            node.effort = Some("medium".into());
            node.automation = Some(StepAutomationMode::Manual);
        });
    }
    let overrides = app.workflow_overrides.clone();
    let enabled = app.composer_workflow_graph_layout(&workflow, &graph);
    for step in ["replan", "refactor"] {
        render_to_text(&mut app, 300, 32);
        let hit = composer_workflow_field_hit(&app, step, ComposerWorkflowField::Model).area;
        app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), hit.x, hit.y));
        assert!(matches!(
            app.composer.popover,
            Some(ComposerPopover::WorkflowModel { .. })
        ));
        if step == "replan" {
            app.forgra_config.replan.minimum_difficulty = Disabled;
        } else {
            app.forgra_config.refactor.minimum_difficulty = Disabled;
        }
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.composer.popover = None;
        assert_eq!(app.workflow_overrides, overrides);
        // A refresh can also disable the step while its skill picker is open.
        app.composer.popover = Some(ComposerPopover::WorkflowSkill {
            step_id: step.into(),
            selected: 1,
        });
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.workflow_overrides, overrides);
        app.composer.popover = None;
        let layout = app.composer_workflow_graph_layout(&workflow, &graph);
        for (old, node) in enabled.nodes.iter().zip(&layout.nodes) {
            assert_eq!(old.detail, node.detail);
            assert_eq!(node.disabled, node.step_id == step);
        }
        let buffer = render_to_buffer(&mut app, 300, 32);
        if step == "replan" {
            // Disabled Replan is omitted from the diagram entirely.
            let visual = composer_workflow_node_for_step(&layout, "replan");
            assert!(visual.hidden() && visual.disabled);
            assert!(
                layout
                    .layout
                    .nodes
                    .iter()
                    .all(|node| graph.steps()[node.step_index].id != "replan")
            );
            assert!(
                !composer_workflow_preview_strip_text(&app, &buffer_to_text(&buffer))
                    .contains("REPLAN")
            );
            assert_no_replan_hits(&app);
        } else {
            let control =
                composer_workflow_field_hit(&app, step, ComposerWorkflowField::Difficulty).area;
            assert_eq!(buffer_area_text(&buffer, hit), "custom-model");
            assert_eq!(buffer[(control.x, control.y)].fg, app.palette.muted);
            assert_eq!(buffer[(hit.x, hit.y)].fg, app.palette.muted);
            assert!(
                app.layout.composer_workflow_field_hits.iter().all(
                    |hit| hit.step_id != step || hit.field == ComposerWorkflowField::Difficulty
                )
            );
        }
        app.forgra_config.replan.minimum_difficulty = High;
        app.forgra_config.refactor.minimum_difficulty = High;
        assert_eq!(
            enabled,
            app.composer_workflow_graph_layout(&workflow, &graph)
        );
    }
    click_live_icon(&mut app, "refactor");
    assert_eq!(
        workflow_step_automation_override(&app, &workflow, "refactor"),
        None
    );
    assert_eq!(
        workflow_step_automation_override(&app, &workflow, "replan"),
        Some(StepAutomationMode::Manual)
    );
}

fn workflow_collapse_glyph(collapsed: bool, mode: IconMode) -> &'static str {
    match (collapsed, mode) {
        (true, IconMode::Ascii) => ">",
        (false, IconMode::Ascii) => "v",
        (true, IconMode::Unicode | IconMode::Nerd) => "▸",
        (false, IconMode::Unicode | IconMode::Nerd) => "▾",
    }
}

fn click_workflow_collapse_hit(app: &mut TuiApp, step_id: &str, cell_offset: u16) -> Rect {
    let hit = app
        .layout
        .composer_workflow_collapse_hits
        .iter()
        .find(|hit| hit.step_id == step_id)
        .cloned()
        .expect("composer workflow collapse hit")
        .area;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.x.saturating_add(cell_offset),
        hit.y,
    ));
    hit
}

#[test]
fn workflow_composer_collapse_defaults_states_independent_toggling_and_restart_without_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    assert!(!app.replan_expanded);
    assert!(!app.refactor_expanded);
    let workflow = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow).unwrap();
    let step_index = |step_id: &str| {
        graph
            .steps()
            .iter()
            .position(|step| step.id == step_id)
            .unwrap()
    };
    let replan_index = step_index("replan");
    let refactor_index = step_index("refactor");
    let difficulty = format!(
        "{} 7+",
        activity_icon(ActivityRailItem::Settings, app.icon_mode).trim_end_matches('\u{fe0e}')
    );
    let mut collapsed_width = 0;
    let mut expanded_width = 0;
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for (replan_expanded, refactor_expanded) in
            [(false, false), (true, false), (false, true), (true, true)]
        {
            app.replan_expanded = replan_expanded;
            app.refactor_expanded = refactor_expanded;
            let resolver = app.composer_workflow_layout_resolver(&workflow, &graph);
            let densities = vec![ComposerWorkflowLabelDensity::Minimal; graph.steps().len()];
            let layout = resolver.layout(&graph, &densities);
            for (index, expanded) in [
                (replan_index, replan_expanded),
                (refactor_index, refactor_expanded),
            ] {
                let node = &layout.nodes[index];
                let step = &graph.steps()[index];
                assert!(node.collapsible);
                assert_eq!(node.collapsed, !expanded);
                assert_eq!(node.difficulty_row, if expanded { 1 } else { 2 });
                assert!(!node.disabled);
                assert!(node.difficulty.is_some());
                let expected_title = step.id.to_uppercase();
                if expanded {
                    assert_eq!(node.title, format!("{expected_title} {difficulty}"));
                    assert_ne!(node.detail, difficulty);
                    assert!(!node.detail_segments.is_empty());
                } else {
                    assert_eq!(node.title, expected_title);
                    assert_eq!(node.detail, difficulty);
                    assert!(node.detail_segments.is_empty());
                }
                assert_eq!(resolver.eligible_step_indices().contains(&index), expanded);
            }
            assert_eq!(layout.layout.nodes.len(), graph.steps().len());
            assert!(layout.layout.height <= COMPOSER_WORKFLOW_PREVIEW_ROWS as usize);
            assert!(layout.layout.nodes.iter().all(|node| node.height == 4));
            if !replan_expanded && !refactor_expanded {
                collapsed_width = composer_workflow_preview_content_width_for_test(&graph, &layout);
            }
            if replan_expanded && refactor_expanded {
                expanded_width = composer_workflow_preview_content_width_for_test(&graph, &layout);
            }
            for _ in 0..2 {
                let buffer = render_to_buffer(&mut app, 300, 30);
                for (step_id, expanded) in
                    [("replan", replan_expanded), ("refactor", refactor_expanded)]
                {
                    let hit = app
                        .layout
                        .composer_workflow_collapse_hits
                        .iter()
                        .find(|hit| hit.step_id == step_id)
                        .cloned()
                        .expect("collapsed step hit");
                    assert_eq!(hit.area.width, 3);
                    assert_eq!(
                        buffer_area_text(&buffer, hit.area),
                        format!(" {} ", workflow_collapse_glyph(!expanded, app.icon_mode))
                    );
                }
            }
        }
    }
    assert!(collapsed_width > 0);
    assert!(expanded_width > collapsed_width);

    app.replan_expanded = false;
    app.refactor_expanded = false;
    app.composer.workflow_preview_reveal_step = None;
    assert!(app.set_workflow_step_expanded(&workflow, "replan", true));
    assert!(app.replan_expanded && !app.refactor_expanded);
    assert!(app.toggle_workflow_step_expanded(&workflow, "refactor"));
    assert!(app.replan_expanded && app.refactor_expanded);
    assert!(app.toggle_workflow_step_expanded(&workflow, "replan"));
    assert!(!app.replan_expanded && app.refactor_expanded);
    assert!(!app.set_workflow_step_expanded(&workflow, "replan", false));
    assert!(app.set_workflow_step_expanded(&workflow, "replan", true));
    assert!(app.replan_expanded && app.refactor_expanded);

    render_to_text(&mut app, 300, 30);
    app.composer.workflow_id = "ask".to_owned();
    render_to_text(&mut app, 300, 30);
    assert!(app.replan_expanded && app.refactor_expanded);
    app.composer.workflow_id = workflow.clone();
    app.set_shared_composer_expanded(false);
    app.set_shared_composer_expanded(true);
    render_to_text(&mut app, 300, 30);
    let layout = app.composer_workflow_graph_layout(&workflow, &graph);
    assert!(!layout.nodes[replan_index].collapsed);
    assert!(!layout.nodes[refactor_index].collapsed);
    drop(app);

    let restarted = test_app(root);
    assert!(!restarted.replan_expanded);
    assert!(!restarted.refactor_expanded);
    let restarted_layout = restarted.composer_workflow_graph_layout(&workflow, &graph);
    assert!(restarted_layout.nodes[replan_index].collapsed);
    assert!(restarted_layout.nodes[refactor_index].collapsed);
}

#[test]
fn workflow_composer_collapse_mouse_padding_preserves_focus_draft_cursor_selection() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    let workflow = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow).unwrap();
    let selection = ComposerTextSelection {
        anchor: 2,
        focus: 7,
        dragging: false,
    };
    app.composer.set_prompt("keep this draft".to_owned());
    app.composer.cursor = 5;
    app.composer.selection = Some(selection);
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Implement;
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 300, 30);
    let replan_hit = app
        .layout
        .composer_workflow_collapse_hits
        .iter()
        .find(|hit| hit.step_id == "replan")
        .cloned()
        .unwrap();
    assert_eq!(
        buffer_area_text(&buffer, replan_hit.area),
        format!(" {} ", workflow_collapse_glyph(true, app.icon_mode))
    );
    let replan_hit = click_workflow_collapse_hit(&mut app, "replan", 1);
    assert!(app.replan_expanded);
    assert!(!app.refactor_expanded);
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Implement);
    assert_eq!(app.composer.prompt, "keep this draft");
    assert_eq!(app.composer.cursor, 5);
    assert_eq!(app.composer.selection, Some(selection));
    let buffer = render_to_buffer(&mut app, 300, 30);
    let replan_expanded_hit = app
        .layout
        .composer_workflow_collapse_hits
        .iter()
        .find(|hit| hit.step_id == "replan")
        .cloned()
        .unwrap();
    assert_eq!(replan_expanded_hit.area.y, replan_hit.y);
    assert_eq!(
        buffer_area_text(&buffer, replan_expanded_hit.area),
        format!(" {} ", workflow_collapse_glyph(false, app.icon_mode))
    );
    let layout = app.composer_workflow_graph_layout(&workflow, &graph);
    assert!(!layout.nodes[1].collapsed);
    assert!(layout.nodes[3].collapsed);

    click_workflow_collapse_hit(&mut app, "replan", 0);
    assert!(!app.replan_expanded);
    assert_eq!(app.composer.focus, ComposerFocus::Implement);
    assert_eq!(app.composer.selection, Some(selection));
    let _ = render_to_buffer(&mut app, 300, 30);

    click_workflow_collapse_hit(&mut app, "replan", 2);
    assert!(app.replan_expanded);
    assert_eq!(app.composer.prompt, "keep this draft");
    assert_eq!(app.composer.cursor, 5);
    assert_eq!(app.composer.selection, Some(selection));

    app.focus_pane = FocusPane::Main;
    app.composer.focus = ComposerFocus::Prompt;
    let _ = render_to_buffer(&mut app, 300, 30);
    click_workflow_collapse_hit(&mut app, "refactor", 1);
    assert!(app.replan_expanded && app.refactor_expanded);
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    assert_eq!(app.composer.prompt, "keep this draft");
    assert_eq!(app.composer.cursor, 5);
    assert_eq!(app.composer.selection, Some(selection));
}

#[test]
fn difficulty_composer_collapse_keyboard_left_right_enter_and_rows_without_io() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    let workflow = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow).unwrap();
    let selection = ComposerTextSelection {
        anchor: 1,
        focus: 4,
        dragging: false,
    };
    app.composer.set_prompt("keep".to_owned());
    app.composer.cursor = 2;
    app.composer.selection = Some(selection);
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::ReplanDifficulty;
    let difficulty = format!(
        "{} 7+",
        activity_icon(ActivityRailItem::Settings, app.icon_mode).trim_end_matches('\u{fe0e}')
    );
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 300, 30);
    let preview = app.layout.composer_workflow_preview_area.unwrap();
    let collapsed_hit =
        composer_workflow_field_hit(&app, "replan", ComposerWorkflowField::Difficulty).area;
    assert_eq!(collapsed_hit.y, preview.y + 2);
    assert_eq!(
        usize::from(collapsed_hit.width),
        crate::tui::display_width(&difficulty)
    );
    for x in collapsed_hit.x..collapsed_hit.right() {
        assert!(
            buffer[(x, collapsed_hit.y)]
                .modifier
                .contains(Modifier::UNDERLINED)
        );
    }

    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    assert!(app.replan_expanded);
    assert!(!app.refactor_expanded);
    assert_eq!(app.composer.focus, ComposerFocus::ReplanDifficulty);
    assert_eq!(app.composer.prompt, "keep");
    assert_eq!(app.composer.cursor, 2);
    assert_eq!(app.composer.selection, Some(selection));
    let buffer = render_to_buffer(&mut app, 300, 30);
    let expanded_hit =
        composer_workflow_field_hit(&app, "replan", ComposerWorkflowField::Difficulty).area;
    assert_eq!(expanded_hit.y + 1, collapsed_hit.y);
    for x in expanded_hit.x..expanded_hit.right() {
        assert!(
            buffer[(x, expanded_hit.y)]
                .modifier
                .contains(Modifier::UNDERLINED)
        );
    }
    let layout = app.composer_workflow_graph_layout(&workflow, &graph);
    assert!(!layout.nodes[1].collapsed);
    assert!(layout.nodes[1].title.ends_with(" 7+"));
    assert!(layout.nodes[3].collapsed);

    app.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    assert!(!app.replan_expanded);
    assert_eq!(app.composer.focus, ComposerFocus::ReplanDifficulty);
    assert_eq!(app.composer.selection, Some(selection));
    let _ = render_to_buffer(&mut app, 300, 30);
    let collapsed_again =
        composer_workflow_field_hit(&app, "replan", ComposerWorkflowField::Difficulty).area;
    assert_eq!(collapsed_again.y, collapsed_hit.y);

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::Difficulty(_))
    ));
    assert_eq!(app.composer.focus, ComposerFocus::ReplanDifficulty);
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert_eq!(app.composer.focus, ComposerFocus::ReplanDifficulty);

    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    assert!(app.replan_expanded);
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::Difficulty(_))
    ));
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

    app.composer.focus = ComposerFocus::RefactorDifficulty;
    let _ = render_to_buffer(&mut app, 300, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    assert!(app.replan_expanded && app.refactor_expanded);
    app.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    assert!(app.replan_expanded && !app.refactor_expanded);
    assert_eq!(app.composer.focus, ComposerFocus::RefactorDifficulty);
}

#[test]
fn disabled_replan_omitted_from_diagram_focus_and_width_without_io() {
    use crate::harness_config::RefactorMinimum;
    let (_temp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    assert_eq!(
        app.forgra_config.replan.minimum_difficulty,
        RefactorMinimum::Disabled
    );
    let workflow = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow).unwrap();
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let buffer = render_to_buffer(&mut app, 260, 30);
            let strip = composer_workflow_preview_strip_text(&app, &buffer_to_text(&buffer));
            assert!(!strip.contains("REPLAN"), "{strip}");
            assert!(strip.contains("PLAN"), "{strip}");
            assert!(strip.contains("IMPLEMENT"), "{strip}");
            assert_no_replan_hits(&app);
            let layout = app.composer_workflow_graph_layout(&workflow, &graph);
            let replan = layout
                .nodes
                .iter()
                .find(|node| node.step_id == "replan")
                .unwrap();
            assert!(replan.hidden() && replan.disabled);
            assert!(layout.layout.nodes.iter().all(|node| node.step_index != 1));
            assert!(
                layout
                    .layout
                    .edges
                    .iter()
                    .any(|edge| edge.from == 0 && edge.to == 2)
            );
            assert!(
                layout
                    .layout
                    .edges
                    .iter()
                    .all(|edge| edge.from != 1 && edge.to != 1)
            );
        }
        let narrow = render_to_buffer(&mut app, 80, 30);
        let narrow_strip = composer_workflow_preview_strip_text(&app, &buffer_to_text(&narrow));
        assert!(!narrow_strip.contains("REPLAN"), "{narrow_strip}");
    }
    let disabled_layout = app.composer_workflow_graph_layout(&workflow, &graph);
    let disabled_width = composer_workflow_preview_content_width_for_test(&graph, &disabled_layout);

    // Keyboard navigation skips the hidden Replan difficulty control.
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Target;
    app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    assert_eq!(app.composer.focus, ComposerFocus::Implement);
    app.handle_key(
        KeyEvent::new(KeyCode::BackTab, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    assert_eq!(app.composer.focus, ComposerFocus::Target);

    // Re-enabling restores the node between Plan and Implement, retaining
    // the saved expansion choice.
    app.replan_expanded = true;
    app.forgra_config.replan.minimum_difficulty = RefactorMinimum::High;
    if let Some(cache) = app.workflow_target_settings_cache.as_mut() {
        cache.config.replan.minimum_difficulty = RefactorMinimum::High;
    }
    let enabled_layout = app.composer_workflow_graph_layout(&workflow, &graph);
    let enabled_width = composer_workflow_preview_content_width_for_test(&graph, &enabled_layout);
    assert!(enabled_width > disabled_width);
    assert!(
        enabled_layout
            .layout
            .nodes
            .iter()
            .any(|node| node.step_index == 1)
    );
    assert!(
        enabled_layout
            .layout
            .edges
            .iter()
            .any(|edge| edge.from == 0 && edge.to == 1)
    );
    assert!(
        enabled_layout
            .layout
            .edges
            .iter()
            .any(|edge| edge.from == 1 && edge.to == 2)
    );
    let replan = enabled_layout
        .nodes
        .iter()
        .find(|node| node.step_id == "replan")
        .unwrap();
    assert!(!replan.hidden() && !replan.disabled && !replan.collapsed);
    let buffer = render_to_buffer(&mut app, 260, 30);
    let strip = composer_workflow_preview_strip_text(&app, &buffer_to_text(&buffer));
    assert!(strip.contains("REPLAN"), "{strip}");
}

#[test]
fn composer_disabling_replan_moves_focus_to_implement_and_preserves_draft() {
    use crate::harness_config::RefactorMinimum;
    let (_temp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.forgra_config.replan.minimum_difficulty = RefactorMinimum::High;
    if let Some(cache) = app.workflow_target_settings_cache.as_mut() {
        cache.config.replan.minimum_difficulty = RefactorMinimum::High;
    }
    let selection = ComposerTextSelection {
        anchor: 1,
        focus: 4,
        dragging: false,
    };
    app.composer.set_prompt("keep this draft".to_owned());
    app.composer.cursor = 2;
    app.composer.selection = Some(selection);
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::ReplanDifficulty;
    let key = |app: &mut TuiApp, code: KeyCode| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
    };
    key(&mut app, KeyCode::Enter);
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::Difficulty(_))
    ));
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    assert!(app.composer.popover.is_none(), "{:?}", app.error_message);
    assert_eq!(app.composer.focus, ComposerFocus::Implement);
    assert_eq!(app.composer.prompt, "keep this draft");
    assert_eq!(app.composer.cursor, 2);
    assert_eq!(app.composer.selection, Some(selection));
    assert_eq!(
        crate::harness_config::load_validated_forgra_config(&root)
            .unwrap()
            .replan
            .minimum_difficulty,
        RefactorMinimum::Disabled
    );
    let buffer = render_to_buffer(&mut app, 300, 30);
    let strip = composer_workflow_preview_strip_text(&app, &buffer_to_text(&buffer));
    assert!(!strip.contains("REPLAN"), "{strip}");
    assert!(
        app.layout
            .composer_workflow_field_hits
            .iter()
            .all(|hit| hit.step_id != "replan")
    );
}

#[test]
fn composer_disabling_replan_save_failure_preserves_diagram() {
    use crate::harness_config::RefactorMinimum;
    let (_temp, root) = temp_git_root();
    let owner = test_app(root.clone());
    assert!(owner.owns_workspace());
    let mut passive = test_app(root.clone());
    assert!(!passive.owns_workspace());
    passive.forgra_config.replan.minimum_difficulty = RefactorMinimum::High;
    if let Some(cache) = passive.workflow_target_settings_cache.as_mut() {
        cache.config.replan.minimum_difficulty = RefactorMinimum::High;
    }
    passive.composer.focus = ComposerFocus::ReplanDifficulty;
    open_minimum(&mut passive, "replan");
    passive.confirm_difficulty(4);
    assert!(matches!(
        passive.composer.popover,
        Some(ComposerPopover::Difficulty(_))
    ));
    let text = render_to_text(&mut passive, 300, 32);
    assert!(text.contains("Passive TUI"), "{text}");
    passive.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(passive.composer.popover.is_none());
    let text = render_to_text(&mut passive, 300, 32);
    let strip = composer_workflow_preview_strip_text(&passive, &text);
    assert!(strip.contains("REPLAN"), "{strip}");
    assert_eq!(
        passive.forgra_config.replan.minimum_difficulty,
        RefactorMinimum::High
    );
}

#[test]
fn workflow_composer_collapse_disabled_steps_inspect_and_edit_difficulty() {
    use crate::harness_config::RefactorMinimum::{Disabled, High, Low, XHigh};
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root);
    let workflow = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow).unwrap();
    app.palette.muted = Color::Rgb(121, 122, 123);
    app.forgra_config.replan.minimum_difficulty = Disabled;
    app.forgra_config.refactor.minimum_difficulty = Disabled;
    for step in ["replan", "refactor"] {
        app.update_workflow_node_override(&workflow, step, |node| {
            node.harness = Some(HarnessKind::Codex);
            node.model = Some("saved-model".to_owned());
            node.effort = Some("medium".to_owned());
            node.automation = Some(StepAutomationMode::Manual);
        });
    }
    let overrides = app.workflow_overrides.clone();
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, 300, 30);
        let preview = app.layout.composer_workflow_preview_area.unwrap();
        let layout =
            app.composer_workflow_graph_layout_for_preview(&workflow, &graph, preview.width);
        // Disabled Replan is omitted entirely: no layout node, hits or text.
        let replan_visual = &layout.nodes[1];
        assert!(replan_visual.hidden() && replan_visual.disabled);
        assert!(
            layout.layout.nodes.iter().all(|node| node.step_index != 1),
            "disabled Replan must not occupy a diagram node"
        );
        assert_no_replan_hits(&app);
        assert!(
            !composer_workflow_preview_strip_text(&app, &buffer_to_text(&buffer))
                .contains("REPLAN")
        );
        assert!(!app.set_workflow_step_expanded(&workflow, "replan", true));
        assert!(!app.replan_expanded);
        {
            let (step_id, index) = ("refactor", 3);
            let node = &layout.nodes[index];
            assert!(node.disabled && node.collapsed && node.collapsible);
            assert_eq!(node.title, step_id.to_uppercase());
            assert_eq!(
                node.detail,
                format!(
                    "{} Disabled",
                    activity_icon(ActivityRailItem::Settings, app.icon_mode)
                        .trim_end_matches('\u{fe0e}')
                )
            );
            assert!(
                app.layout
                    .composer_workflow_field_hits
                    .iter()
                    .all(|hit| hit.step_id != step_id
                        || hit.field == ComposerWorkflowField::Difficulty)
            );
            assert!(
                app.layout
                    .composer_workflow_title_hits
                    .iter()
                    .all(|hit| hit.step_id != step_id)
            );
            let hit = app
                .layout
                .composer_workflow_collapse_hits
                .iter()
                .find(|hit| hit.step_id == step_id)
                .cloned()
                .unwrap();
            assert_eq!(hit.area.width, 3);
            assert_eq!(
                buffer_area_text(&buffer, hit.area),
                format!(" {} ", workflow_collapse_glyph(true, app.icon_mode))
            );
            let difficulty =
                composer_workflow_field_hit(&app, step_id, ComposerWorkflowField::Difficulty).area;
            assert_eq!(difficulty.y, preview.y + 2);
        }

        click_workflow_collapse_hit(&mut app, "refactor", 1);
        assert!(app.refactor_expanded && !app.replan_expanded);
        let buffer = render_to_buffer(&mut app, 300, 30);
        let preview = app.layout.composer_workflow_preview_area.unwrap();
        let layout =
            app.composer_workflow_graph_layout_for_preview(&workflow, &graph, preview.width);
        let refactor = &layout.nodes[3];
        assert!(refactor.disabled && !refactor.collapsed);
        assert!(!refactor.detail_segments.is_empty());
        let model_segment = refactor
            .detail_segments
            .iter()
            .find(|segment| segment.field == ComposerWorkflowDetailField::Model)
            .expect("saved model segment");
        let node_layout = layout
            .layout
            .nodes
            .iter()
            .find(|node| node.step_index == 3)
            .unwrap();
        let model_x = crate::tui::workflows::workflow_graph_node_label_x(
            node_layout,
            crate::tui::display_width(&refactor.detail),
        ) + model_segment.start;
        let model_screen_x = usize::from(preview.x)
            .saturating_add(model_x.saturating_sub(app.composer.workflow_preview_scroll_x));
        assert_eq!(
            buffer_area_text(
                &buffer,
                Rect::new(
                    model_screen_x as u16,
                    preview.y + 2,
                    (model_segment.end - model_segment.start) as u16,
                    1,
                ),
            ),
            "saved-model"
        );
        assert_eq!(
            buffer[(model_screen_x as u16, preview.y + 2)].fg,
            app.palette.muted
        );
        assert!(
            app.layout
                .composer_workflow_field_hits
                .iter()
                .all(|hit| hit.step_id != "refactor"
                    || hit.field == ComposerWorkflowField::Difficulty)
        );
        assert!(
            app.layout
                .composer_workflow_title_hits
                .iter()
                .all(|hit| hit.step_id != "refactor")
        );
        let expanded_difficulty =
            composer_workflow_field_hit(&app, "refactor", ComposerWorkflowField::Difficulty).area;
        assert_eq!(expanded_difficulty.y, preview.y + 1);
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            expanded_difficulty.x,
            expanded_difficulty.y,
        ));
        assert!(matches!(
            app.composer.popover,
            Some(ComposerPopover::Difficulty(_))
        ));
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    }
    assert_eq!(app.workflow_overrides, overrides);

    // Minimum difficulty remains editable in both collapsed and expanded layouts.
    for (step, expanded, selected, expected) in [
        ("replan", false, 0, Low),
        ("replan", true, 3, XHigh),
        (
            "refactor",
            false,
            1,
            crate::harness_config::RefactorMinimum::Medium,
        ),
        ("refactor", true, 2, High),
    ] {
        app.replan_expanded = false;
        app.refactor_expanded = false;
        app.forgra_config.replan.minimum_difficulty = High;
        app.forgra_config.refactor.minimum_difficulty = High;
        app.set_workflow_step_expanded(&workflow, step, expanded);
        render_to_text(&mut app, 300, 30);
        let hit = composer_workflow_field_hit(&app, step, ComposerWorkflowField::Difficulty).area;
        app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), hit.x, hit.y));
        assert!(matches!(
            app.composer.popover,
            Some(ComposerPopover::Difficulty(_))
        ));
        app.confirm_difficulty(selected);
        assert!(app.composer.popover.is_none());
        match step {
            "replan" => assert_eq!(app.forgra_config.replan.minimum_difficulty, expected),
            "refactor" => assert_eq!(app.forgra_config.refactor.minimum_difficulty, expected),
            _ => unreachable!(),
        }
    }
}

#[test]
fn workflow_composer_collapse_icons_modes_clipping_resizing_and_reveal_without_io() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    let workflow = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow).unwrap();
    let _guard = super::super::guarded_fs::forbid_io();
    for mode in [IconMode::Unicode, IconMode::Nerd, IconMode::Ascii] {
        app.icon_mode = mode;
        for (replan_expanded, refactor_expanded) in [(false, false), (true, true)] {
            app.replan_expanded = replan_expanded;
            app.refactor_expanded = refactor_expanded;
            for _ in 0..2 {
                let buffer = render_to_buffer(&mut app, 300, 30);
                if mode == IconMode::Ascii {
                    let strip = buffer_area_text(
                        &buffer,
                        app.layout.composer_workflow_preview_area.unwrap(),
                    );
                    assert!(strip.is_ascii(), "{strip}");
                }
                for (step_id, expanded) in
                    [("replan", replan_expanded), ("refactor", refactor_expanded)]
                {
                    let hit = app
                        .layout
                        .composer_workflow_collapse_hits
                        .iter()
                        .find(|hit| hit.step_id == step_id)
                        .cloned()
                        .unwrap();
                    assert_eq!(
                        buffer_area_text(&buffer, hit.area),
                        format!(" {} ", workflow_collapse_glyph(!expanded, mode))
                    );
                }
            }
        }
    }
    app.icon_mode = IconMode::Unicode;
    app.replan_expanded = false;
    app.refactor_expanded = false;
    app.composer.workflow_preview_reveal_step = None;
    let resolver = app.composer_workflow_layout_resolver(&workflow, &graph);
    let minimal = resolver.layout(
        &graph,
        &vec![ComposerWorkflowLabelDensity::Minimal; graph.steps().len()],
    );
    let refactor_index = graph
        .steps()
        .iter()
        .position(|step| step.id == "refactor")
        .unwrap();
    let replan_index = graph
        .steps()
        .iter()
        .position(|step| step.id == "replan")
        .unwrap();
    let minimal_node = |index: usize| {
        minimal
            .layout
            .nodes
            .iter()
            .find(|node| node.step_index == index)
            .unwrap()
            .clone()
    };
    let collapsed_refactor = minimal_node(refactor_index);
    let viewport_width = collapsed_refactor.x + collapsed_refactor.width;
    let terminal_width =
        terminal_width_for_composer_workflow_preview_content(&mut app, viewport_width);
    app.reconcile_side_panel(terminal_width);
    app.set_side_panel_visible(true);
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::RefactorDifficulty;
    let _ = render_to_buffer(&mut app, terminal_width, 30);
    let preview = app.layout.composer_workflow_preview_area.unwrap();
    assert_eq!(usize::from(preview.width), viewport_width);
    assert_eq!(app.composer.workflow_preview_scroll_x, 0);
    let _ = render_to_buffer(&mut app, terminal_width, 30);
    app.replan_expanded = false;
    app.refactor_expanded = false;
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    assert!(app.refactor_expanded && !app.replan_expanded);
    let buffer = render_to_buffer(&mut app, terminal_width, 30);
    let layout = app.composer_workflow_graph_layout_for_preview(&workflow, &graph, preview.width);
    let expanded_refactor = layout
        .layout
        .nodes
        .iter()
        .find(|node| node.step_index == refactor_index)
        .unwrap();
    let expected_scroll =
        (expanded_refactor.x + expanded_refactor.width).saturating_sub(viewport_width);
    assert!(expected_scroll > 0);
    assert_eq!(app.composer.workflow_preview_scroll_x, expected_scroll);
    let refactor_hit = app
        .layout
        .composer_workflow_collapse_hits
        .iter()
        .find(|hit| hit.step_id == "refactor")
        .cloned()
        .unwrap();
    assert_eq!(refactor_hit.area.width, 3);
    assert_eq!(
        buffer_area_text(&buffer, refactor_hit.area),
        format!(" {} ", workflow_collapse_glyph(false, IconMode::Unicode))
    );
    let _ = render_to_buffer(&mut app, terminal_width, 30);
    assert_eq!(app.composer.workflow_preview_scroll_x, expected_scroll);

    let _ = render_to_buffer(&mut app, 300, 30);
    assert_eq!(app.composer.workflow_preview_scroll_x, 0);
    let _ = render_to_buffer(&mut app, terminal_width, 30);
    assert_eq!(app.composer.workflow_preview_scroll_x, expected_scroll);

    app.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    assert!(!app.refactor_expanded);
    let buffer = render_to_buffer(&mut app, terminal_width, 30);
    assert_eq!(app.composer.workflow_preview_scroll_x, expected_scroll);
    let refactor_hit = app
        .layout
        .composer_workflow_collapse_hits
        .iter()
        .find(|hit| hit.step_id == "refactor")
        .cloned()
        .unwrap();
    assert_eq!(
        buffer_area_text(&buffer, refactor_hit.area),
        format!(" {} ", workflow_collapse_glyph(true, IconMode::Unicode))
    );

    // Clip a collapsed icon so only its right padding cell is visible and clickable.
    app.focus_pane = FocusPane::Main;
    app.composer.workflow_preview_reveal_step = None;
    let replan_node = minimal_node(replan_index);
    app.composer.workflow_preview_scroll_x = replan_node.x + 3;
    let _ = render_to_buffer(&mut app, terminal_width, 30);
    let clipped = app
        .layout
        .composer_workflow_collapse_hits
        .iter()
        .find(|hit| hit.step_id == "replan")
        .cloned()
        .expect("clipped collapse hit");
    assert_eq!(clipped.area.width, 1);
    assert_eq!(clipped.area.x, preview.x);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        clipped.area.x,
        clipped.area.y,
    ));
    assert!(app.replan_expanded);
    let buffer = render_to_buffer(&mut app, terminal_width, 30);
    let replan_hit = app
        .layout
        .composer_workflow_collapse_hits
        .iter()
        .find(|hit| hit.step_id == "replan")
        .cloned()
        .unwrap();
    assert_eq!(replan_hit.area.width, 3);
    assert_eq!(
        buffer_area_text(&buffer, replan_hit.area),
        format!(" {} ", workflow_collapse_glyph(false, IconMode::Unicode))
    );
}

#[test]
fn workflow_composer_collapse_keeps_profile_menus_and_connectors_aligned() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    let workflow = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow).unwrap();
    let _guard = super::super::guarded_fs::forbid_io();
    for (replan_expanded, refactor_expanded) in
        [(false, false), (true, false), (false, true), (true, true)]
    {
        app.replan_expanded = replan_expanded;
        app.refactor_expanded = refactor_expanded;
        let buffer = render_to_buffer(&mut app, 300, 30);
        let preview = app.layout.composer_workflow_preview_area.unwrap();
        let layout =
            app.composer_workflow_graph_layout_for_preview(&workflow, &graph, preview.width);
        let refactor_index = graph
            .steps()
            .iter()
            .position(|step| step.id == "refactor")
            .unwrap();
        let tests_index = graph
            .steps()
            .iter()
            .position(|step| step.id == "tests")
            .unwrap();
        let refactor_node = layout
            .layout
            .nodes
            .iter()
            .find(|node| node.step_index == refactor_index)
            .unwrap();
        let tests_node = layout
            .layout
            .nodes
            .iter()
            .find(|node| node.step_index == tests_index)
            .unwrap();
        let automation =
            composer_workflow_field_hit(&app, "refactor", ComposerWorkflowField::Automation);
        let expected_connector = match app.icon_mode {
            IconMode::Ascii => "A",
            IconMode::Unicode | IconMode::Nerd => "⚡",
        };
        assert_eq!(
            buffer_row_text(
                &buffer,
                automation.area.y,
                automation.area.x,
                automation.area.width
            )
            .trim_end(),
            expected_connector
        );
        let content_x =
            usize::from(automation.area.x - preview.x) + app.composer.workflow_preview_scroll_x;
        assert!(content_x >= refactor_node.x + refactor_node.width);
        assert!(content_x < tests_node.x);

        for step_id in ["replan", "refactor"] {
            let expanded = if step_id == "replan" {
                replan_expanded
            } else {
                refactor_expanded
            };
            render_to_text(&mut app, 300, 30);
            let entries = app.composer_workflow_title_menu_entries_for_step_id(step_id);
            let debug = format!("{entries:?}");
            let has_harness = debug.contains("Harness: Codex");
            let has_model = debug.contains("Model:");
            let has_effort = debug.contains("Effort:");
            if expanded {
                assert!(!has_harness && !has_model && !has_effort, "{debug}");
            } else {
                assert!(has_harness && has_model && has_effort, "{debug}");
                assert!(
                    app.layout
                        .composer_workflow_field_hits
                        .iter()
                        .all(|hit| hit.step_id != step_id
                            || hit.field == ComposerWorkflowField::Difficulty
                            || hit.field == ComposerWorkflowField::Automation)
                );
            }
            let title = composer_workflow_title_hit(&app, step_id);
            app.handle_mouse_event(mouse(
                MouseEventKind::Down(MouseButton::Left),
                title.area.x,
                title.area.y,
            ));
            assert!(matches!(
                app.composer.popover,
                Some(ComposerPopover::WorkflowTitleMenu { step_id: ref opened, .. })
                    if opened == step_id
            ));
            app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        }
    }
}

#[test]
fn workflow_composer_collapse_cold_warm_typing_and_resize_are_disk_free() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    let _guard = super::super::guarded_fs::forbid_io();
    for _ in 0..2 {
        let text = render_to_text(&mut app, 160, 30);
        assert!(text.contains("REPLAN"));
        assert!(text.contains("REFACTOR"));
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    for _ in 0..2 {
        let _ = render_to_text(&mut app, 160, 30);
    }
    assert_eq!(app.composer.prompt, "a");
    let hit = app
        .layout
        .composer_workflow_collapse_hits
        .iter()
        .find(|hit| hit.step_id == "replan")
        .cloned()
        .unwrap();
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x + 1,
        hit.area.y,
    ));
    assert!(app.replan_expanded);
    for width in [160, 70, 160] {
        for _ in 0..2 {
            let _ = render_to_text(&mut app, width, 30);
        }
        assert_eq!(app.composer.prompt, "a");
        assert!(app.replan_expanded);
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    for _ in 0..2 {
        let _ = render_to_text(&mut app, 120, 30);
    }
    assert_eq!(app.composer.prompt, "ab");
    assert!(app.replan_expanded);
}

fn muse_test_model(
    value: &str,
    efforts: &[&str],
    default_effort: Option<&str>,
    is_default: bool,
) -> HarnessModel {
    let mut model = HarnessModel::plain(value);
    model.efforts = efforts.iter().map(|effort| (*effort).to_owned()).collect();
    model.default_effort = default_effort.map(str::to_owned);
    model.is_default = is_default;
    model
}

fn muse_test_catalog_with_models(
    models: Vec<HarnessModel>,
    discovered_efforts: &[&str],
    fallback_efforts: &[&str],
) -> HarnessCatalog {
    let mut entry = crate::harness_catalog::HarnessCatalogEntry {
        models,
        fallback_efforts: fallback_efforts
            .iter()
            .map(|effort| (*effort).to_owned())
            .collect(),
        ..Default::default()
    };
    entry.discovered_effort_models = discovered_efforts
        .iter()
        .map(|model| (*model).to_owned())
        .collect();
    HarnessCatalog {
        harnesses: BTreeMap::from([(HarnessKind::Muse, entry)]),
    }
}

fn muse_defaults_for(app: &TuiApp, workflow: &str) -> (Option<String>, Option<String>) {
    app.workflow_preview_profiles(workflow)
        .muse_selection_defaults()
}

fn assert_muse_defaults(
    app: &TuiApp,
    workflow: &str,
    expected_model: Option<&str>,
    expected_effort: Option<&str>,
) {
    let (model, effort) = muse_defaults_for(app, workflow);
    assert_eq!(
        (model.as_deref(), effort.as_deref()),
        (expected_model, expected_effort)
    );
}

fn muse_test_role_profile(harness: HarnessKind, model: &str, effort: &str) -> HarnessProfile {
    HarnessProfile {
        opencode_agent: None,
        harness,
        model: Some(model.to_owned()),
        effort: Some(effort.to_owned()),
        codex_service_tier: None,
        codex_sandbox: None,
        approval_policy: None,
    }
}

#[test]
fn muse_selection_defaults_ember_after_other_model_ignores_advertised_defaults() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow = app.composer.workflow_id.clone();
    for ember_first in [false, true] {
        let decoy = muse_test_model("muse-ember-1.1-preview", &["high"], Some("high"), true);
        let other = muse_test_model("muse-wonder-1.0", &["low", "medium"], Some("low"), true);
        let ember = muse_test_model(
            "muse-ember-1.1",
            &["low", "high", "max"],
            Some("low"),
            false,
        );
        let models = if ember_first {
            vec![ember, decoy, other]
        } else {
            vec![decoy, other, ember]
        };
        app.model_catalog = muse_test_catalog_with_models(
            models,
            &[
                "muse-ember-1.1-preview",
                "muse-ember-1.1",
                "muse-wonder-1.0",
            ],
            &[],
        );
        assert_muse_defaults(&app, &workflow, Some("muse-ember-1.1"), Some("max"));
    }
}

#[test]
fn muse_selection_defaults_confirmed_max_and_unconfirmed_effort_metadata() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow = app.composer.workflow_id.clone();
    let ember = |efforts: &[&str]| muse_test_model("muse-ember-1.1", efforts, None, false);

    app.model_catalog = muse_test_catalog_with_models(
        vec![ember(&["low", "medium", "max"])],
        &["muse-ember-1.1"],
        &[],
    );
    assert_muse_defaults(&app, &workflow, Some("muse-ember-1.1"), Some("max"));

    app.model_catalog = muse_test_catalog_with_models(
        vec![ember(&["low", "medium"])],
        &["muse-ember-1.1"],
        &["max"],
    );
    assert_muse_defaults(&app, &workflow, Some("muse-ember-1.1"), None);

    app.model_catalog =
        muse_test_catalog_with_models(vec![ember(&[])], &["muse-ember-1.1"], &["max"]);
    assert_muse_defaults(&app, &workflow, Some("muse-ember-1.1"), None);

    app.model_catalog = muse_test_catalog_with_models(vec![ember(&["max"])], &[], &["max"]);
    assert_muse_defaults(&app, &workflow, Some("muse-ember-1.1"), None);

    app.model_catalog = muse_test_catalog_with_models(
        vec![
            muse_test_model("muse-wonder-1.0", &["high"], Some("high"), true),
            ember(&["low", "high"]),
        ],
        &["muse-wonder-1.0", "muse-ember-1.1"],
        &["max"],
    );
    assert_muse_defaults(&app, &workflow, Some("muse-ember-1.1"), None);
}

#[test]
fn muse_selection_defaults_missing_ember_empty_and_absent_muse_catalogs() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow = app.composer.workflow_id.clone();

    app.model_catalog = muse_test_catalog_with_models(
        vec![muse_test_model(
            "muse-wonder-1.0",
            &["high"],
            Some("high"),
            true,
        )],
        &["muse-wonder-1.0"],
        &["high"],
    );
    assert_muse_defaults(&app, &workflow, None, None);

    app.model_catalog = muse_test_catalog_with_models(
        vec![
            muse_test_model("muse-ember-1.1-preview", &["high"], None, false),
            muse_test_model("Muse-Ember-1.1", &["high"], None, false),
        ],
        &["muse-ember-1.1-preview", "Muse-Ember-1.1"],
        &[],
    );
    assert_muse_defaults(&app, &workflow, None, None);

    app.model_catalog = muse_test_catalog_with_models(vec![], &[], &["high"]);
    assert_muse_defaults(&app, &workflow, None, None);

    app.model_catalog = HarnessCatalog::default();
    assert_muse_defaults(&app, &workflow, None, None);

    app.model_catalog = HarnessCatalog {
        harnesses: BTreeMap::from([(
            HarnessKind::Codex,
            crate::harness_catalog::HarnessCatalogEntry {
                models: vec![muse_test_model("muse-ember-1.1", &["high"], None, false)],
                ..Default::default()
            },
        )]),
    };
    assert_muse_defaults(&app, &workflow, None, None);
}

#[test]
fn muse_selection_defaults_preserve_muse_role_inheritance_and_block_cross_provider() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow = app.composer.workflow_id.clone();
    let plan = app
        .workflow_graph_for_id(&workflow)
        .unwrap()
        .step("plan")
        .unwrap()
        .clone();
    app.model_catalog = muse_test_catalog_with_models(
        vec![muse_test_model(
            "muse-wonder-1.0",
            &["low"],
            Some("low"),
            true,
        )],
        &["muse-wonder-1.0"],
        &[],
    );
    app.forgra_config.harness_profiles.insert(
        "muse-plan".to_owned(),
        muse_test_role_profile(HarnessKind::Muse, "role-muse-model", "role-muse-effort"),
    );
    app.forgra_config
        .roles
        .insert(HarnessRole::WorkflowPlan, "muse-plan".to_owned());

    assert_muse_defaults(&app, &workflow, None, None);
    let inherited = app.effective_workflow_step_profile(&workflow, &plan);
    assert_eq!(inherited.harness, HarnessKind::Muse);
    assert_eq!(inherited.model.as_deref(), Some("role-muse-model"));
    assert_eq!(inherited.effort.as_deref(), Some("role-muse-effort"));

    app.update_workflow_node_override(&workflow, "plan", |node| {
        node.harness = Some(HarnessKind::Muse);
        node.model = None;
        node.effort = None;
    });
    assert_muse_defaults(&app, &workflow, None, None);
    let inherited = app.effective_workflow_step_profile(&workflow, &plan);
    assert_eq!(inherited.harness, HarnessKind::Muse);
    assert_eq!(inherited.model.as_deref(), Some("role-muse-model"));
    assert_eq!(inherited.effort.as_deref(), Some("role-muse-effort"));

    app.update_workflow_node_override(&workflow, "plan", |node| {
        node.harness = Some(HarnessKind::Codex);
        node.model = None;
        node.effort = None;
    });
    let switched = app.effective_workflow_step_profile(&workflow, &plan);
    assert_eq!(switched.harness, HarnessKind::Codex);
    assert_ne!(switched.model.as_deref(), Some("role-muse-model"));
    assert_ne!(switched.effort.as_deref(), Some("role-muse-effort"));

    app.forgra_config.harness_profiles.insert(
        "muse-plan".to_owned(),
        muse_test_role_profile(HarnessKind::Codex, "role-codex-model", "role-codex-effort"),
    );
    app.update_workflow_node_override(&workflow, "plan", |node| {
        node.harness = Some(HarnessKind::Muse);
        node.model = None;
        node.effort = None;
    });
    let switched = app.effective_workflow_step_profile(&workflow, &plan);
    assert_eq!(switched.harness, HarnessKind::Muse);
    // The Codex role selections do not leak across providers; the Muse
    // preset pair supplies the missing model and effort instead.
    assert_eq!(switched.model.as_deref(), Some("muse-ember-1.1"));
    assert_eq!(switched.effort.as_deref(), Some("max"));
}

#[test]
fn muse_selection_defaults_explicit_ember_without_max_suppresses_inherited_role_effort() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow = app.composer.workflow_id.clone();
    let plan = app
        .workflow_graph_for_id(&workflow)
        .unwrap()
        .step("plan")
        .unwrap()
        .clone();
    app.forgra_config.harness_profiles.insert(
        "muse-plan".to_owned(),
        muse_test_role_profile(HarnessKind::Muse, "role-muse-model", "role-muse-effort"),
    );
    app.forgra_config
        .roles
        .insert(HarnessRole::WorkflowPlan, "muse-plan".to_owned());

    for (efforts, discovered) in [
        (&["low", "medium"][..], &["muse-ember-1.1"][..]),
        (&[][..], &["muse-ember-1.1"][..]),
        (&["max"][..], &[][..]),
    ] {
        app.model_catalog = muse_test_catalog_with_models(
            vec![muse_test_model(
                "muse-ember-1.1",
                efforts,
                Some("low"),
                false,
            )],
            discovered,
            &["max"],
        );
        let (model, effort) = muse_defaults_for(&app, &workflow);
        assert_eq!(model.as_deref(), Some("muse-ember-1.1"));
        assert_eq!(effort, None);
        app.update_workflow_node_override(&workflow, "plan", |node| {
            node.harness = Some(HarnessKind::Muse);
            node.model = model.clone();
            node.effort = effort.clone();
        });
        let resolved = app.effective_workflow_step_profile(&workflow, &plan);
        assert_eq!(resolved.harness, HarnessKind::Muse);
        assert_eq!(resolved.model.as_deref(), Some("muse-ember-1.1"));
        assert_eq!(resolved.effort, None);
    }
}

#[test]
fn muse_selection_defaults_workspace_target_caches_and_preselection_fallback() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow = app.composer.workflow_id.clone();
    let other = app.state_dir.join("other-target");
    let second = app.state_dir.join("second-target");
    let stale = app.state_dir.join("stale-target");

    let workspace_catalog = muse_test_catalog_with_models(
        vec![muse_test_model(
            "muse-ember-1.1",
            &["low", "high", "max"],
            Some("low"),
            false,
        )],
        &["muse-ember-1.1"],
        &[],
    );
    let target_catalog = muse_test_catalog_with_models(
        vec![muse_test_model(
            "muse-ember-1.1",
            &["low"],
            Some("low"),
            false,
        )],
        &["muse-ember-1.1"],
        &[],
    );
    let second_target_catalog = muse_test_catalog_with_models(
        vec![muse_test_model(
            "muse-wonder-1.0",
            &["high"],
            Some("high"),
            true,
        )],
        &["muse-wonder-1.0"],
        &[],
    );
    app.model_catalog = workspace_catalog;

    app.workflow_target_git_root = None;
    app.workflow_target_settings_cache = Some(CachedWorkflowTargetSettings {
        root: other.clone(),
        config: Default::default(),
        catalog: target_catalog.clone(),
    });
    assert_muse_defaults(&app, &workflow, Some("muse-ember-1.1"), Some("max"));

    app.workflow_target_git_root = Some(other.clone());
    assert_muse_defaults(&app, &workflow, Some("muse-ember-1.1"), None);

    app.workflow_target_settings_cache = None;
    assert_muse_defaults(&app, &workflow, None, None);

    app.workflow_target_settings_cache = Some(CachedWorkflowTargetSettings {
        root: stale,
        config: Default::default(),
        catalog: target_catalog.clone(),
    });
    assert_muse_defaults(&app, &workflow, None, None);

    app.workflow_target_git_root = Some(second.clone());
    app.workflow_target_settings_cache = Some(CachedWorkflowTargetSettings {
        root: second,
        config: Default::default(),
        catalog: second_target_catalog,
    });
    assert_muse_defaults(&app, &workflow, None, None);

    app.workflow_target_git_root = Some(app.state_dir.clone());
    app.workflow_target_settings_cache = Some(CachedWorkflowTargetSettings {
        root: app.state_dir.clone(),
        config: Default::default(),
        catalog: target_catalog,
    });
    assert_muse_defaults(&app, &workflow, Some("muse-ember-1.1"), Some("max"));
}

#[test]
fn muse_selection_defaults_repeated_resolution_is_disk_free_and_side_effect_free() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow = app.composer.workflow_id.clone();
    let catalog = muse_test_catalog_with_models(
        vec![
            muse_test_model("muse-wonder-1.0", &["low"], Some("low"), true),
            muse_test_model(
                "muse-ember-1.1",
                &["low", "high", "max"],
                Some("low"),
                false,
            ),
        ],
        &["muse-ember-1.1"],
        &[],
    );
    app.model_catalog = catalog.clone();
    app.update_workflow_node_override(&workflow, "plan", |node| {
        node.harness = Some(HarnessKind::Muse);
        node.model = Some("kept-model".to_owned());
        node.effort = Some("kept-effort".to_owned());
    });
    let config_before = app.forgra_config.clone();
    let overrides_before = app.workflow_overrides.clone();
    let catalog_before = app.model_catalog.clone();
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..3 {
            assert_eq!(
                muse_defaults_for(&app, &workflow),
                (Some("muse-ember-1.1".to_owned()), Some("max".to_owned()))
            );
        }
    }
    let other = app.state_dir.join("other-target");
    app.workflow_target_git_root = Some(other.clone());
    app.workflow_target_settings_cache = Some(CachedWorkflowTargetSettings {
        root: other,
        config: Default::default(),
        catalog,
    });
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..3 {
            assert_eq!(
                muse_defaults_for(&app, &workflow),
                (Some("muse-ember-1.1".to_owned()), Some("max".to_owned()))
            );
        }
    }
    assert_eq!(app.forgra_config, config_before);
    assert_eq!(app.workflow_overrides, overrides_before);
    assert_eq!(app.model_catalog, catalog_before);
}

fn muse_test_picker_catalog() -> HarnessCatalog {
    muse_test_catalog_with_models(
        vec![
            muse_test_model("muse-wonder-1.0", &["low", "medium"], Some("low"), true),
            muse_test_model(
                "muse-ember-1.1",
                &["medium", "high", "max"],
                Some("medium"),
                false,
            ),
        ],
        &["muse-wonder-1.0", "muse-ember-1.1"],
        &["low", "medium", "high"],
    )
}

fn muse_test_profile(model: Option<&str>, effort: Option<&str>) -> HarnessProfile {
    HarnessProfile {
        opencode_agent: None,
        harness: HarnessKind::Muse,
        model: model.map(str::to_owned),
        effort: effort.map(str::to_owned),
        codex_service_tier: None,
        codex_sandbox: None,
        approval_policy: None,
    }
}

fn set_muse_workflow_step_profile(
    app: &mut TuiApp,
    workflow_id: &str,
    step_id: &str,
    model: Option<&str>,
    effort: Option<&str>,
) {
    app.update_workflow_node_override(workflow_id, step_id, |node| {
        node.role_selection = Some(crate::task_options::RoleSelection::Manual);
        node.follow_opencode_role = false;
        node.harness = Some(HarnessKind::Muse);
        node.model = model.map(str::to_owned);
        node.effort = effort.map(str::to_owned);
    });
}

const MUSE_TEST_EDITABLE_TARGETS: [(&str, &str); 7] = [
    ("plan_implement_review", "plan"),
    ("plan_implement_review", "replan"),
    ("plan_implement_review", "implement"),
    ("plan_implement_review", "refactor"),
    ("plan_implement_review", "review"),
    ("plan_implement_review", "git"),
    ("ask", "ask"),
];

fn compose_muse_layout(
    density: ComposerWorkflowLabelDensity,
    model: Option<&str>,
    effort: Option<&str>,
) -> (String, Vec<(ComposerWorkflowDetailField, usize, usize)>) {
    let model = model.unwrap_or("Auto");
    let effort = effort.unwrap_or("Auto");
    let provider = "Muse";
    match density {
        ComposerWorkflowLabelDensity::Full => {
            let model_start = provider.len() + 3;
            let model_end = model_start + model.len();
            let effort_start = model_end + 3;
            let effort_end = effort_start + effort.len();
            (
                format!("{provider} / {model} / {effort}"),
                vec![
                    (ComposerWorkflowDetailField::Harness, 0, provider.len()),
                    (ComposerWorkflowDetailField::Model, model_start, model_end),
                    (
                        ComposerWorkflowDetailField::Effort,
                        effort_start,
                        effort_end,
                    ),
                ],
            )
        }
        ComposerWorkflowLabelDensity::Tight => {
            let model_start = provider.len() + 1;
            let model_end = model_start + model.len();
            let effort_start = model_end + 1;
            let effort_end = effort_start + effort.len();
            (
                format!("{provider}/{model}/{effort}"),
                vec![
                    (ComposerWorkflowDetailField::Harness, 0, provider.len()),
                    (ComposerWorkflowDetailField::Model, model_start, model_end),
                    (
                        ComposerWorkflowDetailField::Effort,
                        effort_start,
                        effort_end,
                    ),
                ],
            )
        }
        ComposerWorkflowLabelDensity::Minimal => {
            let model_end = model.len();
            let effort_start = model_end + 1;
            let effort_end = effort_start + effort.len();
            (
                format!("{model}/{effort}"),
                vec![
                    (ComposerWorkflowDetailField::Model, 0, model_end),
                    (
                        ComposerWorkflowDetailField::Effort,
                        effort_start,
                        effort_end,
                    ),
                ],
            )
        }
    }
}

fn compose_muse_full_detail(model: Option<&str>, effort: Option<&str>) -> String {
    compose_muse_layout(ComposerWorkflowLabelDensity::Full, model, effort).0
}

/// Mirrors `effective_profile_from_base_with_preset` for Muse: the preset
/// pair fills a missing model, and fills effort only when both were absent.
fn muse_resolved_display<'a>(
    model: Option<&'a str>,
    effort: Option<&'a str>,
) -> (Option<&'a str>, Option<&'a str>) {
    let resolved_model = model.or(Some("muse-ember-1.1"));
    let resolved_effort = effort.or_else(|| model.is_none().then_some("max"));
    (resolved_model, resolved_effort)
}

fn composer_workflow_node_for_step<'a>(
    layout: &'a ComposerWorkflowGraphLayout,
    step_id: &str,
) -> &'a ComposerWorkflowNodeVisual {
    layout
        .nodes
        .iter()
        .find(|node| node.step_id == step_id)
        .unwrap_or_else(|| panic!("missing workflow node {step_id}"))
}

fn composer_workflow_full_render_width(app: &mut TuiApp, workflow_id: &str) -> u16 {
    let graph = app.workflow_graph_for_id(workflow_id).unwrap();
    let full = app.composer_workflow_graph_layout(workflow_id, &graph);
    let content_width = composer_workflow_preview_content_width_for_test(&graph, &full);
    terminal_width_for_composer_workflow_preview_content(app, content_width)
}

fn muse_model_entries(app: &TuiApp, workflow_id: &str, step_id: &str) -> Vec<(String, String)> {
    let graph = app.workflow_graph_for_id(workflow_id).unwrap();
    let step = graph.step(step_id).unwrap();
    app.workflow_model_entries_for_step(workflow_id, step)
        .into_iter()
        .map(|entry| (entry.value, entry.label))
        .collect()
}

fn muse_effort_entries(app: &TuiApp, workflow_id: &str, step_id: &str) -> Vec<(String, String)> {
    let graph = app.workflow_graph_for_id(workflow_id).unwrap();
    let step = graph.step(step_id).unwrap();
    app.workflow_effort_entries_for_step(workflow_id, step)
        .into_iter()
        .map(|entry| (entry.value, entry.label))
        .collect()
}

fn assert_profile_field_hits_do_not_overlap(app: &TuiApp) {
    let hits = app
        .layout
        .composer_workflow_field_hits
        .iter()
        .filter(|hit| {
            matches!(
                hit.field,
                ComposerWorkflowField::Harness
                    | ComposerWorkflowField::Model
                    | ComposerWorkflowField::Effort
            )
        })
        .collect::<Vec<_>>();
    for (index, hit) in hits.iter().enumerate() {
        assert!(
            hit.area.width > 0 && hit.area.height > 0,
            "empty workflow field hit: {hit:?}"
        );
        for other in hits.iter().skip(index + 1) {
            let overlap_x = hit.area.x < other.area.x.saturating_add(other.area.width)
                && other.area.x < hit.area.x.saturating_add(hit.area.width);
            let overlap_y = hit.area.y < other.area.y.saturating_add(other.area.height)
                && other.area.y < hit.area.y.saturating_add(hit.area.height);
            assert!(
                !(overlap_x && overlap_y),
                "workflow field hits overlap: {hit:?} and {other:?}"
            );
        }
    }
}

#[test]
fn workflow_composer_muse_labels_and_click_targets_cover_every_editable_step() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    app.model_catalog = muse_test_picker_catalog();
    expand_workflow_collapsible_steps(&mut app);
    let combinations = [
        (None, None),
        (Some("muse-ember-1.1"), None),
        (None, Some("high")),
        (Some("muse-ember-1.1"), Some("high")),
    ];

    for (model, effort) in combinations {
        for (workflow_id, step_id) in MUSE_TEST_EDITABLE_TARGETS {
            set_muse_workflow_step_profile(&mut app, workflow_id, step_id, model, effort);
        }
        let _guard = super::super::guarded_fs::forbid_io();
        for (workflow_id, step_id) in MUSE_TEST_EDITABLE_TARGETS {
            app.composer.workflow_id = workflow_id.to_owned();
            app.composer.popover = None;
            let graph = app.workflow_graph_for_id(workflow_id).unwrap();
            let full = app.composer_workflow_graph_layout(workflow_id, &graph);
            let (resolved_model, resolved_effort) = muse_resolved_display(model, effort);
            let expected_detail = compose_muse_full_detail(resolved_model, resolved_effort);
            assert_eq!(
                composer_workflow_node_for_step(&full, step_id).detail,
                expected_detail,
                "{workflow_id}/{step_id} Full label"
            );
            let content_width = composer_workflow_preview_content_width_for_test(&graph, &full);
            let terminal_width =
                terminal_width_for_composer_workflow_preview_content(&mut app, content_width);
            let buffer = render_to_buffer(&mut app, terminal_width, 30);
            let preview = app.layout.composer_workflow_preview_area.unwrap();
            let rendered =
                app.composer_workflow_graph_layout_for_preview(workflow_id, &graph, preview.width);
            let node = composer_workflow_node_for_step(&rendered, step_id);
            assert_eq!(node.detail, expected_detail);
            assert!(!node.collapsed && !node.disabled);

            let expected_model = resolved_model.unwrap_or("Auto");
            let expected_effort = resolved_effort.unwrap_or("Auto");
            let harness =
                composer_workflow_field_hit(&app, step_id, ComposerWorkflowField::Harness);
            let model_hit =
                composer_workflow_field_hit(&app, step_id, ComposerWorkflowField::Model);
            let effort_hit =
                composer_workflow_field_hit(&app, step_id, ComposerWorkflowField::Effort);
            assert_eq!(
                buffer_area_text(&buffer, harness.area),
                "Muse",
                "{workflow_id}/{step_id} harness hit"
            );
            assert_eq!(
                buffer_area_text(&buffer, model_hit.area),
                expected_model,
                "{workflow_id}/{step_id} model hit"
            );
            assert_eq!(
                buffer_area_text(&buffer, effort_hit.area),
                expected_effort,
                "{workflow_id}/{step_id} effort hit"
            );
            assert!(model_hit.area.right() <= effort_hit.area.x);
            assert_profile_field_hits_do_not_overlap(&app);
        }
    }
}

#[test]
fn workflow_composer_muse_full_tight_minimal_layouts_and_clipping() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.model_catalog = muse_test_picker_catalog();
    let workflow_id = app.composer.workflow_id.clone();
    let combinations = [
        (None, None),
        (Some("muse-ember-1.1"), None),
        (None, Some("high")),
        (Some("muse-ember-1.1"), Some("high")),
    ];

    for (model, effort) in combinations {
        set_muse_workflow_step_profile(&mut app, &workflow_id, "plan", model, effort);
        let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
        let resolver = app.composer_workflow_layout_resolver(&workflow_id, &graph);
        for density in [
            ComposerWorkflowLabelDensity::Full,
            ComposerWorkflowLabelDensity::Tight,
            ComposerWorkflowLabelDensity::Minimal,
        ] {
            let layout = resolver.layout(&graph, &vec![density; graph.steps().len()]);
            let node = composer_workflow_node_for_step(&layout, "plan");
            let (resolved_model, resolved_effort) = muse_resolved_display(model, effort);
            let (expected_detail, expected_segments) =
                compose_muse_layout(density, resolved_model, resolved_effort);
            assert_eq!(node.detail, expected_detail, "{density:?}");
            let segments = node
                .detail_segments
                .iter()
                .map(|segment| (segment.field, segment.start, segment.end))
                .collect::<Vec<_>>();
            assert_eq!(segments, expected_segments, "{density:?}");
            assert!(
                node.detail_segments
                    .iter()
                    .all(|segment| segment.start < segment.end)
            );
            assert!(
                node.detail_segments
                    .windows(2)
                    .all(|pair| pair[0].end < pair[1].start)
            );
        }
    }

    let long_model = format!("muse-ember-1.1-{}", "x".repeat(48));
    set_muse_workflow_step_profile(
        &mut app,
        &workflow_id,
        "plan",
        Some(&long_model),
        Some("high"),
    );
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let resolver = app.composer_workflow_layout_resolver(&workflow_id, &graph);
    let clipped_layout = resolver.layout(
        &graph,
        &vec![ComposerWorkflowLabelDensity::Full; graph.steps().len()],
    );
    let clipped = composer_workflow_node_for_step(&clipped_layout, "plan");
    assert_eq!(
        UnicodeWidthStr::width(clipped.detail.as_str()),
        COMPOSER_WORKFLOW_NODE_ROW_MAX_WIDTH
    );
    assert!(clipped.detail.ends_with("..."));
    assert!(
        clipped
            .detail_segments
            .iter()
            .all(|segment| segment.end <= COMPOSER_WORKFLOW_NODE_ROW_MAX_WIDTH)
    );
    assert!(
        clipped
            .detail_segments
            .iter()
            .all(|segment| segment.field != ComposerWorkflowDetailField::Effort)
    );

    let full = app.composer_workflow_graph_layout(&workflow_id, &graph);
    let content_width = composer_workflow_preview_content_width_for_test(&graph, &full);
    let terminal_width =
        terminal_width_for_composer_workflow_preview_content(&mut app, content_width);
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, terminal_width, 30);
    let plan_node = composer_workflow_node_for_step(&full, "plan");
    assert_eq!(plan_node.detail, clipped.detail);
    let model_hit = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Model);
    assert!(buffer_area_text(&buffer, model_hit.area).starts_with("muse-ember-1.1-"));
    let entries = app.composer_workflow_title_menu_entries_for_step_id("plan");
    let debug = format!("{entries:?}");
    assert!(debug.contains("Effort: high"), "{debug}");
    assert!(!debug.contains("Model:"), "{debug}");
    let title = composer_workflow_title_hit(&app, "plan");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        title.area.x,
        title.area.y,
    ));
    let menu = render_to_text(&mut app, terminal_width, 30);
    assert!(menu.contains("Effort: high"), "{menu}");
    let effort = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowTitleMenuEntry(0))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        effort.area.x,
        effort.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowEffort { ref step_id, .. }) if step_id == "plan"
    ));
    let _ = render_to_buffer(&mut app, terminal_width, 30);
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.composer.popover.is_none());
}

#[test]
fn workflow_composer_muse_pickers_automatic_models_efforts_and_confirm_cancel() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    app.model_catalog = muse_test_picker_catalog();
    app.fresh_catalogs.push(HarnessKind::Muse);
    expand_workflow_collapsible_steps(&mut app);
    for (workflow_id, step_id) in MUSE_TEST_EDITABLE_TARGETS {
        set_muse_workflow_step_profile(&mut app, workflow_id, step_id, None, None);
    }
    let automatic_model_entries = vec![
        (String::new(), "Automatic".to_owned()),
        ("muse-wonder-1.0".to_owned(), "muse-wonder-1.0".to_owned()),
        ("muse-ember-1.1".to_owned(), "muse-ember-1.1".to_owned()),
    ];
    let fallback_effort_entries = vec![
        (String::new(), "Automatic".to_owned()),
        ("medium".to_owned(), "medium".to_owned()),
        ("high".to_owned(), "high".to_owned()),
        ("max".to_owned(), "max".to_owned()),
    ];
    let wonder_effort_entries = vec![
        (String::new(), "Automatic".to_owned()),
        ("low".to_owned(), "low".to_owned()),
        ("medium".to_owned(), "medium".to_owned()),
    ];
    let ember_effort_entries = vec![
        (String::new(), "Automatic".to_owned()),
        ("medium".to_owned(), "medium".to_owned()),
        ("high".to_owned(), "high".to_owned()),
        ("max".to_owned(), "max".to_owned()),
    ];
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    let down = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
    let up = KeyEvent::new(KeyCode::Up, KeyModifiers::NONE);
    let tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
    let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    let click_field = |app: &mut TuiApp, step_id: &str, field: ComposerWorkflowField| {
        let hit = composer_workflow_field_hit(app, step_id, field);
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ));
    };

    for (workflow_id, step_id) in MUSE_TEST_EDITABLE_TARGETS {
        app.composer.workflow_id = workflow_id.to_owned();
        app.composer.popover = None;
        assert_eq!(
            muse_model_entries(&app, workflow_id, step_id),
            automatic_model_entries,
            "{workflow_id}/{step_id} model entries"
        );
        assert_eq!(
            muse_effort_entries(&app, workflow_id, step_id),
            fallback_effort_entries,
            "{workflow_id}/{step_id} fallback effort entries"
        );

        let width = composer_workflow_full_render_width(&mut app, workflow_id);
        {
            let _guard = super::super::guarded_fs::forbid_io();
            let _ = render_to_buffer(&mut app, width, 30);
            click_field(&mut app, step_id, ComposerWorkflowField::Model);
            assert!(matches!(
                &app.composer.popover,
                Some(ComposerPopover::WorkflowModel {
                    step_id: actual,
                    value,
                    selected_entry: Some(2),
                }) if actual == step_id && value == "muse-ember-1.1"
            ));
            let text = render_to_text(&mut app, width, 30);
            assert!(text.contains("Automatic"), "{text}");
            assert!(text.contains("muse-wonder-1.0"), "{text}");
            assert!(text.contains("muse-ember-1.1"), "{text}");
            app.handle_composer_popover_key(down);
            assert!(matches!(
                app.composer.popover,
                Some(ComposerPopover::WorkflowModel {
                    selected_entry: Some(2),
                    ..
                })
            ));
            app.handle_composer_popover_key(tab);
            assert!(matches!(
                app.composer.popover,
                Some(ComposerPopover::WorkflowModel {
                    selected_entry: Some(2),
                    ..
                })
            ));
            app.handle_composer_popover_key(up);
            assert!(matches!(
                app.composer.popover,
                Some(ComposerPopover::WorkflowModel {
                    selected_entry: Some(1),
                    ..
                })
            ));
            app.handle_composer_popover_key(esc);
            assert!(app.composer.popover.is_none());
            let node = app.workflow_node_override(workflow_id, step_id).unwrap();
            assert_eq!(node.model, None);
            assert_eq!(node.effort, None);

            let _ = render_to_buffer(&mut app, width, 30);
            click_field(&mut app, step_id, ComposerWorkflowField::Model);
            app.handle_composer_popover_key(up);
            assert!(matches!(
                app.composer.popover,
                Some(ComposerPopover::WorkflowModel {
                    selected_entry: Some(1),
                    ..
                })
            ));
        }
        app.handle_composer_popover_key(enter);
        assert!(app.composer.popover.is_none());
        {
            let node = app.workflow_node_override(workflow_id, step_id).unwrap();
            assert_eq!(node.model.as_deref(), Some("muse-wonder-1.0"));
            assert_eq!(node.effort, None);
            assert_eq!(
                muse_effort_entries(&app, workflow_id, step_id),
                wonder_effort_entries,
                "{workflow_id}/{step_id} wonder effort entries"
            );
        }

        let width = composer_workflow_full_render_width(&mut app, workflow_id);
        {
            let _guard = super::super::guarded_fs::forbid_io();
            let buffer = render_to_buffer(&mut app, width, 30);
            let model_hit =
                composer_workflow_field_hit(&app, step_id, ComposerWorkflowField::Model);
            assert_eq!(
                buffer_area_text(&buffer, model_hit.area),
                "muse-wonder-1.0",
                "{workflow_id}/{step_id} wonder model label"
            );
            click_field(&mut app, step_id, ComposerWorkflowField::Effort);
            assert!(matches!(
                &app.composer.popover,
                Some(ComposerPopover::WorkflowEffort {
                    step_id: actual,
                    value,
                    selected_entry: Some(0),
                }) if actual == step_id && value.is_empty()
            ));
            let text = render_to_text(&mut app, width, 30);
            assert!(text.contains("Automatic"), "{text}");
            app.handle_composer_popover_key(esc);
            assert!(app.composer.popover.is_none());
            assert_eq!(
                app.workflow_node_override(workflow_id, step_id)
                    .and_then(|node| node.effort.clone()),
                None
            );

            let _ = render_to_buffer(&mut app, width, 30);
            click_field(&mut app, step_id, ComposerWorkflowField::Model);
            assert!(matches!(
                app.composer.popover,
                Some(ComposerPopover::WorkflowModel {
                    selected_entry: Some(1),
                    ..
                })
            ));
            app.handle_composer_popover_key(down);
            assert!(matches!(
                app.composer.popover,
                Some(ComposerPopover::WorkflowModel {
                    selected_entry: Some(2),
                    ..
                })
            ));
        }
        app.handle_composer_popover_key(enter);
        {
            let node = app.workflow_node_override(workflow_id, step_id).unwrap();
            assert_eq!(node.model.as_deref(), Some("muse-ember-1.1"));
            assert_eq!(node.effort, None);
            assert_eq!(
                muse_effort_entries(&app, workflow_id, step_id),
                ember_effort_entries,
                "{workflow_id}/{step_id} ember effort entries"
            );
        }

        let width = composer_workflow_full_render_width(&mut app, workflow_id);
        {
            let _guard = super::super::guarded_fs::forbid_io();
            let buffer = render_to_buffer(&mut app, width, 30);
            let model_hit =
                composer_workflow_field_hit(&app, step_id, ComposerWorkflowField::Model);
            let effort_hit =
                composer_workflow_field_hit(&app, step_id, ComposerWorkflowField::Effort);
            assert_eq!(buffer_area_text(&buffer, model_hit.area), "muse-ember-1.1");
            assert_eq!(buffer_area_text(&buffer, effort_hit.area), "Auto");

            click_field(&mut app, step_id, ComposerWorkflowField::Effort);
            assert!(matches!(
                &app.composer.popover,
                Some(ComposerPopover::WorkflowEffort {
                    step_id: actual,
                    value,
                    selected_entry: Some(0),
                }) if actual == step_id && value.is_empty()
            ));
            app.handle_composer_popover_key(down);
            app.handle_composer_popover_key(down);
            assert!(matches!(
                app.composer.popover,
                Some(ComposerPopover::WorkflowEffort {
                    selected_entry: Some(2),
                    ..
                })
            ));
            app.handle_composer_popover_key(esc);
            assert!(app.composer.popover.is_none());
            assert_eq!(
                app.workflow_node_override(workflow_id, step_id)
                    .and_then(|node| node.effort.clone()),
                None
            );

            let _ = render_to_buffer(&mut app, width, 30);
            click_field(&mut app, step_id, ComposerWorkflowField::Effort);
            app.handle_composer_popover_key(down);
            app.handle_composer_popover_key(down);
            assert!(matches!(
                app.composer.popover,
                Some(ComposerPopover::WorkflowEffort {
                    selected_entry: Some(2),
                    ..
                })
            ));
        }
        app.handle_composer_popover_key(enter);
        {
            let node = app.workflow_node_override(workflow_id, step_id).unwrap();
            assert_eq!(node.model.as_deref(), Some("muse-ember-1.1"));
            assert_eq!(node.effort.as_deref(), Some("high"));
        }

        let width = composer_workflow_full_render_width(&mut app, workflow_id);
        {
            let _guard = super::super::guarded_fs::forbid_io();
            let buffer = render_to_buffer(&mut app, width, 30);
            let model_hit =
                composer_workflow_field_hit(&app, step_id, ComposerWorkflowField::Model);
            let effort_hit =
                composer_workflow_field_hit(&app, step_id, ComposerWorkflowField::Effort);
            assert_eq!(buffer_area_text(&buffer, model_hit.area), "muse-ember-1.1");
            assert_eq!(buffer_area_text(&buffer, effort_hit.area), "high");

            click_field(&mut app, step_id, ComposerWorkflowField::Effort);
            assert!(matches!(
                &app.composer.popover,
                Some(ComposerPopover::WorkflowEffort {
                    step_id: actual,
                    value,
                    selected_entry: Some(2),
                }) if actual == step_id && value == "high"
            ));
            app.handle_composer_popover_key(up);
            assert!(matches!(
                app.composer.popover,
                Some(ComposerPopover::WorkflowEffort {
                    selected_entry: Some(1),
                    ..
                })
            ));
            app.handle_composer_popover_key(esc);
            assert!(app.composer.popover.is_none());
            {
                let node = app.workflow_node_override(workflow_id, step_id).unwrap();
                assert_eq!(node.model.as_deref(), Some("muse-ember-1.1"));
                assert_eq!(node.effort.as_deref(), Some("high"));
            }

            let _ = render_to_buffer(&mut app, width, 30);
            click_field(&mut app, step_id, ComposerWorkflowField::Model);
            assert!(matches!(
                &app.composer.popover,
                Some(ComposerPopover::WorkflowModel {
                    selected_entry: Some(2),
                    ..
                })
            ));
            app.handle_composer_popover_key(up);
            app.handle_composer_popover_key(up);
            assert!(matches!(
                app.composer.popover,
                Some(ComposerPopover::WorkflowModel {
                    selected_entry: Some(0),
                    ..
                })
            ));
        }
        app.handle_composer_popover_key(enter);
        {
            let node = app.workflow_node_override(workflow_id, step_id).unwrap();
            assert_eq!(node.model, None);
        }
        let width = composer_workflow_full_render_width(&mut app, workflow_id);
        {
            let _guard = super::super::guarded_fs::forbid_io();
            let buffer = render_to_buffer(&mut app, width, 30);
            let model_hit =
                composer_workflow_field_hit(&app, step_id, ComposerWorkflowField::Model);
            assert_eq!(buffer_area_text(&buffer, model_hit.area), "muse-ember-1.1");
        }
    }
}

#[test]
fn workflow_composer_muse_empty_catalogs_keep_automatic_pickers_without_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow_id = app.composer.workflow_id.clone();
    set_muse_workflow_step_profile(&mut app, &workflow_id, "plan", None, None);
    let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    for catalog in [
        HarnessCatalog::default(),
        muse_test_catalog_with_models(vec![], &[], &[]),
    ] {
        app.model_catalog = catalog;
        let entries = muse_model_entries(&app, &workflow_id, "plan");
        assert_eq!(entries.len(), 2, "{entries:?}");
        assert_eq!(entries[0].0, "");
        assert!(entries[0].1.ends_with("Automatic"), "{entries:?}");
        assert_eq!(entries[1].0, "muse-ember-1.1", "{entries:?}");
        let entries = muse_effort_entries(&app, &workflow_id, "plan");
        assert_eq!(entries.len(), 2, "{entries:?}");
        assert_eq!(entries[0].0, "");
        assert!(entries[0].1.ends_with("Automatic"), "{entries:?}");
        assert_eq!(entries[1].0, "max", "{entries:?}");
        let width = composer_workflow_full_render_width(&mut app, &workflow_id);

        let _guard = super::super::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, width, 30);
        let layout = app.composer_workflow_graph_layout(
            &workflow_id,
            &app.workflow_graph_for_id(&workflow_id).unwrap(),
        );
        let node = composer_workflow_node_for_step(&layout, "plan");
        assert_eq!(node.detail, "Muse / muse-ember-1.1 / max");
        let model_hit = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Model);
        let effort_hit = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Effort);
        assert_eq!(buffer_area_text(&buffer, model_hit.area), "muse-ember-1.1");
        assert_eq!(buffer_area_text(&buffer, effort_hit.area), "max");
        assert!(model_hit.area.right() <= effort_hit.area.x);
        assert_profile_field_hits_do_not_overlap(&app);

        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            model_hit.area.x,
            model_hit.area.y,
        ));
        assert!(matches!(
            app.composer.popover,
            Some(ComposerPopover::WorkflowModel {
                ref step_id,
                ref value,
                selected_entry: Some(1),
            }) if step_id == "plan" && value == "muse-ember-1.1"
        ));
        let text = render_to_text(&mut app, width, 30);
        assert!(text.contains("Automatic"), "{text}");
        app.handle_composer_popover_key(esc);
        assert!(app.composer.popover.is_none());

        let _ = render_to_buffer(&mut app, width, 30);
        let effort_hit = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Effort);
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            effort_hit.area.x,
            effort_hit.area.y,
        ));
        assert!(matches!(
            app.composer.popover,
            Some(ComposerPopover::WorkflowEffort {
                ref step_id,
                ref value,
                selected_entry: Some(1),
            }) if step_id == "plan" && value == "max"
        ));
        let text = render_to_text(&mut app, width, 30);
        assert!(text.contains("Automatic"), "{text}");
        app.handle_composer_popover_key(esc);
        assert!(app.composer.popover.is_none());
    }
}

#[test]
fn workflow_composer_muse_inherited_values_and_harness_backed_git() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    app.model_catalog = muse_test_picker_catalog();
    app.forgra_config.harness_profiles.insert(
        "muse-plan-model".to_owned(),
        muse_test_profile(Some("muse-ember-1.1"), None),
    );
    app.forgra_config
        .roles
        .insert(HarnessRole::WorkflowPlan, "muse-plan-model".to_owned());
    app.forgra_config.harness_profiles.insert(
        "muse-git-effort".to_owned(),
        muse_test_profile(None, Some("high")),
    );
    app.forgra_config
        .roles
        .insert(HarnessRole::Git, "muse-git-effort".to_owned());
    app.forgra_config.harness_profiles.insert(
        "muse-ask-both".to_owned(),
        muse_test_profile(Some("muse-wonder-1.0"), Some("high")),
    );
    app.forgra_config
        .roles
        .insert(HarnessRole::WorkflowAsk, "muse-ask-both".to_owned());
    app.forgra_config
        .harness_profiles
        .insert("muse-replan-none".to_owned(), muse_test_profile(None, None));
    app.forgra_config
        .roles
        .insert(HarnessRole::Replan, "muse-replan-none".to_owned());
    expand_workflow_collapsible_steps(&mut app);
    let workflow_id = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let full = app.composer_workflow_graph_layout(&workflow_id, &graph);
    assert_eq!(
        composer_workflow_node_for_step(&full, "plan").detail,
        "Muse / muse-ember-1.1 / Auto"
    );
    assert_eq!(
        composer_workflow_node_for_step(&full, "git").detail,
        "Muse / muse-ember-1.1 / high"
    );
    assert_eq!(
        composer_workflow_node_for_step(&full, "replan").detail,
        "Muse / muse-ember-1.1 / max"
    );
    let content_width = composer_workflow_preview_content_width_for_test(&graph, &full);
    let terminal_width =
        terminal_width_for_composer_workflow_preview_content(&mut app, content_width);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, terminal_width, 30);
        let plan_model = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Model);
        let plan_effort = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Effort);
        let replan_model =
            composer_workflow_field_hit(&app, "replan", ComposerWorkflowField::Model);
        let replan_effort =
            composer_workflow_field_hit(&app, "replan", ComposerWorkflowField::Effort);
        let git_model = composer_workflow_field_hit(&app, "git", ComposerWorkflowField::Model);
        let git_effort = composer_workflow_field_hit(&app, "git", ComposerWorkflowField::Effort);
        assert_eq!(buffer_area_text(&buffer, plan_model.area), "muse-ember-1.1");
        assert_eq!(buffer_area_text(&buffer, plan_effort.area), "Auto");
        assert_eq!(
            buffer_area_text(&buffer, replan_model.area),
            "muse-ember-1.1"
        );
        assert_eq!(buffer_area_text(&buffer, replan_effort.area), "max");
        assert_eq!(buffer_area_text(&buffer, git_model.area), "muse-ember-1.1");
        assert_eq!(buffer_area_text(&buffer, git_effort.area), "high");
        assert_profile_field_hits_do_not_overlap(&app);

        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            git_effort.area.x,
            git_effort.area.y,
        ));
        assert!(matches!(
            &app.composer.popover,
            Some(ComposerPopover::WorkflowEffort {
                step_id,
                value,
                selected_entry: Some(2),
            }) if step_id == "git" && value == "high"
        ));
        let text = render_to_text(&mut app, terminal_width, 30);
        assert!(text.contains("Automatic"), "{text}");
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.composer.popover.is_none());
    }

    app.update_workflow_node_override(&workflow_id, "plan", |node| {
        node.role_selection = Some(crate::task_options::RoleSelection::Manual);
        node.follow_opencode_role = false;
        node.harness = Some(HarnessKind::Muse);
        node.model = None;
        node.effort = Some("low".to_owned());
    });
    let plan = graph.step("plan").unwrap();
    let effective = app.effective_workflow_step_profile(&workflow_id, plan);
    assert_eq!(effective.model.as_deref(), Some("muse-ember-1.1"));
    assert_eq!(effective.effort.as_deref(), Some("low"));
    let full = app.composer_workflow_graph_layout(&workflow_id, &graph);
    assert_eq!(
        composer_workflow_node_for_step(&full, "plan").detail,
        "Muse / muse-ember-1.1 / low"
    );
    let content_width = composer_workflow_preview_content_width_for_test(&graph, &full);
    let terminal_width =
        terminal_width_for_composer_workflow_preview_content(&mut app, content_width);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, terminal_width, 30);
        let plan_model = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Model);
        let plan_effort = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Effort);
        assert_eq!(buffer_area_text(&buffer, plan_model.area), "muse-ember-1.1");
        assert_eq!(buffer_area_text(&buffer, plan_effort.area), "low");
    }

    app.composer.workflow_id = "ask".to_owned();
    app.composer.popover = None;
    let ask_graph = app.workflow_graph_for_id("ask").unwrap();
    let ask_full = app.composer_workflow_graph_layout("ask", &ask_graph);
    assert_eq!(
        composer_workflow_node_for_step(&ask_full, "ask").detail,
        "Muse / muse-wonder-1.0 / high"
    );
    let ask_width = terminal_width_for_composer_workflow_preview_content(
        &mut app,
        composer_workflow_preview_content_width_for_test(&ask_graph, &ask_full),
    );
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, ask_width, 30);
    let ask_model = composer_workflow_field_hit(&app, "ask", ComposerWorkflowField::Model);
    let ask_effort = composer_workflow_field_hit(&app, "ask", ComposerWorkflowField::Effort);
    assert_eq!(buffer_area_text(&buffer, ask_model.area), "muse-wonder-1.0");
    assert_eq!(buffer_area_text(&buffer, ask_effort.area), "high");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        ask_model.area.x,
        ask_model.area.y,
    ));
    assert!(matches!(
        &app.composer.popover,
        Some(ComposerPopover::WorkflowModel {
            step_id,
            value,
            selected_entry: Some(1),
        }) if step_id == "ask" && value == "muse-wonder-1.0"
    ));
    let _ = render_to_buffer(&mut app, ask_width, 30);
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
}

#[test]
fn workflow_composer_muse_mixed_difficulty_profiles_preserve_comparisons() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.model_catalog = muse_test_picker_catalog();
    let workflow_id = app.composer.workflow_id.clone();
    let roles = [
        HarnessRole::ImplementXHigh,
        HarnessRole::ImplementHigh,
        HarnessRole::ImplementMedium,
        HarnessRole::ImplementLow,
    ];
    let set_profiles = |app: &mut TuiApp, profiles: [(&str, Option<&str>, Option<&str>); 4]| {
        for (index, (role, (harness, model, effort))) in roles.into_iter().zip(profiles).enumerate()
        {
            let harness = match harness {
                "muse" => HarnessKind::Muse,
                "opencode" => HarnessKind::OpenCode,
                _ => HarnessKind::Codex,
            };
            let name = format!("muse-mixed-{index}");
            app.forgra_config.harness_profiles.insert(
                name.clone(),
                HarnessProfile {
                    opencode_agent: None,
                    harness,
                    model: model.map(str::to_owned),
                    effort: effort.map(str::to_owned),
                    codex_service_tier: None,
                    codex_sandbox: None,
                    approval_policy: None,
                },
            );
            app.forgra_config.roles.insert(role, name);
        }
    };

    for (profiles, expected_detail, expected_model, expected_effort) in [
        (
            [
                ("muse", None, None),
                ("muse", None, None),
                ("muse", None, None),
                ("muse", None, None),
            ],
            "Muse / muse-ember-1.1 / Max",
            "muse-ember-1.1",
            "Max",
        ),
        (
            [
                ("muse", None, None),
                ("muse", None, None),
                ("muse", Some("muse-ember-1.1"), None),
                ("muse", None, None),
            ],
            "Muse / muse-ember-1.1 / Multiple",
            "muse-ember-1.1",
            "Multiple",
        ),
        (
            [
                ("muse", Some("muse-ember-1.1"), None),
                ("muse", Some("muse-ember-1.1"), Some("high")),
                ("muse", Some("muse-ember-1.1"), Some("high")),
                ("muse", Some("muse-ember-1.1"), Some("high")),
            ],
            "Muse / muse-ember-1.1 / Multiple",
            "muse-ember-1.1",
            "Multiple",
        ),
        (
            [
                ("muse", Some("muse-ember-1.1"), Some("high")),
                ("opencode", Some("muse-ember-1.1"), Some("high")),
                ("opencode", Some("muse-ember-1.1"), Some("high")),
                ("opencode", Some("muse-ember-1.1"), Some("high")),
            ],
            "Multiple / muse-ember-1.1 / High",
            "muse-ember-1.1",
            "High",
        ),
    ] {
        set_profiles(&mut app, profiles);
        let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
        let layout = app.composer_workflow_graph_layout(&workflow_id, &graph);
        assert_eq!(
            composer_workflow_node_for_step(&layout, "implement").detail,
            expected_detail
        );
        let width = terminal_width_for_composer_workflow_preview_content(
            &mut app,
            composer_workflow_preview_content_width_for_test(&graph, &layout),
        );
        let _guard = super::super::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, width, 30);
        let model = composer_workflow_field_hit(&app, "implement", ComposerWorkflowField::Model);
        let effort = composer_workflow_field_hit(&app, "implement", ComposerWorkflowField::Effort);
        assert_eq!(buffer_area_text(&buffer, model.area), expected_model);
        assert_eq!(buffer_area_text(&buffer, effort.area), expected_effort);
        assert_profile_field_hits_do_not_overlap(&app);
    }

    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let plan = graph.step("plan").unwrap();
    let profile =
        |harness: HarnessKind, model: Option<&str>, effort: Option<&str>| HarnessProfile {
            opencode_agent: None,
            harness,
            model: model.map(str::to_owned),
            effort: effort.map(str::to_owned),
            codex_service_tier: None,
            codex_sandbox: None,
            approval_policy: None,
        };
    assert_eq!(
        crate::tui::workflows::workflow_profile_labels(
            plan,
            &[
                profile(HarnessKind::Muse, None, None),
                profile(HarnessKind::OpenCode, None, None),
            ],
            true,
        ),
        ["Multiple".to_owned(), "Auto".to_owned(), "Auto".to_owned()]
    );
    assert_eq!(
        crate::tui::workflows::workflow_profile_labels(
            plan,
            &[
                profile(HarnessKind::Codex, None, None),
                profile(HarnessKind::Muse, None, None),
            ],
            true,
        ),
        ["Multiple".to_owned(), String::new(), String::new()]
    );
    assert_eq!(
        crate::tui::workflows::workflow_profile_labels(
            plan,
            &[
                profile(HarnessKind::Muse, None, Some("high")),
                profile(HarnessKind::OpenCode, Some("muse-ember-1.1"), Some("high")),
            ],
            true,
        ),
        [
            "Multiple".to_owned(),
            "Multiple".to_owned(),
            "High".to_owned(),
        ]
    );
}

#[test]
fn workflow_composer_muse_collapsed_replan_refactor_menus_and_expansion_without_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    app.model_catalog = muse_test_picker_catalog();
    let workflow_id = app.composer.workflow_id.clone();
    for step in ["replan", "refactor"] {
        set_muse_workflow_step_profile(&mut app, &workflow_id, step, None, None);
    }
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    let _guard = super::super::guarded_fs::forbid_io();
    for step in ["replan", "refactor"] {
        let buffer = render_to_buffer(&mut app, 300, 30);
        let preview = app.layout.composer_workflow_preview_area.unwrap();
        let layout =
            app.composer_workflow_graph_layout_for_preview(&workflow_id, &graph, preview.width);
        let node = composer_workflow_node_for_step(&layout, step);
        assert!(node.collapsed && !node.disabled);
        assert!(node.detail_segments.is_empty());
        assert!(
            app.layout
                .composer_workflow_field_hits
                .iter()
                .all(|hit| hit.step_id != step
                    || matches!(
                        hit.field,
                        ComposerWorkflowField::Difficulty | ComposerWorkflowField::Automation
                    ))
        );
        let entries = app.composer_workflow_title_menu_entries_for_step_id(step);
        let debug = format!("{entries:?}");
        assert!(debug.contains("Harness: Muse"), "{step}: {debug}");
        assert!(debug.contains("Model: muse-ember-1.1"), "{step}: {debug}");
        assert!(debug.contains("Effort: max"), "{step}: {debug}");

        let title = composer_workflow_title_hit(&app, step);
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            title.area.x,
            title.area.y,
        ));
        let menu = render_to_text(&mut app, 300, 30);
        assert!(menu.contains("Harness: Muse"), "{step}: {menu}");
        assert!(menu.contains("Model: muse-ember-1.1"), "{step}: {menu}");
        assert!(menu.contains("Effort: max"), "{step}: {menu}");
        let model_entry = popover_hit(&app, |kind| {
            matches!(kind, PopoverHitKind::ComposerWorkflowTitleMenuEntry(1))
        });
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            model_entry.area.x,
            model_entry.area.y,
        ));
        assert!(matches!(
            &app.composer.popover,
            Some(ComposerPopover::WorkflowModel {
                step_id,
                value,
                selected_entry: Some(2),
            }) if step_id == step && value == "muse-ember-1.1"
        ));
        let picker = render_to_text(&mut app, 300, 30);
        assert!(picker.contains("Automatic"), "{step}: {picker}");
        app.handle_composer_popover_key(esc);
        assert!(app.composer.popover.is_none());

        let _ = render_to_buffer(&mut app, 300, 30);
        let title = composer_workflow_title_hit(&app, step);
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            title.area.x,
            title.area.y,
        ));
        let _ = render_to_text(&mut app, 300, 30);
        let effort_entry = popover_hit(&app, |kind| {
            matches!(kind, PopoverHitKind::ComposerWorkflowTitleMenuEntry(2))
        });
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            effort_entry.area.x,
            effort_entry.area.y,
        ));
        assert!(matches!(
            &app.composer.popover,
            Some(ComposerPopover::WorkflowEffort {
                step_id,
                value,
                selected_entry: Some(3),
            }) if step_id == step && value == "max"
        ));
        let picker = render_to_text(&mut app, 300, 30);
        assert!(picker.contains("Automatic"), "{step}: {picker}");
        app.handle_composer_popover_key(esc);
        assert!(app.composer.popover.is_none());
        let _ = buffer;
    }

    expand_workflow_collapsible_steps(&mut app);
    let width = composer_workflow_full_render_width(&mut app, &workflow_id);
    let buffer = render_to_buffer(&mut app, width, 30);
    let preview = app.layout.composer_workflow_preview_area.unwrap();
    let layout =
        app.composer_workflow_graph_layout_for_preview(&workflow_id, &graph, preview.width);
    for step in ["replan", "refactor"] {
        let node = composer_workflow_node_for_step(&layout, step);
        assert!(!node.collapsed && !node.disabled);
        let model = composer_workflow_field_hit(&app, step, ComposerWorkflowField::Model);
        let effort = composer_workflow_field_hit(&app, step, ComposerWorkflowField::Effort);
        assert_eq!(buffer_area_text(&buffer, model.area), "muse-ember-1.1");
        assert_eq!(buffer_area_text(&buffer, effort.area), "max");
        let entries = app.composer_workflow_title_menu_entries_for_step_id(step);
        let debug = format!("{entries:?}");
        assert!(!debug.contains("Harness:"), "{step}: {debug}");
        assert!(!debug.contains("Model:"), "{step}: {debug}");
        assert!(!debug.contains("Effort:"), "{step}: {debug}");
    }
}

#[test]
fn workflow_composer_muse_disabled_steps_keep_restrictions_without_io() {
    use crate::harness_config::RefactorMinimum;
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.model_catalog = muse_test_picker_catalog();
    let workflow_id = app.composer.workflow_id.clone();
    for step in ["replan", "refactor", "review"] {
        set_muse_workflow_step_profile(&mut app, &workflow_id, step, None, None);
    }
    app.forgra_config.replan.minimum_difficulty = RefactorMinimum::Disabled;
    app.forgra_config.refactor.minimum_difficulty = RefactorMinimum::Disabled;
    app.forgra_config.review.minimum_impact = ReviewMinimum::Disabled;
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 300, 30);
    let full = app.composer_workflow_graph_layout(&workflow_id, &graph);
    let review = composer_workflow_node_for_step(&full, "review");
    assert!(review.disabled && !review.collapsed);
    assert_eq!(review.detail, "Disabled");
    assert!(review.detail_segments.is_empty());
    assert!(
        app.layout
            .composer_workflow_field_hits
            .iter()
            .all(|hit| hit.step_id != "review"
                || matches!(
                    hit.field,
                    ComposerWorkflowField::Difficulty | ComposerWorkflowField::Automation
                ))
    );
    assert!(
        app.layout
            .composer_workflow_title_hits
            .iter()
            .all(|hit| hit.step_id != "review")
    );
    assert!(
        app.composer_workflow_title_menu_entries_for_step_id("review")
            .is_empty()
    );
    let review_step = graph.step("review").unwrap();
    assert!(
        app.workflow_model_entries_for_step(&workflow_id, review_step)
            .is_empty()
    );
    assert!(
        app.workflow_effort_entries_for_step(&workflow_id, review_step)
            .is_empty()
    );
    let _ = buffer;

    for expanded in [false, true] {
        app.replan_expanded = expanded;
        app.refactor_expanded = expanded;
        let _ = render_to_buffer(&mut app, 300, 30);
        let full = app.composer_workflow_graph_layout(&workflow_id, &graph);
        for step in ["replan", "refactor"] {
            let full_node = composer_workflow_node_for_step(&full, step);
            assert!(full_node.disabled);
            if expanded {
                assert_eq!(full_node.detail, "Muse / muse-ember-1.1 / max");
                assert!(!full_node.detail_segments.is_empty());
            } else {
                assert!(full_node.collapsed);
                assert!(full_node.detail.contains("Disabled"));
                assert!(full_node.detail_segments.is_empty());
            }
            assert!(
                app.layout.composer_workflow_field_hits.iter().all(
                    |hit| hit.step_id != step || hit.field == ComposerWorkflowField::Difficulty
                )
            );
            assert!(
                app.layout
                    .composer_workflow_title_hits
                    .iter()
                    .all(|hit| hit.step_id != step)
            );
            assert!(
                app.composer_workflow_title_menu_entries_for_step_id(step)
                    .is_empty()
            );
            let step = graph.step(step).unwrap();
            assert!(
                app.workflow_model_entries_for_step(&workflow_id, step)
                    .is_empty()
            );
            assert!(
                app.workflow_effort_entries_for_step(&workflow_id, step)
                    .is_empty()
            );
        }
    }
}

#[test]
fn workflow_composer_muse_narrow_horizontal_scroll_reveals_fields_without_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.model_catalog = muse_test_picker_catalog();
    let workflow_id = app.composer.workflow_id.clone();
    for (target_workflow, step) in MUSE_TEST_EDITABLE_TARGETS {
        if target_workflow == workflow_id {
            set_muse_workflow_step_profile(&mut app, &workflow_id, step, None, None);
        }
    }
    expand_workflow_collapsible_steps(&mut app);
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let minimal = app
        .composer_workflow_layout_resolver(&workflow_id, &graph)
        .layout(
            &graph,
            &vec![ComposerWorkflowLabelDensity::Minimal; graph.steps().len()],
        );
    let minimal_width = composer_workflow_preview_content_width_for_test(&graph, &minimal);
    let preview_content_width = minimal_width.saturating_sub(30).max(40);
    let render_width =
        terminal_width_for_composer_workflow_preview_content(&mut app, preview_content_width);
    app.reconcile_side_panel(render_width);
    app.set_side_panel_visible(true);
    let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    let _guard = super::super::guarded_fs::forbid_io();
    let initial = render_to_buffer(&mut app, render_width, 30);
    let preview = app.layout.composer_workflow_preview_area.unwrap();
    assert!(minimal_width > usize::from(preview.width));
    assert_eq!(app.composer.workflow_preview_scroll_x, 0);
    let initial_strip = buffer_area_text(&initial, preview);
    assert!(initial_strip.contains("PLAN"), "{initial_strip}");
    assert!(!initial_strip.contains("GIT"), "{initial_strip}");
    let plan_model = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Model);
    let plan_effort = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Effort);
    assert_eq!(
        buffer_area_text(&initial, plan_model.area),
        "muse-ember-1.1"
    );
    assert_eq!(buffer_area_text(&initial, plan_effort.area), "max");
    let hidden_entries = format!(
        "{:?}",
        app.composer_workflow_title_menu_entries_for_step_id("git")
    );
    assert!(hidden_entries.contains("Harness: Muse"), "{hidden_entries}");
    assert!(
        hidden_entries.contains("Model: muse-ember-1.1"),
        "{hidden_entries}"
    );
    assert!(hidden_entries.contains("Effort: max"), "{hidden_entries}");
    assert!(
        app.layout
            .composer_workflow_field_hits
            .iter()
            .all(|hit| hit.step_id != "git")
    );

    for _ in 0..60 {
        app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, preview.x, preview.y));
    }
    let scrolled = render_to_buffer(&mut app, render_width, 30);
    let preview = app.layout.composer_workflow_preview_area.unwrap();
    assert!(app.composer.workflow_preview_scroll_x > 0);
    let scrolled_strip = buffer_area_text(&scrolled, preview);
    assert!(scrolled_strip.contains("GIT"), "{scrolled_strip}");
    let git_model = composer_workflow_field_hit(&app, "git", ComposerWorkflowField::Model);
    let git_effort = composer_workflow_field_hit(&app, "git", ComposerWorkflowField::Effort);
    assert_eq!(
        buffer_area_text(&scrolled, git_model.area),
        "muse-ember-1.1"
    );
    assert_eq!(buffer_area_text(&scrolled, git_effort.area), "max");
    assert_profile_field_hits_do_not_overlap(&app);

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        git_model.area.x,
        git_model.area.y,
    ));
    assert!(matches!(
        &app.composer.popover,
        Some(ComposerPopover::WorkflowModel {
            step_id,
            value,
            selected_entry: Some(2),
        }) if step_id == "git" && value == "muse-ember-1.1"
    ));
    let picker = render_to_text(&mut app, render_width, 30);
    assert!(picker.contains("Automatic"), "{picker}");
    app.handle_composer_popover_key(esc);
    assert!(app.composer.popover.is_none());
}

#[test]
fn workflow_composer_muse_clipped_field_hits_remain_clickable_without_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.model_catalog = muse_test_picker_catalog();
    let workflow_id = app.composer.workflow_id.clone();
    set_muse_workflow_step_profile(&mut app, &workflow_id, "plan", None, None);
    let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    let _guard = super::super::guarded_fs::forbid_io();
    for (field, expected_popover, expected_clipped) in [
        (ComposerWorkflowField::Model, 0usize, "1"),
        (ComposerWorkflowField::Effort, 1usize, "x"),
    ] {
        app.composer.workflow_preview_scroll_x = 0;
        let _ = render_to_buffer(&mut app, 48, 30);
        let preview = app.layout.composer_workflow_preview_area.unwrap();
        let hit = composer_workflow_field_hit(&app, "plan", field).area;
        let last_column =
            app.composer.workflow_preview_scroll_x + usize::from(hit.right() - preview.x) - 1;
        app.scroll_composer_workflow_preview(1);
        app.composer.workflow_preview_scroll_x = last_column;
        let buffer = render_to_buffer(&mut app, 48, 30);
        let preview = app.layout.composer_workflow_preview_area.unwrap();
        let clipped = composer_workflow_field_hit(&app, "plan", field).area;
        assert_eq!(clipped, Rect::new(preview.x, hit.y, 1, 1), "{field:?}");
        assert_eq!(
            buffer_area_text(&buffer, clipped),
            expected_clipped,
            "{field:?}"
        );
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            clipped.x,
            clipped.y,
        ));
        match expected_popover {
            0 => assert!(matches!(
                &app.composer.popover,
                Some(ComposerPopover::WorkflowModel {
                    step_id,
                    value,
                    selected_entry: Some(2),
                }) if step_id == "plan" && value == "muse-ember-1.1"
            )),
            _ => assert!(matches!(
                &app.composer.popover,
                Some(ComposerPopover::WorkflowEffort {
                    step_id,
                    value,
                    selected_entry: Some(3),
                }) if step_id == "plan" && value == "max"
            )),
        }
        let _ = render_to_buffer(&mut app, 48, 30);
        app.handle_composer_popover_key(esc);
        assert!(app.composer.popover.is_none());
    }
}

#[test]
fn workflow_composer_muse_cold_warm_typing_resize_and_picker_navigation_without_io() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.model_catalog = muse_test_picker_catalog();
    let workflow_id = app.composer.workflow_id.clone();
    set_muse_workflow_step_profile(&mut app, &workflow_id, "plan", None, None);
    set_muse_workflow_step_profile(
        &mut app,
        &workflow_id,
        "git",
        Some("muse-ember-1.1"),
        Some("high"),
    );
    expand_workflow_collapsible_steps(&mut app);
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    let _guard = super::super::guarded_fs::forbid_io();
    let width = composer_workflow_full_render_width(&mut app, &workflow_id);
    let cold = render_to_text(&mut app, width, 30);
    let warm = render_to_text(&mut app, width, 30);
    assert_eq!(cold, warm);
    assert!(cold.contains("Muse"), "{cold}");
    assert!(cold.contains("muse-ember-1.1"), "{cold}");
    assert!(cold.contains("max"), "{cold}");

    app.handle_key(
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    let _ = render_to_text(&mut app, width, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    let _ = render_to_text(&mut app, width, 30);
    assert_eq!(app.composer.prompt, "ab");

    for resize_width in [width, 140, 80, 140, width] {
        let first = render_to_text(&mut app, resize_width, 30);
        let second = render_to_text(&mut app, resize_width, 30);
        assert_eq!(first, second, "resize {resize_width}");
        assert_eq!(app.composer.prompt, "ab");
        assert_profile_field_hits_do_not_overlap(&app);
    }
    assert!(app.composer.popover.is_none());

    let _ = render_to_buffer(&mut app, width, 30);
    let model_hit = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Model);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        model_hit.area.x,
        model_hit.area.y,
    ));
    assert!(matches!(
        &app.composer.popover,
        Some(ComposerPopover::WorkflowModel {
            step_id,
            value,
            selected_entry: Some(2),
        }) if step_id == "plan" && value == "muse-ember-1.1"
    ));
    let picker = render_to_text(&mut app, width, 30);
    assert!(picker.contains("Automatic"), "{picker}");
    let down = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
    let up = KeyEvent::new(KeyCode::Up, KeyModifiers::NONE);
    app.handle_composer_popover_key(down);
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowModel {
            selected_entry: Some(2),
            ..
        })
    ));
    app.handle_composer_popover_key(up);
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowModel {
            selected_entry: Some(1),
            ..
        })
    ));
    app.handle_composer_popover_key(esc);
    assert!(app.composer.popover.is_none());

    let _ = render_to_buffer(&mut app, width, 30);
    let effort_hit = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Effort);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        effort_hit.area.x,
        effort_hit.area.y,
    ));
    assert!(matches!(
        &app.composer.popover,
        Some(ComposerPopover::WorkflowEffort {
            step_id,
            value,
            selected_entry: Some(3),
        }) if step_id == "plan" && value == "max"
    ));
    app.handle_composer_popover_key(down);
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowEffort {
            selected_entry: Some(3),
            ..
        })
    ));
    app.handle_composer_popover_key(up);
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowEffort {
            selected_entry: Some(2),
            ..
        })
    ));
    app.handle_composer_popover_key(esc);
    assert!(app.composer.popover.is_none());
    {
        let node = app.workflow_node_override(&workflow_id, "plan").unwrap();
        assert_eq!(node.model, None);
        assert_eq!(node.effort, None);
    }

    app.handle_key(
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    let _ = render_to_text(&mut app, width, 30);
    assert_eq!(app.composer.prompt, "abc");
}

fn muse_config_json(root: &Utf8Path) -> serde_json::Value {
    serde_json::from_str(&fs::read_to_string(tui_config_path(root)).unwrap()).unwrap()
}

fn muse_reset_override_file(root: &Utf8Path) {
    let path = tui_config_path(root);
    if path.exists() {
        fs::remove_file(path).unwrap();
    }
}

fn muse_difficulty_role_selection(
    workflow_id: &str,
    step_id: &str,
) -> Option<crate::task_options::RoleSelection> {
    (workflow_id == "plan_implement_review" && matches!(step_id, "implement" | "review"))
        .then_some(crate::task_options::RoleSelection::Manual)
}

fn muse_set_persisted_step_profile(
    app: &mut TuiApp,
    workflow_id: &str,
    step_id: &str,
    model: Option<&str>,
    effort: Option<&str>,
) {
    let role_selection = muse_difficulty_role_selection(workflow_id, step_id);
    app.update_workflow_node_override(workflow_id, step_id, |node| {
        node.role_selection = role_selection;
        node.follow_opencode_role = false;
        node.harness = Some(HarnessKind::Muse);
        node.model = model.map(str::to_owned);
        node.effort = effort.map(str::to_owned);
    });
}

fn muse_install_role_inheritance(
    config: &mut crate::harness_config::ForgraConfig,
    model: &str,
    effort: &str,
) {
    let name = "muse-inherited-role".to_owned();
    config.harness_profiles.insert(
        name.clone(),
        HarnessProfile {
            opencode_agent: None,
            harness: HarnessKind::Muse,
            model: Some(model.to_owned()),
            effort: Some(effort.to_owned()),
            codex_service_tier: None,
            codex_sandbox: None,
            approval_policy: None,
        },
    );
    for role in [
        HarnessRole::WorkflowPlan,
        HarnessRole::Replan,
        HarnessRole::ImplementMedium,
        HarnessRole::Refactor,
        HarnessRole::ReviewHigh,
        HarnessRole::Git,
        HarnessRole::WorkflowAsk,
    ] {
        config.roles.insert(role, name.clone());
    }
}

fn muse_resolved_options(
    app: &TuiApp,
    workflow_id: &str,
    step_id: &str,
) -> (HarnessKind, HarnessOptions) {
    let graph = app.workflow_graph_for_id(workflow_id).unwrap();
    let step = graph.step(step_id).unwrap();
    crate::task_runner::resolved_step_harness_options(
        step,
        step.harness_role.map(HarnessRole::manual_profile),
        &app.workflow_options(workflow_id),
        &app.forgra_config,
        &app.model_catalog,
    )
}

fn muse_open_workflow_field(
    app: &mut TuiApp,
    workflow_id: &str,
    step_id: &str,
    field: ComposerWorkflowField,
) {
    app.composer.workflow_id = workflow_id.to_owned();
    app.composer.popover = None;
    expand_workflow_collapsible_steps(app);
    let width = composer_workflow_full_render_width(app, workflow_id);
    let _ = render_to_buffer(app, width, 30);
    let hit = composer_workflow_field_hit(app, step_id, field);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert!(
        app.composer.popover.is_some(),
        "field {field:?} did not open for {workflow_id}/{step_id}"
    );
}

fn muse_select_harness(app: &mut TuiApp, workflow_id: &str, step_id: &str, use_mouse: bool) {
    muse_select_harness_kind(app, workflow_id, step_id, HarnessKind::Muse, use_mouse);
}

fn muse_select_harness_kind(
    app: &mut TuiApp,
    workflow_id: &str,
    step_id: &str,
    harness: HarnessKind,
    use_mouse: bool,
) {
    muse_open_workflow_field(app, workflow_id, step_id, ComposerWorkflowField::Harness);
    let width = composer_workflow_full_render_width(app, workflow_id);
    let index = settings_harness_entries()
        .iter()
        .position(|candidate| *candidate == harness)
        .unwrap_or_else(|| panic!("missing harness entry {harness:?}"));
    if use_mouse {
        let _ = render_to_buffer(app, width, 30);
        let entry = popover_hit(
            app,
            |kind| matches!(kind, PopoverHitKind::ComposerWorkflowHarnessEntry(hit) if *hit == index),
        );
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            entry.area.x,
            entry.area.y,
        ));
    } else {
        for _ in 0..settings_harness_entries().len() {
            match &app.composer.popover {
                Some(ComposerPopover::WorkflowHarness { selected, .. }) if *selected == index => {
                    break;
                }
                Some(ComposerPopover::WorkflowHarness { selected, .. }) => {
                    let code = if *selected < index {
                        KeyCode::Down
                    } else {
                        KeyCode::Up
                    };
                    app.handle_composer_popover_key(KeyEvent::new(code, KeyModifiers::NONE));
                }
                _ => panic!("workflow harness picker is not open"),
            }
        }
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    }
    assert!(app.composer.popover.is_none());
}

fn muse_select_model_entry(
    app: &mut TuiApp,
    workflow_id: &str,
    step_id: &str,
    value: &str,
    use_mouse: bool,
) {
    muse_open_workflow_field(app, workflow_id, step_id, ComposerWorkflowField::Model);
    let entries = muse_model_entries(app, workflow_id, step_id);
    let index = entries
        .iter()
        .position(|(entry, _)| entry == value)
        .unwrap_or_else(|| panic!("missing model {value:?} in {entries:?}"));
    let width = composer_workflow_full_render_width(app, workflow_id);
    if use_mouse {
        let _ = render_to_buffer(app, width, 30);
        let hit = popover_hit(
            app,
            |kind| matches!(kind, PopoverHitKind::ComposerWorkflowModelEntry(i) if *i == index),
        );
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ));
    } else {
        for _ in 0..entries.len() * 2 + 4 {
            let current = match &app.composer.popover {
                Some(ComposerPopover::WorkflowModel { selected_entry, .. }) => *selected_entry,
                _ => panic!("workflow model picker is not open"),
            };
            if current == Some(index) {
                break;
            }
            let code = match current {
                Some(current) if current > index => KeyCode::Up,
                None if index + 1 == entries.len() && index > 0 => KeyCode::Up,
                _ => KeyCode::Down,
            };
            app.handle_composer_popover_key(KeyEvent::new(code, KeyModifiers::NONE));
        }
        assert!(matches!(
            &app.composer.popover,
            Some(ComposerPopover::WorkflowModel {
                selected_entry: Some(selected),
                ..
            }) if *selected == index
        ));
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    }
    assert!(app.composer.popover.is_none());
}

fn muse_select_effort_entry(
    app: &mut TuiApp,
    workflow_id: &str,
    step_id: &str,
    value: &str,
    use_mouse: bool,
) {
    muse_open_workflow_field(app, workflow_id, step_id, ComposerWorkflowField::Effort);
    let entries = muse_effort_entries(app, workflow_id, step_id);
    let index = entries
        .iter()
        .position(|(entry, _)| entry == value)
        .unwrap_or_else(|| panic!("missing effort {value:?} in {entries:?}"));
    let width = composer_workflow_full_render_width(app, workflow_id);
    if use_mouse {
        let _ = render_to_buffer(app, width, 30);
        let hit = popover_hit(
            app,
            |kind| matches!(kind, PopoverHitKind::ComposerWorkflowEffortEntry(i) if *i == index),
        );
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ));
    } else {
        for _ in 0..entries.len() * 2 + 4 {
            let current = match &app.composer.popover {
                Some(ComposerPopover::WorkflowEffort { selected_entry, .. }) => *selected_entry,
                _ => panic!("workflow effort picker is not open"),
            };
            if current == Some(index) {
                break;
            }
            let code = match current {
                Some(current) if current > index => KeyCode::Up,
                None if index + 1 == entries.len() && index > 0 => KeyCode::Up,
                _ => KeyCode::Down,
            };
            app.handle_composer_popover_key(KeyEvent::new(code, KeyModifiers::NONE));
        }
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    }
    assert!(app.composer.popover.is_none());
}

fn muse_type_custom_model(
    app: &mut TuiApp,
    workflow_id: &str,
    step_id: &str,
    text: &str,
    confirm: bool,
) {
    muse_open_workflow_field(app, workflow_id, step_id, ComposerWorkflowField::Model);
    let value_len = match &app.composer.popover {
        Some(ComposerPopover::WorkflowModel { value, .. }) => value.chars().count(),
        _ => panic!("workflow model picker is not open"),
    };
    for _ in 0..value_len {
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
    }
    for ch in text.chars() {
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
    }
    let code = if confirm {
        KeyCode::Enter
    } else {
        KeyCode::Esc
    };
    app.handle_composer_popover_key(KeyEvent::new(code, KeyModifiers::NONE));
    assert!(app.composer.popover.is_none());
}

#[test]
fn workflow_composer_muse_harness_entry_apply_defaults_mouse_keyboard_all_steps() {
    for (label, catalog, expected_model, expected_effort) in [
        (
            "confirmed max",
            muse_test_picker_catalog(),
            Some("muse-ember-1.1"),
            Some("max"),
        ),
        (
            "available without confirmed max",
            muse_test_catalog_with_models(
                vec![muse_test_model(
                    "muse-ember-1.1",
                    &["low", "medium"],
                    Some("low"),
                    false,
                )],
                &["muse-ember-1.1"],
                &["max"],
            ),
            Some("muse-ember-1.1"),
            None,
        ),
    ] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root.clone());
        app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
        app.model_catalog = catalog;
        for (index, (workflow_id, step_id)) in MUSE_TEST_EDITABLE_TARGETS.iter().enumerate() {
            for use_mouse in [true, false] {
                app.workflow_overrides.clear();
                muse_reset_override_file(&root);
                app.update_workflow_node_override(workflow_id, step_id, |node| {
                    node.approval_policy = Some(ApprovalPolicy::Auto);
                    node.skill = Some(StepSkillOverride::Skill("kept-skill".into()));
                    node.automation = Some(StepAutomationMode::Automatic);
                });
                muse_select_harness(&mut app, workflow_id, step_id, use_mouse);
                let node = app.workflow_node_override(workflow_id, step_id).unwrap();
                assert_eq!(
                    node.role_selection,
                    muse_difficulty_role_selection(workflow_id, step_id),
                    "{label} {workflow_id}/{step_id} mouse={use_mouse}"
                );
                assert_eq!(node.harness, Some(HarnessKind::Muse));
                assert_eq!(
                    node.model.as_deref(),
                    expected_model,
                    "{label} {workflow_id}/{step_id} mouse={use_mouse}"
                );
                assert_eq!(
                    node.effort.as_deref(),
                    expected_effort,
                    "{label} {workflow_id}/{step_id} mouse={use_mouse}"
                );
                assert!(!node.follow_opencode_role);
                assert_eq!(node.codex_service_tier, None);
                assert_eq!(node.approval_policy, Some(ApprovalPolicy::Auto));
                assert_eq!(
                    node.skill,
                    Some(StepSkillOverride::Skill("kept-skill".into()))
                );
                assert_eq!(node.automation, Some(StepAutomationMode::Automatic));

                let saved = muse_config_json(&root);
                let step_json = &saved["workflow_overrides"][workflow_id][step_id];
                match muse_difficulty_role_selection(workflow_id, step_id) {
                    Some(_) => assert_eq!(step_json["role_selection"], json!("manual")),
                    None => assert!(step_json.get("role_selection").is_none(), "{step_json}"),
                }
                assert_eq!(step_json["harness"], json!("muse"));
                assert_eq!(step_json["model"], json!(expected_model));
                match expected_effort {
                    Some(effort) => assert_eq!(step_json["effort"], json!(effort)),
                    None => assert!(step_json.get("effort").is_none(), "{step_json}"),
                }
                assert_eq!(step_json["approval_policy"], json!("auto"));
                assert_eq!(step_json["skill"], json!("kept-skill"));
                assert_eq!(step_json["automation"], json!("auto"));

                let (harness, options) = muse_resolved_options(&app, workflow_id, step_id);
                assert_eq!(harness, HarnessKind::Muse);
                assert_eq!(options.model.as_deref(), expected_model);
                assert_eq!(options.effort.as_deref(), expected_effort);
                let graph = app.workflow_graph_for_id(workflow_id).unwrap();
                let step = graph.step(step_id).unwrap();
                let effective = app.effective_workflow_step_profile(workflow_id, step);
                assert_eq!(effective.harness, HarnessKind::Muse);
                assert_eq!(effective.model.as_deref(), expected_model);
                assert_eq!(effective.effort.as_deref(), expected_effort);

                if use_mouse && index % 2 == 0 {
                    let restarted = test_app(root.clone());
                    let node = restarted
                        .workflow_node_override(workflow_id, step_id)
                        .unwrap();
                    assert_eq!(
                        node.role_selection,
                        muse_difficulty_role_selection(workflow_id, step_id)
                    );
                    assert_eq!(node.harness, Some(HarnessKind::Muse));
                    assert_eq!(node.model.as_deref(), expected_model);
                    assert_eq!(node.effort.as_deref(), expected_effort);
                    assert_eq!(node.approval_policy, Some(ApprovalPolicy::Auto));
                    assert_eq!(
                        node.skill,
                        Some(StepSkillOverride::Skill("kept-skill".into()))
                    );
                    assert_eq!(node.automation, Some(StepAutomationMode::Automatic));
                }
            }
        }
    }
}

#[test]
fn workflow_composer_muse_missing_ember_clears_overrides_and_inherits_role() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    app.model_catalog = muse_test_catalog_with_models(
        vec![muse_test_model(
            "muse-wonder-1.0",
            &["low", "high"],
            Some("high"),
            true,
        )],
        &["muse-wonder-1.0"],
        &["high"],
    );
    muse_install_role_inheritance(
        &mut app.forgra_config,
        "role-muse-model",
        "role-muse-effort",
    );
    for (index, (workflow_id, step_id)) in MUSE_TEST_EDITABLE_TARGETS.iter().enumerate() {
        app.workflow_overrides.clear();
        muse_reset_override_file(&root);
        let role_selection = muse_difficulty_role_selection(workflow_id, step_id);
        app.update_workflow_node_override(workflow_id, step_id, |node| {
            node.role_selection = role_selection;
            node.follow_opencode_role = false;
            node.harness = Some(HarnessKind::Codex);
            node.model = Some("stale-model".into());
            node.effort = Some("stale-effort".into());
            node.approval_policy = Some(ApprovalPolicy::Auto);
        });
        muse_select_harness(&mut app, workflow_id, step_id, index % 2 == 0);
        let node = app.workflow_node_override(workflow_id, step_id).unwrap();
        assert_eq!(node.role_selection, role_selection);
        assert_eq!(node.harness, Some(HarnessKind::Muse));
        assert_eq!(node.model, None, "{workflow_id}/{step_id}");
        assert_eq!(node.effort, None, "{workflow_id}/{step_id}");
        assert_eq!(node.approval_policy, Some(ApprovalPolicy::Auto));

        let saved = muse_config_json(&root);
        let step_json = &saved["workflow_overrides"][workflow_id][step_id];
        assert_eq!(step_json["harness"], json!("muse"));
        assert!(step_json.get("model").is_none(), "{step_json}");
        assert!(step_json.get("effort").is_none(), "{step_json}");
        assert_eq!(step_json["approval_policy"], json!("auto"));

        let graph = app.workflow_graph_for_id(workflow_id).unwrap();
        let step = graph.step(step_id).unwrap();
        let effective = app.effective_workflow_step_profile(workflow_id, step);
        assert_eq!(effective.harness, HarnessKind::Muse);
        assert_eq!(effective.model.as_deref(), Some("role-muse-model"));
        assert_eq!(effective.effort.as_deref(), Some("role-muse-effort"));
        let (harness, options) = muse_resolved_options(&app, workflow_id, step_id);
        assert_eq!(harness, HarnessKind::Muse);
        assert_eq!(options.model.as_deref(), Some("role-muse-model"));
        assert_eq!(options.effort.as_deref(), Some("role-muse-effort"));
    }
}

#[test]
fn workflow_composer_muse_target_catalog_defaults_and_unavailable_inheritance() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let target = root.join("target");
    let second = root.join("second");
    fs::create_dir_all(&target).unwrap();
    fs::create_dir_all(&second).unwrap();
    app.model_catalog = muse_test_catalog_with_models(
        vec![muse_test_model(
            "muse-ember-1.1",
            &["low"],
            Some("low"),
            false,
        )],
        &["muse-ember-1.1"],
        &[],
    );
    let target_catalog = muse_test_catalog_with_models(
        vec![muse_test_model(
            "muse-ember-1.1",
            &["low", "high", "max"],
            Some("low"),
            false,
        )],
        &["muse-ember-1.1"],
        &[],
    );
    app.workflow_target_git_root = Some(target.clone());
    app.workflow_target_settings_cache = Some(CachedWorkflowTargetSettings {
        root: target.clone(),
        config: Default::default(),
        catalog: target_catalog,
    });
    muse_select_harness(&mut app, "plan_implement_review", "plan", true);
    let node = app
        .workflow_node_override("plan_implement_review", "plan")
        .unwrap();
    assert_eq!(node.harness, Some(HarnessKind::Muse));
    assert_eq!(node.model.as_deref(), Some("muse-ember-1.1"));
    assert_eq!(node.effort.as_deref(), Some("max"));
    let graph = app.workflow_graph_for_id("plan_implement_review").unwrap();
    let step = graph.step("plan").unwrap();
    let options = app.workflow_options("plan_implement_review");
    let cache = app.workflow_target_settings_cache.as_ref().unwrap();
    let (harness, resolved) = crate::task_runner::resolved_step_harness_options(
        step,
        step.harness_role.map(HarnessRole::manual_profile),
        &options,
        &cache.config,
        &cache.catalog,
    );
    assert_eq!(harness, HarnessKind::Muse);
    assert_eq!(resolved.model.as_deref(), Some("muse-ember-1.1"));
    assert_eq!(resolved.effort.as_deref(), Some("max"));

    let mut inherited_config = crate::harness_config::ForgraConfig::default();
    muse_install_role_inheritance(&mut inherited_config, "role-muse-model", "role-muse-effort");
    let empty_catalog = muse_test_catalog_with_models(
        vec![muse_test_model(
            "muse-wonder-1.0",
            &["high"],
            Some("high"),
            true,
        )],
        &["muse-wonder-1.0"],
        &["high"],
    );
    app.model_catalog = muse_test_picker_catalog();
    app.workflow_target_git_root = Some(second.clone());
    app.workflow_target_settings_cache = Some(CachedWorkflowTargetSettings {
        root: second,
        config: inherited_config,
        catalog: empty_catalog,
    });
    app.update_workflow_node_override("plan_implement_review", "plan", |node| {
        node.role_selection = None;
        node.harness = Some(HarnessKind::Codex);
        node.model = Some("stale-model".into());
        node.effort = Some("stale-effort".into());
    });
    muse_select_harness(&mut app, "plan_implement_review", "plan", false);
    let node = app
        .workflow_node_override("plan_implement_review", "plan")
        .unwrap();
    assert_eq!(node.harness, Some(HarnessKind::Muse));
    assert_eq!(node.model, None);
    assert_eq!(node.effort, None);
    let profiles = app.workflow_preview_profiles("plan_implement_review");
    let effective = profiles.display_profile(step);
    assert_eq!(effective.harness, HarnessKind::Muse);
    assert_eq!(effective.model.as_deref(), Some("role-muse-model"));
    assert_eq!(effective.effort.as_deref(), Some("role-muse-effort"));
}

#[test]
fn workflow_composer_muse_reselect_preserves_choices_and_automatic_switches_manual() {
    use crate::task_options::RoleSelection;

    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    app.model_catalog = muse_test_picker_catalog();
    muse_install_role_inheritance(
        &mut app.forgra_config,
        "role-muse-model",
        "role-muse-effort",
    );
    for (index, (workflow_id, step_id)) in MUSE_TEST_EDITABLE_TARGETS.iter().enumerate() {
        app.workflow_overrides.clear();
        muse_reset_override_file(&root);
        let role_selection = muse_difficulty_role_selection(workflow_id, step_id);
        app.update_workflow_node_override(workflow_id, step_id, |node| {
            node.role_selection = role_selection;
            node.harness = Some(HarnessKind::Muse);
            node.model = Some("manual-model".into());
            node.effort = Some("manual-effort".into());
            node.approval_policy = Some(ApprovalPolicy::Auto);
        });
        let before = app
            .workflow_node_override(workflow_id, step_id)
            .unwrap()
            .clone();
        muse_select_harness(&mut app, workflow_id, step_id, index % 2 == 0);
        let after = app
            .workflow_node_override(workflow_id, step_id)
            .unwrap()
            .clone();
        assert_eq!(after, before, "{workflow_id}/{step_id}");
    }

    let workflow_id = "plan_implement_review";
    app.workflow_overrides.clear();
    muse_reset_override_file(&root);
    app.update_workflow_node_override(workflow_id, "implement", |node| {
        node.role_selection = Some(RoleSelection::Manual);
        node.harness = Some(HarnessKind::Muse);
        node.model = None;
        node.effort = Some("manual-effort".into());
    });
    let implement = app
        .workflow_graph_for_id(workflow_id)
        .unwrap()
        .step("implement")
        .unwrap()
        .clone();
    let before = app.effective_workflow_step_profile(workflow_id, &implement);
    assert_eq!(before.harness, HarnessKind::Muse);
    assert_eq!(before.model.as_deref(), Some("role-muse-model"));
    assert_eq!(before.effort.as_deref(), Some("manual-effort"));
    muse_select_harness(&mut app, workflow_id, "implement", true);
    let node = app
        .workflow_node_override(workflow_id, "implement")
        .unwrap();
    assert_eq!(node.model, None);
    assert_eq!(node.effort.as_deref(), Some("manual-effort"));
    let after = app.effective_workflow_step_profile(workflow_id, &implement);
    assert_eq!(after.harness, HarnessKind::Muse);
    assert_eq!(after.model.as_deref(), Some("role-muse-model"));
    assert_eq!(after.effort.as_deref(), Some("manual-effort"));

    for step_id in ["implement", "review"] {
        app.workflow_overrides.clear();
        muse_reset_override_file(&root);
        app.update_workflow_node_override(workflow_id, step_id, |node| {
            node.role_selection = Some(RoleSelection::ByDifficulty);
            node.harness = Some(HarnessKind::Muse);
            node.model = Some("legacy-model".into());
            node.effort = Some("legacy-effort".into());
        });
        muse_select_harness(&mut app, workflow_id, step_id, step_id == "implement");
        let node = app.workflow_node_override(workflow_id, step_id).unwrap();
        assert_eq!(node.role_selection, Some(RoleSelection::Manual));
        assert_eq!(node.harness, Some(HarnessKind::Muse));
        assert_eq!(node.model.as_deref(), Some("muse-ember-1.1"));
        assert_eq!(node.effort.as_deref(), Some("max"));
        let saved = muse_config_json(&root);
        let step_json = &saved["workflow_overrides"][workflow_id][step_id];
        assert_eq!(step_json["role_selection"], json!("manual"));
        assert_eq!(step_json["model"], json!("muse-ember-1.1"));
        assert_eq!(step_json["effort"], json!("max"));
    }
}

#[test]
fn workflow_composer_muse_manual_restoration_preserves_legacy_choices_and_inheritance() {
    use crate::task_options::RoleSelection;

    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.model_catalog = muse_test_picker_catalog();
    for step_id in ["implement", "review"] {
        app.workflow_overrides.clear();
        muse_reset_override_file(&root);
        app.update_workflow_node_override("plan_implement_review", step_id, |node| {
            node.role_selection = Some(RoleSelection::ByDifficulty);
            node.harness = Some(HarnessKind::Muse);
            node.model = Some("legacy-model".into());
            node.effort = Some("legacy-effort".into());
            node.approval_policy = Some(ApprovalPolicy::Auto);
        });
        title_menu_action(&mut app, step_id, "Use manual settings");
        let node = app
            .workflow_node_override("plan_implement_review", step_id)
            .unwrap();
        assert_eq!(node.role_selection, Some(RoleSelection::Manual));
        assert_eq!(node.harness, Some(HarnessKind::Muse));
        assert_eq!(node.model.as_deref(), Some("legacy-model"));
        assert_eq!(node.effort.as_deref(), Some("legacy-effort"));
        assert_eq!(node.approval_policy, Some(ApprovalPolicy::Auto));
        let saved = muse_config_json(&root);
        let step_json = &saved["workflow_overrides"]["plan_implement_review"][step_id];
        assert_eq!(step_json["role_selection"], json!("manual"));
        assert_eq!(step_json["model"], json!("legacy-model"));
        assert_eq!(step_json["effort"], json!("legacy-effort"));
        assert_eq!(step_json["approval_policy"], json!("auto"));

        title_menu_action(&mut app, step_id, "Use profiles");
        let node = app
            .workflow_node_override("plan_implement_review", step_id)
            .unwrap();
        assert_eq!(node.role_selection, Some(RoleSelection::ByDifficulty));
        assert_eq!(node.model.as_deref(), Some("legacy-model"));
        assert_eq!(node.effort.as_deref(), Some("legacy-effort"));
    }

    app.workflow_overrides.clear();
    muse_reset_override_file(&root);
    muse_install_role_inheritance(
        &mut app.forgra_config,
        "role-muse-model",
        "role-muse-effort",
    );
    app.update_workflow_node_override("plan_implement_review", "implement", |node| {
        node.role_selection = Some(RoleSelection::ByDifficulty);
    });
    title_menu_action(&mut app, "implement", "Use manual settings");
    let node = app
        .workflow_node_override("plan_implement_review", "implement")
        .unwrap();
    assert_eq!(node.role_selection, Some(RoleSelection::Manual));
    assert_eq!(node.harness, Some(HarnessKind::Muse));
    assert_eq!(node.model, None);
    assert_eq!(node.effort, None);
    let step = app
        .workflow_graph_for_id("plan_implement_review")
        .unwrap()
        .step("implement")
        .unwrap()
        .clone();
    let effective = app.effective_workflow_step_profile("plan_implement_review", &step);
    assert_eq!(effective.harness, HarnessKind::Muse);
    assert_eq!(effective.model.as_deref(), Some("role-muse-model"));
    assert_eq!(effective.effort.as_deref(), Some("role-muse-effort"));
}

#[test]
fn workflow_composer_muse_model_and_effort_transitions_persist_and_cancel() {
    use crate::task_options::RoleSelection;

    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.model_catalog = muse_test_picker_catalog();
    muse_install_role_inheritance(
        &mut app.forgra_config,
        "role-muse-model",
        "role-muse-effort",
    );
    let workflow_id = "plan_implement_review";
    let step_id = "implement";
    let options_with_role_effort = |app: &TuiApp| {
        let (_, options) = muse_resolved_options(app, workflow_id, step_id);
        assert_eq!(options.model.as_deref(), Some("role-muse-model"));
        assert_eq!(options.effort.as_deref(), Some("role-muse-effort"));
    };
    let options_with = |app: &TuiApp, model: Option<&str>, effort: Option<&str>| {
        let (harness, options) = muse_resolved_options(app, workflow_id, step_id);
        assert_eq!(harness, HarnessKind::Muse);
        assert_eq!(options.model.as_deref(), model);
        assert_eq!(options.effort.as_deref(), effort);
    };
    app.update_workflow_node_override(workflow_id, step_id, |node| {
        node.role_selection = Some(RoleSelection::Manual);
        node.harness = Some(HarnessKind::Muse);
        node.model = Some("muse-wonder-1.0".into());
        node.effort = Some("low".into());
        node.approval_policy = Some(ApprovalPolicy::Auto);
        node.skill = Some(StepSkillOverride::Skill("kept-skill".into()));
        node.automation = Some(StepAutomationMode::Automatic);
    });

    muse_select_model_entry(&mut app, workflow_id, step_id, "muse-wonder-1.0", true);
    let node = app.workflow_node_override(workflow_id, step_id).unwrap();
    assert_eq!(node.model.as_deref(), Some("muse-wonder-1.0"));
    assert_eq!(node.effort.as_deref(), Some("low"));
    assert_eq!(node.approval_policy, Some(ApprovalPolicy::Auto));
    assert_eq!(
        node.skill,
        Some(StepSkillOverride::Skill("kept-skill".into()))
    );
    assert_eq!(node.automation, Some(StepAutomationMode::Automatic));
    options_with(&app, Some("muse-wonder-1.0"), Some("low"));

    muse_select_model_entry(&mut app, workflow_id, step_id, "muse-ember-1.1", false);
    let node = app.workflow_node_override(workflow_id, step_id).unwrap();
    assert_eq!(node.model.as_deref(), Some("muse-ember-1.1"));
    assert_eq!(node.effort, None);
    let saved = muse_config_json(&root);
    let step_json = &saved["workflow_overrides"][workflow_id][step_id];
    assert_eq!(step_json["model"], json!("muse-ember-1.1"));
    assert!(step_json.get("effort").is_none(), "{step_json}");
    assert_eq!(step_json["approval_policy"], json!("auto"));
    assert_eq!(step_json["skill"], json!("kept-skill"));
    assert_eq!(step_json["automation"], json!("auto"));
    options_with(&app, Some("muse-ember-1.1"), None);

    muse_select_model_entry(&mut app, workflow_id, step_id, "", true);
    let node = app.workflow_node_override(workflow_id, step_id).unwrap();
    assert_eq!(node.model, None);
    assert_eq!(node.effort, None);
    assert_eq!(node.approval_policy, Some(ApprovalPolicy::Auto));
    assert_eq!(
        node.skill,
        Some(StepSkillOverride::Skill("kept-skill".into()))
    );
    assert_eq!(node.automation, Some(StepAutomationMode::Automatic));
    let saved = muse_config_json(&root);
    let step_json = &saved["workflow_overrides"][workflow_id][step_id];
    assert!(step_json.get("model").is_none(), "{step_json}");
    assert!(step_json.get("effort").is_none(), "{step_json}");
    options_with_role_effort(&app);

    muse_select_effort_entry(&mut app, workflow_id, step_id, "low", true);
    let node = app.workflow_node_override(workflow_id, step_id).unwrap();
    assert_eq!(node.model, None);
    assert_eq!(node.effort.as_deref(), Some("low"));
    options_with(&app, Some("role-muse-model"), Some("low"));

    muse_select_model_entry(&mut app, workflow_id, step_id, "role-muse-model", false);
    let node = app.workflow_node_override(workflow_id, step_id).unwrap();
    assert_eq!(node.model, None);
    assert_eq!(node.effort.as_deref(), Some("low"));
    let saved = muse_config_json(&root);
    let step_json = &saved["workflow_overrides"][workflow_id][step_id];
    assert!(step_json.get("model").is_none(), "{step_json}");
    assert_eq!(step_json["effort"], json!("low"));
    options_with(&app, Some("role-muse-model"), Some("low"));

    muse_select_model_entry(&mut app, workflow_id, step_id, "", true);
    let node = app.workflow_node_override(workflow_id, step_id).unwrap();
    assert_eq!(node.model, None);
    assert_eq!(node.effort.as_deref(), Some("low"));
    options_with(&app, Some("role-muse-model"), Some("low"));

    muse_select_effort_entry(&mut app, workflow_id, step_id, "", false);
    let node = app.workflow_node_override(workflow_id, step_id).unwrap();
    assert_eq!(node.model, None);
    assert_eq!(node.effort, None);
    options_with_role_effort(&app);

    muse_select_model_entry(&mut app, workflow_id, step_id, "muse-ember-1.1", true);
    let node = app.workflow_node_override(workflow_id, step_id).unwrap();
    assert_eq!(node.model.as_deref(), Some("muse-ember-1.1"));
    assert_eq!(node.effort, None);
    options_with(&app, Some("muse-ember-1.1"), None);

    muse_select_effort_entry(&mut app, workflow_id, step_id, "high", false);
    let node = app.workflow_node_override(workflow_id, step_id).unwrap();
    assert_eq!(node.model.as_deref(), Some("muse-ember-1.1"));
    assert_eq!(node.effort.as_deref(), Some("high"));
    options_with(&app, Some("muse-ember-1.1"), Some("high"));

    muse_select_effort_entry(&mut app, workflow_id, step_id, "", true);
    let node = app.workflow_node_override(workflow_id, step_id).unwrap();
    assert_eq!(node.model.as_deref(), Some("muse-ember-1.1"));
    assert_eq!(node.effort, None);
    options_with(&app, Some("muse-ember-1.1"), None);
    let saved = muse_config_json(&root);
    let step_json = &saved["workflow_overrides"][workflow_id][step_id];
    assert_eq!(step_json["model"], json!("muse-ember-1.1"));
    assert!(step_json.get("effort").is_none(), "{step_json}");

    muse_type_custom_model(
        &mut app,
        workflow_id,
        step_id,
        "  custom/muse-model  ",
        true,
    );
    let node = app.workflow_node_override(workflow_id, step_id).unwrap();
    assert_eq!(node.model.as_deref(), Some("custom/muse-model"));
    assert_eq!(node.effort, None);
    options_with(&app, Some("custom/muse-model"), None);

    muse_select_effort_entry(&mut app, workflow_id, step_id, "high", true);
    let node = app.workflow_node_override(workflow_id, step_id).unwrap();
    assert_eq!(node.model.as_deref(), Some("custom/muse-model"));
    assert_eq!(node.effort.as_deref(), Some("high"));
    muse_type_custom_model(
        &mut app,
        workflow_id,
        step_id,
        "  custom/muse-model  ",
        true,
    );
    let node = app.workflow_node_override(workflow_id, step_id).unwrap();
    assert_eq!(node.model.as_deref(), Some("custom/muse-model"));
    assert_eq!(node.effort.as_deref(), Some("high"));
    options_with(&app, Some("custom/muse-model"), Some("high"));

    let config_before = fs::read_to_string(tui_config_path(&root)).unwrap();
    muse_type_custom_model(&mut app, workflow_id, step_id, "cancelled-model", false);
    let node = app.workflow_node_override(workflow_id, step_id).unwrap();
    assert_eq!(node.model.as_deref(), Some("custom/muse-model"));
    assert_eq!(node.effort.as_deref(), Some("high"));
    assert_eq!(
        fs::read_to_string(tui_config_path(&root)).unwrap(),
        config_before
    );

    muse_open_workflow_field(
        &mut app,
        workflow_id,
        step_id,
        ComposerWorkflowField::Effort,
    );
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.composer.popover.is_none());
    assert_eq!(
        fs::read_to_string(tui_config_path(&root)).unwrap(),
        config_before
    );

    let restarted = test_app(root.clone());
    let node = restarted
        .workflow_node_override(workflow_id, step_id)
        .unwrap();
    assert_eq!(node.model.as_deref(), Some("custom/muse-model"));
    assert_eq!(node.effort.as_deref(), Some("high"));
    assert_eq!(node.approval_policy, Some(ApprovalPolicy::Auto));
    assert_eq!(
        node.skill,
        Some(StepSkillOverride::Skill("kept-skill".into()))
    );
    assert_eq!(node.automation, Some(StepAutomationMode::Automatic));
}

#[test]
fn workflow_composer_muse_model_automatic_and_inherited_selection_rules() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.model_catalog = muse_test_picker_catalog();
    muse_install_role_inheritance(
        &mut app.forgra_config,
        "role-muse-model",
        "role-muse-effort",
    );
    let workflow_id = "plan_implement_review";
    let step_id = "implement";
    app.update_workflow_node_override(workflow_id, step_id, |node| {
        node.role_selection = Some(crate::task_options::RoleSelection::Manual);
        node.harness = Some(HarnessKind::Muse);
        node.model = Some("muse-wonder-1.0".into());
        node.effort = Some("low".into());
    });

    muse_select_model_entry(&mut app, workflow_id, step_id, "", true);
    let node = app.workflow_node_override(workflow_id, step_id).unwrap();
    assert_eq!(node.model, None);
    assert_eq!(node.effort, None);
    let step = app
        .workflow_graph_for_id(workflow_id)
        .unwrap()
        .step(step_id)
        .unwrap()
        .clone();
    let effective = app.effective_workflow_step_profile(workflow_id, &step);
    assert_eq!(effective.model.as_deref(), Some("role-muse-model"));
    assert_eq!(effective.effort.as_deref(), Some("role-muse-effort"));

    muse_select_effort_entry(&mut app, workflow_id, step_id, "low", true);
    let node = app.workflow_node_override(workflow_id, step_id).unwrap();
    assert_eq!(node.model, None);
    assert_eq!(node.effort.as_deref(), Some("low"));
    muse_select_model_entry(&mut app, workflow_id, step_id, "", true);
    let node = app.workflow_node_override(workflow_id, step_id).unwrap();
    assert_eq!(node.model, None);
    assert_eq!(node.effort.as_deref(), Some("low"));
    let effective = app.effective_workflow_step_profile(workflow_id, &step);
    assert_eq!(effective.model.as_deref(), Some("role-muse-model"));
    assert_eq!(effective.effort.as_deref(), Some("low"));

    muse_select_model_entry(&mut app, workflow_id, step_id, "muse-ember-1.1", false);
    let node = app.workflow_node_override(workflow_id, step_id).unwrap();
    assert_eq!(node.model.as_deref(), Some("muse-ember-1.1"));
    assert_eq!(node.effort, None);
}

#[test]
fn workflow_composer_muse_catalog_refresh_updates_pickers_without_rewriting_overrides() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.model_catalog = muse_test_catalog_with_models(
        vec![muse_test_model(
            "muse-wonder-1.0",
            &["low"],
            Some("low"),
            true,
        )],
        &["muse-wonder-1.0"],
        &["low"],
    );
    let workflow_id = "plan_implement_review";
    muse_set_persisted_step_profile(
        &mut app,
        workflow_id,
        "plan",
        Some("kept-model"),
        Some("kept-effort"),
    );
    let before_entries = muse_model_entries(&app, workflow_id, "plan");
    assert!(
        before_entries
            .iter()
            .any(|(value, _)| value == "muse-wonder-1.0")
    );
    assert!(
        !before_entries
            .iter()
            .any(|(value, _)| value == "muse-ember-1.1")
    );
    let config_before = fs::read_to_string(tui_config_path(&root)).unwrap();
    let overrides_before = app.workflow_overrides.clone();

    let refreshed = muse_test_picker_catalog();
    app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::ModelCatalog(
        CatalogRefresh {
            muse: None,
            catalog: refreshed.clone(),
            fresh: vec![HarnessKind::Muse],
            warnings: vec![],
            outcomes: Vec::new(),
            local_warnings: Vec::new(),
        },
    )));

    assert_eq!(app.model_catalog, refreshed);
    assert_eq!(app.workflow_overrides, overrides_before);
    assert_eq!(
        fs::read_to_string(tui_config_path(&root)).unwrap(),
        config_before
    );
    let after_entries = muse_model_entries(&app, workflow_id, "plan");
    for expected in ["muse-wonder-1.0", "muse-ember-1.1", "kept-model"] {
        assert!(
            after_entries.iter().any(|(value, _)| value == expected),
            "missing {expected} in {after_entries:?}"
        );
    }
    let node = app.workflow_node_override(workflow_id, "plan").unwrap();
    assert_eq!(node.model.as_deref(), Some("kept-model"));
    assert_eq!(node.effort.as_deref(), Some("kept-effort"));
}

#[test]
fn workflow_composer_muse_partial_discovery_refreshes_picker_without_rewriting_overrides() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let workflow_id = "plan_implement_review";
    app.model_catalog = muse_test_catalog_with_models(
        vec![muse_test_model(
            "muse-wonder-1.0",
            &["low"],
            Some("low"),
            true,
        )],
        &["muse-wonder-1.0"],
        &[],
    );
    muse_set_persisted_step_profile(
        &mut app,
        workflow_id,
        "plan",
        Some("kept-model"),
        Some("kept-effort"),
    );
    let overrides_before = app.workflow_overrides.clone();
    let config_before = fs::read_to_string(tui_config_path(&root)).unwrap();
    let refreshed = muse_test_picker_catalog();
    app.handle_tui_message(TuiMessage::CatalogPartial(
        refreshed.clone(),
        vec![HarnessKind::Muse],
        None,
    ));
    assert_eq!(app.model_catalog, refreshed);
    assert_eq!(app.workflow_overrides, overrides_before);
    assert_eq!(
        fs::read_to_string(tui_config_path(&root)).unwrap(),
        config_before
    );
    let entries = muse_model_entries(&app, workflow_id, "plan");
    for expected in ["muse-wonder-1.0", "muse-ember-1.1", "kept-model"] {
        assert!(
            entries.iter().any(|(value, _)| value == expected),
            "missing {expected} in {entries:?}"
        );
    }
    let node = app.workflow_node_override(workflow_id, "plan").unwrap();
    assert_eq!(node.model.as_deref(), Some("kept-model"));
    assert_eq!(node.effort.as_deref(), Some("kept-effort"));
}

#[test]
fn workflow_composer_muse_review_repair_effort_pinning_tracks_explicit_and_inherited() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.model_catalog = muse_test_picker_catalog();
    muse_install_role_inheritance(&mut app.forgra_config, "muse-ember-1.1", "high");
    let workflow_id = "plan_implement_review";
    let repair_reason = |app: &TuiApp| {
        let graph = app.workflow_graph_for_id(workflow_id).unwrap();
        let implement = graph.step("implement").unwrap().clone();
        let mut meta = TaskMetadata::new(workflow_id, root.clone(), None, TaskKind::Workflow, 1);
        meta.graph = Some(graph);
        meta.runtime_options = Some(app.workflow_options(workflow_id));
        let review: crate::workflows::types::ReviewResultV3 =
            serde_json::from_value(json!({"blockers":[{"impact":"high","issue":"A"}]})).unwrap();
        let context = crate::task_runner::review_effort::ReviewEffortContext::new(
            &meta,
            "review",
            &implement,
            &app.forgra_config,
            &app.model_catalog,
        );
        context.resolve(&review, &[0], None)
    };

    muse_select_harness(&mut app, workflow_id, "implement", true);
    let node = app
        .workflow_node_override(workflow_id, "implement")
        .unwrap();
    assert_eq!(node.model.as_deref(), Some("muse-ember-1.1"));
    assert_eq!(node.effort.as_deref(), Some("max"));
    let explicit = repair_reason(&app);
    assert_eq!(explicit.reason, "Pinned");
    assert_eq!(explicit.requested.as_deref(), Some("max"));

    muse_select_effort_entry(&mut app, workflow_id, "implement", "", false);
    let node = app
        .workflow_node_override(workflow_id, "implement")
        .unwrap();
    assert_eq!(node.model.as_deref(), Some("muse-ember-1.1"));
    assert_eq!(node.effort, None);
    let explicit_model = repair_reason(&app);
    assert_eq!(explicit_model.reason, "Original");
    assert_eq!(explicit_model.requested, None);

    muse_select_model_entry(&mut app, workflow_id, "implement", "", true);
    let node = app
        .workflow_node_override(workflow_id, "implement")
        .unwrap();
    assert_eq!(node.model, None);
    assert_eq!(node.effort, None);
    let inherited = repair_reason(&app);
    assert_eq!(inherited.reason, "Original");
    assert_eq!(inherited.requested.as_deref(), Some("high"));
}

#[test]
fn workflow_composer_muse_switch_away_and_back_reapplies_target_defaults() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    app.model_catalog = muse_test_picker_catalog();
    for (index, (workflow_id, step_id)) in MUSE_TEST_EDITABLE_TARGETS.iter().enumerate() {
        app.workflow_overrides.clear();
        muse_reset_override_file(&root);
        let use_mouse = index % 2 == 0;
        app.update_workflow_node_override(workflow_id, step_id, |node| {
            node.role_selection = muse_difficulty_role_selection(workflow_id, step_id);
            node.follow_opencode_role = false;
            node.harness = Some(HarnessKind::Codex);
            node.model = Some("stale-model".into());
            node.effort = Some("stale-effort".into());
            node.approval_policy = Some(ApprovalPolicy::Auto);
            node.skill = Some(StepSkillOverride::Skill("kept-skill".into()));
            node.automation = Some(StepAutomationMode::Automatic);
        });

        muse_select_harness_kind(&mut app, workflow_id, step_id, HarnessKind::Muse, use_mouse);
        let node = app.workflow_node_override(workflow_id, step_id).unwrap();
        assert_eq!(node.harness, Some(HarnessKind::Muse));
        assert_eq!(node.model.as_deref(), Some("muse-ember-1.1"));
        assert_eq!(node.effort.as_deref(), Some("max"));
        assert_eq!(node.approval_policy, Some(ApprovalPolicy::Auto));
        assert_eq!(
            node.skill,
            Some(StepSkillOverride::Skill("kept-skill".into()))
        );
        assert_eq!(node.automation, Some(StepAutomationMode::Automatic));
        let saved = muse_config_json(&root);
        let step_json = &saved["workflow_overrides"][workflow_id][step_id];
        assert_eq!(step_json["harness"], json!("muse"));
        assert_eq!(step_json["model"], json!("muse-ember-1.1"));
        assert_eq!(step_json["effort"], json!("max"));

        muse_select_model_entry(
            &mut app,
            workflow_id,
            step_id,
            "muse-wonder-1.0",
            !use_mouse,
        );
        muse_select_effort_entry(&mut app, workflow_id, step_id, "low", use_mouse);
        let node = app.workflow_node_override(workflow_id, step_id).unwrap();
        assert_eq!(node.harness, Some(HarnessKind::Muse));
        assert_eq!(node.model.as_deref(), Some("muse-wonder-1.0"));
        assert_eq!(node.effort.as_deref(), Some("low"));

        muse_select_harness_kind(
            &mut app,
            workflow_id,
            step_id,
            HarnessKind::Codex,
            use_mouse,
        );
        let node = app.workflow_node_override(workflow_id, step_id).unwrap();
        assert_eq!(node.harness, Some(HarnessKind::Codex));
        assert_eq!(node.model, None, "{workflow_id}/{step_id}");
        assert_eq!(node.effort, None, "{workflow_id}/{step_id}");
        assert_eq!(node.approval_policy, Some(ApprovalPolicy::Auto));
        assert_eq!(
            node.skill,
            Some(StepSkillOverride::Skill("kept-skill".into()))
        );
        assert_eq!(node.automation, Some(StepAutomationMode::Automatic));
        let saved = muse_config_json(&root);
        let step_json = &saved["workflow_overrides"][workflow_id][step_id];
        assert_eq!(step_json["harness"], json!("codex"));
        assert!(step_json.get("model").is_none(), "{step_json}");
        assert!(step_json.get("effort").is_none(), "{step_json}");
        let graph = app.workflow_graph_for_id(workflow_id).unwrap();
        let step = graph.step(step_id).unwrap();
        let effective = app.effective_workflow_step_profile(workflow_id, step);
        assert_eq!(effective.harness, HarnessKind::Codex);

        muse_select_harness_kind(
            &mut app,
            workflow_id,
            step_id,
            HarnessKind::Muse,
            !use_mouse,
        );
        let node = app.workflow_node_override(workflow_id, step_id).unwrap();
        assert_eq!(node.harness, Some(HarnessKind::Muse));
        assert_eq!(node.model.as_deref(), Some("muse-ember-1.1"));
        assert_eq!(node.effort.as_deref(), Some("max"));
        assert_eq!(node.approval_policy, Some(ApprovalPolicy::Auto));
        assert_eq!(
            node.skill,
            Some(StepSkillOverride::Skill("kept-skill".into()))
        );
        assert_eq!(node.automation, Some(StepAutomationMode::Automatic));
        let saved = muse_config_json(&root);
        let step_json = &saved["workflow_overrides"][workflow_id][step_id];
        assert_eq!(step_json["harness"], json!("muse"));
        assert_eq!(step_json["model"], json!("muse-ember-1.1"));
        assert_eq!(step_json["effort"], json!("max"));
        assert_eq!(step_json["approval_policy"], json!("auto"));
        assert_eq!(step_json["skill"], json!("kept-skill"));
        assert_eq!(step_json["automation"], json!("auto"));
        let graph = app.workflow_graph_for_id(workflow_id).unwrap();
        let step = graph.step(step_id).unwrap();
        let effective = app.effective_workflow_step_profile(workflow_id, step);
        assert_eq!(effective.harness, HarnessKind::Muse);
        assert_eq!(effective.model.as_deref(), Some("muse-ember-1.1"));
        assert_eq!(effective.effort.as_deref(), Some("max"));
        let (harness, options) = muse_resolved_options(&app, workflow_id, step_id);
        assert_eq!(harness, HarnessKind::Muse);
        assert_eq!(options.model.as_deref(), Some("muse-ember-1.1"));
        assert_eq!(options.effort.as_deref(), Some("max"));
    }
}

#[test]
fn workflow_composer_muse_automatic_profile_edits_switch_manual_and_preserve_choices() {
    use crate::task_options::RoleSelection;

    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.model_catalog = muse_test_picker_catalog();
    muse_install_role_inheritance(
        &mut app.forgra_config,
        "role-muse-model",
        "role-muse-effort",
    );
    let workflow_id = "plan_implement_review";
    for (index, step_id) in ["implement", "review"].into_iter().enumerate() {
        app.workflow_overrides.clear();
        muse_reset_override_file(&root);
        let graph = app.workflow_graph_for_id(workflow_id).unwrap();
        let step = graph.step(step_id).unwrap().clone();
        assert!(
            crate::task_runner::automatic_roles(&step, &app.workflow_options(workflow_id))
                .is_some(),
            "{step_id} must start in automatic difficulty mode"
        );
        let effective = app.effective_workflow_step_profile(workflow_id, &step);
        assert_eq!(effective.harness, HarnessKind::Muse);
        assert_eq!(effective.model.as_deref(), Some("role-muse-model"));
        assert_eq!(effective.effort.as_deref(), Some("role-muse-effort"));

        if index == 0 {
            muse_select_model_entry(&mut app, workflow_id, step_id, "muse-ember-1.1", true);
            let node = app.workflow_node_override(workflow_id, step_id).unwrap();
            assert_eq!(node.role_selection, Some(RoleSelection::Manual));
            assert_eq!(node.harness, Some(HarnessKind::Muse));
            assert_eq!(node.model.as_deref(), Some("muse-ember-1.1"));
            assert_eq!(node.effort, None);
            let saved = muse_config_json(&root);
            let step_json = &saved["workflow_overrides"][workflow_id][step_id];
            assert_eq!(step_json["role_selection"], json!("manual"));
            assert_eq!(step_json["model"], json!("muse-ember-1.1"));
            assert!(step_json.get("effort").is_none(), "{step_json}");
            let effective = app.effective_workflow_step_profile(workflow_id, &step);
            assert_eq!(effective.harness, HarnessKind::Muse);
            assert_eq!(effective.model.as_deref(), Some("muse-ember-1.1"));
            assert_eq!(effective.effort, None);

            title_menu_action(&mut app, step_id, "Use profiles");
            let node = app.workflow_node_override(workflow_id, step_id).unwrap();
            assert_eq!(node.role_selection, Some(RoleSelection::ByDifficulty));
            assert_eq!(node.model.as_deref(), Some("muse-ember-1.1"));
            assert_eq!(node.effort, None);
            let saved = muse_config_json(&root);
            let step_json = &saved["workflow_overrides"][workflow_id][step_id];
            assert_eq!(step_json["role_selection"], json!("by_difficulty"));
            assert_eq!(step_json["model"], json!("muse-ember-1.1"));
            assert!(step_json.get("effort").is_none(), "{step_json}");
            assert!(
                crate::task_runner::automatic_roles(&step, &app.workflow_options(workflow_id))
                    .is_some()
            );

            title_menu_action(&mut app, step_id, "Use manual settings");
            let node = app.workflow_node_override(workflow_id, step_id).unwrap();
            assert_eq!(node.role_selection, Some(RoleSelection::Manual));
            assert_eq!(node.model.as_deref(), Some("muse-ember-1.1"));
            assert_eq!(node.effort, None);
            let effective = app.effective_workflow_step_profile(workflow_id, &step);
            assert_eq!(effective.harness, HarnessKind::Muse);
            assert_eq!(effective.model.as_deref(), Some("muse-ember-1.1"));
            assert_eq!(effective.effort, None);
        } else {
            muse_select_effort_entry(&mut app, workflow_id, step_id, "low", false);
            let node = app.workflow_node_override(workflow_id, step_id).unwrap();
            assert_eq!(node.role_selection, Some(RoleSelection::Manual));
            assert_eq!(node.harness, Some(HarnessKind::Muse));
            assert_eq!(node.model, None);
            assert_eq!(node.effort.as_deref(), Some("low"));
            let saved = muse_config_json(&root);
            let step_json = &saved["workflow_overrides"][workflow_id][step_id];
            assert_eq!(step_json["role_selection"], json!("manual"));
            assert!(step_json.get("model").is_none(), "{step_json}");
            assert_eq!(step_json["effort"], json!("low"));
            let effective = app.effective_workflow_step_profile(workflow_id, &step);
            assert_eq!(effective.harness, HarnessKind::Muse);
            assert_eq!(effective.model.as_deref(), Some("role-muse-model"));
            assert_eq!(effective.effort.as_deref(), Some("low"));

            title_menu_action(&mut app, step_id, "Use profiles");
            let node = app.workflow_node_override(workflow_id, step_id).unwrap();
            assert_eq!(node.role_selection, Some(RoleSelection::ByDifficulty));
            assert_eq!(node.model, None);
            assert_eq!(node.effort.as_deref(), Some("low"));
            let saved = muse_config_json(&root);
            let step_json = &saved["workflow_overrides"][workflow_id][step_id];
            assert_eq!(step_json["role_selection"], json!("by_difficulty"));
            assert!(step_json.get("model").is_none(), "{step_json}");
            assert_eq!(step_json["effort"], json!("low"));

            title_menu_action(&mut app, step_id, "Use manual settings");
            let node = app.workflow_node_override(workflow_id, step_id).unwrap();
            assert_eq!(node.role_selection, Some(RoleSelection::Manual));
            assert_eq!(node.model, None);
            assert_eq!(node.effort.as_deref(), Some("low"));
            let effective = app.effective_workflow_step_profile(workflow_id, &step);
            assert_eq!(effective.harness, HarnessKind::Muse);
            assert_eq!(effective.model.as_deref(), Some("role-muse-model"));
            assert_eq!(effective.effort.as_deref(), Some("low"));
        }
    }
}

#[derive(Clone, Debug)]
struct MuseStepExpectation {
    workflow_id: &'static str,
    step_id: &'static str,
    role: HarnessRole,
    stored_model: Option<&'static str>,
    stored_effort: Option<&'static str>,
    effective_model: Option<&'static str>,
    effective_effort: Option<&'static str>,
}

impl MuseStepExpectation {
    fn role_selection(&self) -> Option<crate::task_options::RoleSelection> {
        matches!(self.step_id, "implement" | "review")
            .then_some(crate::task_options::RoleSelection::Manual)
    }

    fn explicit(
        workflow_id: &'static str,
        step_id: &'static str,
        role: HarnessRole,
        model: Option<&'static str>,
        effort: Option<&'static str>,
    ) -> Self {
        Self {
            workflow_id,
            step_id,
            role,
            stored_model: model,
            stored_effort: effort,
            effective_model: model,
            effective_effort: effort,
        }
    }
}

fn muse_workflow_targets(workflow_id: &str) -> Vec<(&'static str, &'static str)> {
    MUSE_TEST_EDITABLE_TARGETS
        .into_iter()
        .filter(|(target_workflow, _)| *target_workflow == workflow_id)
        .collect()
}

fn muse_expected_role(workflow_id: &str, step_id: &str) -> HarnessRole {
    match (workflow_id, step_id) {
        ("plan_implement_review", "plan") => HarnessRole::WorkflowPlan,
        ("plan_implement_review", "replan") => HarnessRole::Replan,
        ("plan_implement_review", "implement") => HarnessRole::ImplementMedium,
        ("plan_implement_review", "refactor") => HarnessRole::Refactor,
        ("plan_implement_review", "review") => HarnessRole::ReviewHigh,
        ("plan_implement_review", "git") => HarnessRole::Git,
        ("ask", "ask") => HarnessRole::WorkflowAsk,
        other => panic!("unexpected Muse test target {other:?}"),
    }
}

fn muse_persist_role_profile(
    base: &Utf8Path,
    role: HarnessRole,
    harness: HarnessKind,
    model: Option<&str>,
    effort: Option<&str>,
) {
    crate::harness_config::update_role_profile(base, role, |profile| {
        profile.harness = harness;
        profile.model = model.map(str::to_owned);
        profile.effort = effort.map(str::to_owned);
    })
    .unwrap();
}

fn muse_prepare_workflow_app(app: &mut TuiApp, workflow_id: &str, target: &Utf8Path) {
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    app.composer.mode = ComposerMode::Workflow;
    app.composer.workflow_id = workflow_id.to_owned();
    app.composer.popover = None;
    app.explorer.replace_rows(vec![ExplorerRow {
        name: target.file_name().unwrap_or("target").to_owned(),
        path: target.to_path_buf(),
        depth: 0,
        is_dir: true,
        expanded: false,
    }]);
    app.explorer.selected = 0;
    app.set_target_from_selected_explorer();
    assert_same_path(Utf8Path::new(app.target_input.trim()), target);
    expand_workflow_collapsible_steps(app);
}

fn muse_fresh_app(root: &Utf8Path) -> TuiApp {
    let app = test_app(root.to_path_buf());
    assert!(app.owns_workspace());
    assert!(
        app.config_warning.is_none(),
        "unexpected fresh-app config warning: {:?}",
        app.config_warning
    );
    assert!(
        app.workflow_overrides.is_empty(),
        "expected fresh workflow overrides, got {:?}",
        app.workflow_overrides
    );
    app
}

fn muse_restart_workflow_app(root: &Utf8Path, workflow_id: &str, target: &Utf8Path) -> TuiApp {
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root.to_path_buf());
    assert!(app.owns_workspace());
    assert!(
        app.config_warning.is_none(),
        "unexpected restart config warning: {:?}",
        app.config_warning
    );
    muse_prepare_workflow_app(&mut app, workflow_id, target);
    app
}

fn muse_assert_persisted_steps(
    app: &TuiApp,
    root: &Utf8Path,
    workflow_id: &str,
    expected_steps: &[MuseStepExpectation],
    context: &str,
) {
    assert!(
        app.config_warning.is_none(),
        "{context}: unexpected persistence warning: {:?}",
        app.config_warning
    );
    let saved = muse_config_json(root);
    let workflows = saved["workflow_overrides"].as_object().unwrap();
    let planning = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
    assert_eq!(
        workflows.len(),
        1 + usize::from(workflow_id != planning),
        "{context}: {workflows:?}"
    );
    let steps = workflows[workflow_id].as_object().unwrap();
    let editing_replan = workflow_id == planning
        && expected_steps
            .iter()
            .any(|expected| expected.step_id == "replan");
    assert_eq!(
        steps.len(),
        expected_steps.len() + usize::from(workflow_id == planning && !editing_replan),
        "{context}: {steps:?}"
    );
    let planning_steps = workflows[planning].as_object().unwrap();
    if workflow_id != planning {
        assert_eq!(planning_steps.len(), 1, "{context}: {planning_steps:?}");
    }
    assert_eq!(
        planning_steps["replan"]["automation"], "manual",
        "{context}"
    );
    if !editing_replan {
        assert_eq!(
            planning_steps["replan"],
            json!({"automation": "manual"}),
            "{context}: replan marker"
        );
        assert_eq!(
            app.workflow_node_override(planning, "replan"),
            Some(&WorkflowNodeOverride {
                automation: Some(StepAutomationMode::Manual),
                ..Default::default()
            }),
            "{context}: in-memory replan marker"
        );
    }
    for expected in expected_steps {
        assert_eq!(expected.workflow_id, workflow_id);
        let id = expected.step_id;
        let step = &steps[id];
        assert_eq!(step["harness"], "muse", "{context}: {id}");
        let manual = expected.role_selection().map(|_| "manual");
        for (key, value) in [
            ("model", expected.stored_model),
            ("effort", expected.stored_effort),
            ("role_selection", manual),
        ] {
            match value {
                Some(value) => assert_eq!(step[key], value, "{context}: {id}/{key}"),
                None => assert!(step.get(key).is_none(), "{context}: {id}/{key} in {step}"),
            }
        }
        let node = WorkflowNodeOverride {
            harness: Some(HarnessKind::Muse),
            role_selection: expected.role_selection(),
            model: expected.stored_model.map(str::to_owned),
            effort: expected.stored_effort.map(str::to_owned),
            automation: (workflow_id == crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
                && id == "replan")
                .then_some(StepAutomationMode::Manual),
            ..Default::default()
        };
        assert_eq!(
            app.workflow_node_override(workflow_id, id),
            Some(&node),
            "{context}: in-memory override for {workflow_id}/{id}"
        );
    }
}

fn muse_assert_diagram_fields(
    app: &mut TuiApp,
    workflow_id: &str,
    expected_steps: &[MuseStepExpectation],
    context: &str,
) {
    assert_eq!(app.composer.mode, ComposerMode::Workflow);
    assert_eq!(app.composer.workflow_id, workflow_id);
    assert!(app.composer.popover.is_none());
    expand_workflow_collapsible_steps(app);
    let _guard = super::super::guarded_fs::forbid_io();
    let width = composer_workflow_full_render_width(app, workflow_id);
    for pass in ["cold", "warm"] {
        let buffer = render_to_buffer(app, width, 30);
        for expected in expected_steps {
            assert_eq!(expected.workflow_id, workflow_id);
            for (field, value) in [
                (ComposerWorkflowField::Harness, "Muse"),
                (
                    ComposerWorkflowField::Model,
                    expected.effective_model.unwrap_or("Auto"),
                ),
                (
                    ComposerWorkflowField::Effort,
                    expected.effective_effort.unwrap_or("Auto"),
                ),
            ] {
                let hit = composer_workflow_field_hit(app, expected.step_id, field);
                assert_eq!(
                    buffer_area_text(&buffer, hit.area),
                    value,
                    "{context} {pass} {workflow_id}/{} {field:?}",
                    expected.step_id
                );
            }
        }
    }
}

fn muse_assert_persisted_and_rendered(
    app: &mut TuiApp,
    root: &Utf8Path,
    workflow_id: &str,
    expected_steps: &[MuseStepExpectation],
    context: &str,
) {
    muse_assert_persisted_steps(app, root, workflow_id, expected_steps, context);
    muse_assert_diagram_fields(app, workflow_id, expected_steps, context);
}

fn muse_assert_runtime_options(
    options: &TaskOptions,
    workflow_id: &str,
    expected_steps: &[MuseStepExpectation],
    context: &str,
) {
    assert_eq!(
        options.launch_origin,
        crate::task_options::LaunchOrigin::Diagram,
        "{context}: expected diagram launch origin for {workflow_id}"
    );
    for expected in expected_steps {
        assert_eq!(expected.workflow_id, workflow_id);
        let selection = crate::task_options::StepHarnessOverride {
            harness: Some(HarnessKind::Muse),
            role_selection: expected.role_selection(),
            model: expected.stored_model.map(str::to_owned),
            effort: expected.stored_effort.map(str::to_owned),
            ..Default::default()
        };
        assert_eq!(
            options.harness_override_for_step(expected.step_id),
            Some(&selection),
            "{context}: override for {workflow_id}/{}",
            expected.step_id
        );
    }
    if workflow_id == "plan_implement_review" {
        assert!(
            options.harness_override_for_step("tests").is_none(),
            "{context}: tests tool step must not have a harness override"
        );
    }
}

fn muse_submit_and_verify(
    app: &mut TuiApp,
    root: &Utf8Path,
    target: &Utf8Path,
    workflow_id: &str,
    prompt: &str,
    expected_steps: &[MuseStepExpectation],
) -> (
    crate::harness_config::ForgraConfig,
    crate::harness_catalog::HarnessCatalog,
) {
    assert!(!prompt.trim().is_empty());
    app.max_active_tasks = 0;
    assert_eq!(app.composer.mode, ComposerMode::Workflow);
    assert_eq!(app.composer.workflow_id, workflow_id);
    assert!(app.composer.popover.is_none());
    app.composer.focus = ComposerFocus::Prompt;
    app.focus_pane = FocusPane::Composer;
    app.composer.set_prompt(prompt.to_owned());
    let (app_tx, log_tx) = test_channels();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.active_tasks.len(),
        1,
        "expected exactly one queued task for {workflow_id}; submission error: {:?}",
        app.error_message
    );
    assert!(
        app.error_message.is_none(),
        "workflow {workflow_id} submission error: {:?}",
        app.error_message
    );
    let active = app.active_tasks.values().next().unwrap();
    assert_eq!(
        active.workflow_id, workflow_id,
        "queued task workflow mismatch; submission error: {:?}",
        app.error_message
    );
    assert_eq!(
        active.phase,
        super::super::scheduler::ActiveTaskPhase::Queued,
        "queued task phase for {workflow_id}; submission error: {:?}",
        app.error_message
    );
    assert!(
        !active.has_worker(),
        "queued task for {workflow_id} must not have a worker"
    );
    let task_dir = active
        .task_dir
        .as_deref()
        .unwrap_or_else(|| panic!("queued task for {workflow_id} has no task directory"));
    let metadata = read_active_task_metadata(active);
    assert_eq!(
        metadata.workflow_id, workflow_id,
        "durable workflow mismatch; submission error: {:?}",
        app.error_message
    );
    assert_same_path(&metadata.target, target);
    assert_eq!(
        metadata.status,
        TaskStatus::Queued,
        "queued task metadata status for {workflow_id}"
    );
    assert!(
        metadata.step_executions.is_empty(),
        "queued task for {workflow_id} must not have step executions"
    );
    assert!(
        metadata.steps.iter().all(|step| {
            step.status == StepStatus::Pending && step.attempts == 0 && step.started_at.is_none()
        }),
        "queued task for {workflow_id} must not have started steps: {:?}",
        metadata.steps
    );
    let manifest = super::super::scheduler::read_tui_launch_manifest(task_dir)
        .unwrap_or_else(|error| panic!("reading launch manifest for {workflow_id}: {error:#}"));
    match &manifest.operation {
        crate::launch_manifest::TuiLaunchOperation::Start {
            workflow_id: manifest_workflow,
            input,
            jobs,
            ..
        } => {
            assert_eq!(manifest_workflow, workflow_id);
            assert_same_path(&input.target, target);
            assert_eq!(input.user_prompt, prompt);
            assert_eq!(*jobs, 1);
        }
        crate::launch_manifest::TuiLaunchOperation::Resume { .. } => {
            panic!("expected a start manifest for {workflow_id}")
        }
    }
    let metadata_options = metadata
        .runtime_options
        .as_ref()
        .unwrap_or_else(|| panic!("missing durable runtime_options for {workflow_id}"));
    muse_assert_runtime_options(
        metadata_options,
        workflow_id,
        expected_steps,
        "metadata.runtime_options",
    );
    let manifest_options = manifest
        .workflow_options()
        .unwrap_or_else(|| panic!("missing manifest workflow_options for {workflow_id}"));
    muse_assert_runtime_options(
        manifest_options,
        workflow_id,
        expected_steps,
        "manifest.workflow_options",
    );
    let base = super::super::scheduler::task_base_from_task_dir(task_dir, metadata.id)
        .unwrap_or_else(|error| panic!("task base for {workflow_id}: {error:#}"));
    assert_same_path(&base, root);
    // prospective_models reapplies the current diagram, so check both durable snapshots first.
    let (prospective_options, config, catalog) =
        crate::task_runner::prospective_models(&base, &metadata)
            .unwrap_or_else(|error| panic!("prospective models for {workflow_id}: {error:#}"));
    muse_assert_runtime_options(
        &prospective_options,
        workflow_id,
        expected_steps,
        "prospective options",
    );
    let graph = metadata
        .graph
        .as_ref()
        .unwrap_or_else(|| panic!("missing durable graph for {workflow_id}"));
    for expected in expected_steps {
        assert_eq!(expected.workflow_id, workflow_id);
        let step = graph
            .step(expected.step_id)
            .unwrap_or_else(|| panic!("{workflow_id}: missing graph step {}", expected.step_id));
        let role = crate::task_runner::selected_role(step, &prospective_options, &metadata);
        assert_eq!(
            role,
            Some(expected.role),
            "{workflow_id}/{}: selected role mismatch",
            expected.step_id
        );
        let (harness, resolved) = crate::task_runner::resolved_step_harness_options(
            step,
            role,
            &prospective_options,
            &config,
            &catalog,
        );
        assert_eq!(
            harness,
            HarnessKind::Muse,
            "{workflow_id}/{}: resolved harness mismatch",
            expected.step_id
        );
        assert_eq!(
            resolved.model.as_deref(),
            expected.effective_model,
            "{workflow_id}/{}: resolved model mismatch",
            expected.step_id
        );
        assert_eq!(
            resolved.effort.as_deref(),
            expected.effective_effort,
            "{workflow_id}/{}: resolved effort mismatch",
            expected.step_id
        );
    }
    if workflow_id == "plan_implement_review" {
        let git = graph.step("git").unwrap();
        assert_eq!(git.harness_role, Some(HarnessRole::Git));
        assert!(
            matches!(
                git.tool_spec(),
                Some(crate::workflows::types::ToolSpec::Git { .. })
            ),
            "git must be the harness-backed Git tool step"
        );
        let tests = graph.step("tests").unwrap();
        assert_eq!(tests.harness_role, None);
        assert!(
            matches!(
                tests.tool_spec(),
                Some(crate::workflows::types::ToolSpec::RunTests { .. })
            ),
            "tests must remain the RunTests tool step"
        );
        assert!(
            crate::task_runner::selected_role(tests, &prospective_options, &metadata).is_none(),
            "tests tool step must not resolve a harness role"
        );
    }
    (config, catalog)
}

fn muse_assert_restart_context(
    app: &mut TuiApp,
    root: &Utf8Path,
    workflow_id: &str,
    expected_steps: &[MuseStepExpectation],
) {
    muse_assert_persisted_and_rendered(
        app,
        root,
        workflow_id,
        expected_steps,
        &format!("restored {workflow_id}"),
    );
}

#[derive(Clone, Copy)]
enum MuseEdits {
    ProviderOnly,
    ModelAndEffort,
}

#[test]
fn workflow_composer_muse_supported_catalog_persists_restores_and_launches_all_editable_steps() {
    for workflow_id in ["plan_implement_review", "ask"] {
        muse_run_explicit_workflow(workflow_id, MuseEdits::ProviderOnly);
    }
}

fn muse_independent_effort(step_id: &str) -> &'static str {
    match step_id {
        "plan" | "implement" | "git" => "low",
        "replan" | "refactor" | "review" | "ask" => "medium",
        other => panic!("unexpected Muse step for independent effort edits: {other:?}"),
    }
}

fn muse_run_explicit_workflow(workflow_id: &'static str, edits: MuseEdits) {
    let (_temp, root) = temp_git_root();
    crate::harness_catalog::save_tui_model_catalog(&root, &muse_test_picker_catalog()).unwrap();
    let mut app = muse_fresh_app(&root);
    muse_prepare_workflow_app(&mut app, workflow_id, &root);
    assert!(
        app.workflow_overrides.is_empty(),
        "expected fresh overrides for {workflow_id}"
    );
    let targets = muse_workflow_targets(workflow_id);
    assert_eq!(targets.len(), if workflow_id == "ask" { 1 } else { 6 });
    let mut expectations = Vec::new();
    for (index, (target_workflow, step_id)) in targets.iter().copied().enumerate() {
        assert_eq!(target_workflow, workflow_id);
        let step = app
            .workflow_graph_for_id(workflow_id)
            .unwrap()
            .step(step_id)
            .unwrap()
            .clone();
        assert_ne!(
            app.effective_workflow_step_profile(workflow_id, &step)
                .harness,
            HarnessKind::Muse,
            "{workflow_id}/{step_id} must start on a non-Muse provider"
        );
        let use_mouse = index % 2 == 0;
        let role = muse_expected_role(workflow_id, step_id);
        muse_select_harness(&mut app, workflow_id, step_id, use_mouse);
        expectations.push(MuseStepExpectation::explicit(
            workflow_id,
            step_id,
            role,
            Some("muse-ember-1.1"),
            Some("max"),
        ));
        muse_assert_persisted_and_rendered(
            &mut app,
            &root,
            workflow_id,
            &expectations,
            &format!("{workflow_id}/{step_id} initial Muse selection"),
        );

        if matches!(edits, MuseEdits::ProviderOnly) {
            continue;
        }
        muse_select_model_entry(&mut app, workflow_id, step_id, "muse-wonder-1.0", use_mouse);
        *expectations.last_mut().unwrap() = MuseStepExpectation::explicit(
            workflow_id,
            step_id,
            role,
            Some("muse-wonder-1.0"),
            None,
        );
        muse_assert_persisted_and_rendered(
            &mut app,
            &root,
            workflow_id,
            &expectations,
            &format!("{workflow_id}/{step_id} model edit clears effort"),
        );

        let effort = muse_independent_effort(step_id);
        muse_select_effort_entry(&mut app, workflow_id, step_id, effort, use_mouse);
        *expectations.last_mut().unwrap() = MuseStepExpectation::explicit(
            workflow_id,
            step_id,
            role,
            Some("muse-wonder-1.0"),
            Some(effort),
        );
        muse_assert_persisted_and_rendered(
            &mut app,
            &root,
            workflow_id,
            &expectations,
            &format!("{workflow_id}/{step_id} independent effort edit"),
        );
    }
    drop(app);

    let mut app = muse_restart_workflow_app(&root, workflow_id, &root);
    assert_eq!(
        app.workflow_target_git_root.as_deref(),
        Some(root.as_path())
    );
    muse_assert_restart_context(&mut app, &root, workflow_id, &expectations);
    muse_submit_and_verify(
        &mut app,
        &root,
        &root,
        workflow_id,
        "Verify persisted Muse selections",
        &expectations,
    );
}

#[test]
fn workflow_composer_muse_independent_edits_keep_efforts_through_restart_and_launch() {
    for workflow_id in ["plan_implement_review", "ask"] {
        muse_run_explicit_workflow(workflow_id, MuseEdits::ModelAndEffort);
    }
}

fn muse_nested_target_repo(root: &Utf8Path) -> (Utf8PathBuf, Utf8PathBuf) {
    let nested = root.join("nested");
    let subdir = nested.join("src");
    fs::create_dir_all(&subdir).unwrap();
    init_git_repo(&nested);
    fs::write(subdir.join("tracked.txt"), "nested\n").unwrap();
    commit_all(&nested, "initial");
    (nested, subdir)
}

#[test]
fn workflow_composer_muse_unconfirmed_target_ember_suppresses_inherited_effort() {
    let (_temp, root) = temp_git_root();
    crate::harness_catalog::save_tui_model_catalog(&root, &muse_test_picker_catalog()).unwrap();
    muse_persist_role_profile(
        &root,
        HarnessRole::ImplementMedium,
        HarnessKind::Muse,
        Some("muse-wonder-1.0"),
        Some("low"),
    );
    let (nested, nested_src) = muse_nested_target_repo(&root);
    let target_catalog = muse_test_catalog_with_models(
        vec![muse_test_model(
            "muse-ember-1.1",
            &["medium", "high"],
            Some("medium"),
            false,
        )],
        &[],
        &["max"],
    );
    crate::harness_catalog::save_tui_model_catalog(&nested, &target_catalog).unwrap();
    muse_persist_role_profile(
        &nested,
        HarnessRole::ImplementMedium,
        HarnessKind::Muse,
        None,
        Some("medium"),
    );

    let workflow_id = "plan_implement_review";
    let step_id = "implement";
    let mut app = muse_fresh_app(&root);
    muse_prepare_workflow_app(&mut app, workflow_id, &nested_src);
    let cache = app
        .workflow_target_settings_cache
        .as_ref()
        .expect("nested target settings cache");
    assert_same_path(&cache.root, &nested);
    let step = app
        .workflow_graph_for_id(workflow_id)
        .unwrap()
        .step(step_id)
        .unwrap()
        .clone();
    let options_before = app.workflow_options(workflow_id);
    assert!(
        crate::task_runner::automatic_roles(&step, &options_before).is_some(),
        "Implement must start in automatic difficulty mode"
    );
    assert!(options_before.harness_override_for_step(step_id).is_none());
    let effective_before = app.effective_workflow_step_profile(workflow_id, &step);
    assert_eq!(effective_before.harness, HarnessKind::Muse);
    assert_eq!(
        effective_before.model.as_deref(),
        Some("muse-ember-1.1"),
        "selected target role profile must not use the workspace model"
    );
    assert_eq!(
        effective_before.effort.as_deref(),
        Some("medium"),
        "selected target role profile must not use the workspace effort"
    );
    assert_muse_defaults(&app, workflow_id, Some("muse-ember-1.1"), None);
    let model_entries = muse_model_entries(&app, workflow_id, step_id);
    assert!(
        model_entries
            .iter()
            .any(|(value, _)| value == "muse-ember-1.1"),
        "target catalog must offer Ember: {model_entries:?}"
    );
    let effort_entries = muse_effort_entries(&app, workflow_id, step_id);
    assert!(
        effort_entries.iter().any(|(value, _)| value == "max"),
        "unconfirmed max must remain available as a fallback: {effort_entries:?}"
    );

    muse_select_harness(&mut app, workflow_id, step_id, true);
    let expectations = [MuseStepExpectation::explicit(
        workflow_id,
        step_id,
        HarnessRole::ImplementMedium,
        Some("muse-ember-1.1"),
        None,
    )];
    muse_assert_persisted_and_rendered(
        &mut app,
        &root,
        workflow_id,
        &expectations,
        "selected target Ember without confirmed max",
    );
    let effort_entries = muse_effort_entries(&app, workflow_id, step_id);
    assert!(
        effort_entries.iter().any(|(value, _)| value == "max"),
        "fallback max must remain offered after selecting Ember: {effort_entries:?}"
    );
    assert!(
        !tui_config_path(&nested).exists(),
        "workflow overrides must stay in the owning workspace"
    );
    drop(app);

    let mut app = muse_restart_workflow_app(&root, workflow_id, &nested_src);
    let cache = app
        .workflow_target_settings_cache
        .as_ref()
        .expect("restored nested target settings cache");
    assert_same_path(&cache.root, &nested);
    assert_muse_defaults(&app, workflow_id, Some("muse-ember-1.1"), None);
    let restored_role_profile = crate::harness_config::profile_for_role_or_default(
        &cache.config,
        HarnessRole::ImplementMedium,
    );
    assert_eq!(restored_role_profile.harness, HarnessKind::Muse);
    assert_eq!(restored_role_profile.model, None);
    assert_eq!(restored_role_profile.effort.as_deref(), Some("medium"));
    muse_assert_restart_context(&mut app, &root, workflow_id, &expectations);
    let (config, catalog) = muse_submit_and_verify(
        &mut app,
        &root,
        &nested_src,
        workflow_id,
        "Verify nested target unconfirmed max selection",
        &expectations,
    );
    let role_profile =
        crate::harness_config::profile_for_role_or_default(&config, HarnessRole::ImplementMedium);
    assert_eq!(role_profile.harness, HarnessKind::Muse);
    assert_eq!(role_profile.model, None);
    assert_eq!(role_profile.effort.as_deref(), Some("medium"));
    assert!(
        catalog
            .efforts_for_model(HarnessKind::Muse, "muse-ember-1.1")
            .is_none(),
        "runner resolution must use the nested target catalog without confirmed Ember efforts"
    );
    assert!(!tui_config_path(&nested).exists());
}

#[test]
fn workflow_composer_muse_conflicting_target_missing_ember_inherits_review_high_muse_profile() {
    let (_temp, root) = temp_git_root();
    crate::harness_catalog::save_tui_model_catalog(&root, &muse_test_picker_catalog()).unwrap();
    muse_persist_role_profile(
        &root,
        HarnessRole::ReviewHigh,
        HarnessKind::Muse,
        Some("muse-wonder-1.0"),
        Some("low"),
    );
    let (nested, nested_src) = muse_nested_target_repo(&root);
    let target_catalog = muse_test_catalog_with_models(
        vec![muse_test_model(
            "muse-wonder-1.0",
            &["low", "medium", "high"],
            Some("low"),
            true,
        )],
        &["muse-wonder-1.0"],
        &["high"],
    );
    crate::harness_catalog::save_tui_model_catalog(&nested, &target_catalog).unwrap();
    muse_persist_role_profile(
        &nested,
        HarnessRole::ReviewHigh,
        HarnessKind::Muse,
        Some("muse-wonder-1.0"),
        Some("medium"),
    );

    let workflow_id = "plan_implement_review";
    let step_id = "review";
    let mut app = muse_fresh_app(&root);
    muse_prepare_workflow_app(&mut app, workflow_id, &nested_src);
    let cache = app
        .workflow_target_settings_cache
        .as_ref()
        .expect("nested target settings cache");
    assert_same_path(&cache.root, &nested);
    let step = app
        .workflow_graph_for_id(workflow_id)
        .unwrap()
        .step(step_id)
        .unwrap()
        .clone();
    let options_before = app.workflow_options(workflow_id);
    assert!(
        crate::task_runner::automatic_roles(&step, &options_before).is_some(),
        "Review must start in automatic difficulty mode"
    );
    assert!(options_before.harness_override_for_step(step_id).is_none());
    let effective_before = app.effective_workflow_step_profile(workflow_id, &step);
    assert_eq!(effective_before.harness, HarnessKind::Muse);
    assert_eq!(effective_before.model.as_deref(), Some("muse-wonder-1.0"));
    assert_eq!(
        effective_before.effort.as_deref(),
        Some("medium"),
        "selected target role profile must not use the workspace effort"
    );
    assert_muse_defaults(&app, workflow_id, None, None);
    let model_entries = muse_model_entries(&app, workflow_id, step_id);
    assert!(
        model_entries
            .iter()
            .any(|(value, _)| value == "muse-wonder-1.0"),
        "target catalog must offer Wonder: {model_entries:?}"
    );
    assert!(
        !model_entries
            .iter()
            .any(|(value, _)| value == "muse-ember-1.1"),
        "target catalog must not offer workspace Ember: {model_entries:?}"
    );

    muse_select_harness(&mut app, workflow_id, step_id, false);
    let expectations = [MuseStepExpectation {
        workflow_id,
        step_id,
        role: HarnessRole::ReviewHigh,
        stored_model: None,
        stored_effort: None,
        effective_model: Some("muse-wonder-1.0"),
        effective_effort: Some("medium"),
    }];
    muse_assert_persisted_and_rendered(
        &mut app,
        &root,
        workflow_id,
        &expectations,
        "selected target missing Ember inherits ReviewHigh profile",
    );
    assert!(
        !tui_config_path(&nested).exists(),
        "workflow overrides must stay in the owning workspace"
    );
    drop(app);

    let mut app = muse_restart_workflow_app(&root, workflow_id, &nested_src);
    let cache = app
        .workflow_target_settings_cache
        .as_ref()
        .expect("restored nested target settings cache");
    assert_same_path(&cache.root, &nested);
    assert_muse_defaults(&app, workflow_id, None, None);
    let restored_role_profile =
        crate::harness_config::profile_for_role_or_default(&cache.config, HarnessRole::ReviewHigh);
    assert_eq!(restored_role_profile.harness, HarnessKind::Muse);
    assert_eq!(
        restored_role_profile.model.as_deref(),
        Some("muse-wonder-1.0")
    );
    assert_eq!(restored_role_profile.effort.as_deref(), Some("medium"));
    muse_assert_restart_context(&mut app, &root, workflow_id, &expectations);
    let (config, catalog) = muse_submit_and_verify(
        &mut app,
        &root,
        &nested_src,
        workflow_id,
        "Verify nested target inherited Review selection",
        &expectations,
    );
    let role_profile =
        crate::harness_config::profile_for_role_or_default(&config, HarnessRole::ReviewHigh);
    assert_eq!(role_profile.harness, HarnessKind::Muse);
    assert_eq!(role_profile.model.as_deref(), Some("muse-wonder-1.0"));
    assert_eq!(role_profile.effort.as_deref(), Some("medium"));
    let target_models = catalog
        .models_for_harness(HarnessKind::Muse)
        .into_iter()
        .map(|model| model.value)
        .collect::<Vec<_>>();
    assert_eq!(target_models, ["muse-wonder-1.0"]);
    assert_eq!(
        catalog.efforts_for_model(HarnessKind::Muse, "muse-wonder-1.0"),
        Some(vec![
            "low".to_owned(),
            "medium".to_owned(),
            "high".to_owned()
        ])
    );
    assert!(!tui_config_path(&nested).exists());
}

#[test]
fn workflow_composer_muse_empty_catalog_without_role_settings_persists_only_provider() {
    let (_temp, root) = temp_git_root();
    crate::harness_catalog::save_tui_model_catalog(
        &root,
        &muse_test_catalog_with_models(vec![], &[], &[]),
    )
    .unwrap();
    muse_persist_role_profile(
        &root,
        HarnessRole::WorkflowPlan,
        HarnessKind::Codex,
        Some("gpt-6.3-astra"),
        Some("high"),
    );
    let workflow_id = "plan_implement_review";
    let step_id = "plan";
    let mut app = muse_fresh_app(&root);
    muse_prepare_workflow_app(&mut app, workflow_id, &root);
    let step = app
        .workflow_graph_for_id(workflow_id)
        .unwrap()
        .step(step_id)
        .unwrap()
        .clone();
    assert!(
        app.workflow_options(workflow_id)
            .harness_override_for_step(step_id)
            .is_none()
    );
    let effective_before = app.effective_workflow_step_profile(workflow_id, &step);
    assert_eq!(effective_before.harness, HarnessKind::Codex);
    assert_eq!(effective_before.model.as_deref(), Some("gpt-6.3-astra"));
    assert_eq!(effective_before.effort.as_deref(), Some("high"));
    assert!(
        app.model_catalog
            .harness(HarnessKind::Muse)
            .models
            .is_empty()
    );
    assert_muse_defaults(&app, workflow_id, None, None);

    muse_select_harness(&mut app, workflow_id, step_id, true);
    let expectations = [MuseStepExpectation {
        workflow_id,
        step_id,
        role: HarnessRole::WorkflowPlan,
        stored_model: None,
        stored_effort: None,
        effective_model: Some("muse-ember-1.1"),
        effective_effort: Some("max"),
    }];
    muse_assert_persisted_and_rendered(
        &mut app,
        &root,
        workflow_id,
        &expectations,
        "empty Muse catalog without Muse role settings",
    );
    let saved = muse_config_json(&root);
    let step_json = &saved["workflow_overrides"][workflow_id][step_id];
    assert_eq!(step_json, &json!({"harness": "muse"}));
    drop(app);

    let mut app = muse_restart_workflow_app(&root, workflow_id, &root);
    muse_assert_restart_context(&mut app, &root, workflow_id, &expectations);
    let (config, catalog) = muse_submit_and_verify(
        &mut app,
        &root,
        &root,
        workflow_id,
        "Verify empty Muse catalog selection",
        &expectations,
    );
    let plan_profile =
        crate::harness_config::profile_for_role_or_default(&config, HarnessRole::WorkflowPlan);
    assert_eq!(plan_profile.harness, HarnessKind::Codex);
    assert_eq!(plan_profile.model.as_deref(), Some("gpt-6.3-astra"));
    assert_eq!(plan_profile.effort.as_deref(), Some("high"));
    assert!(catalog.harness(HarnessKind::Muse).models.is_empty());
}

#[test]
fn workflow_composer_muse_persist_failure_keeps_last_successful_selection_across_restart() {
    let (_temp, root) = temp_git_root();
    crate::harness_catalog::save_tui_model_catalog(&root, &muse_test_picker_catalog()).unwrap();
    let workflow_id = "plan_implement_review";
    let step_id = "plan";
    let mut app = muse_fresh_app(&root);
    muse_prepare_workflow_app(&mut app, workflow_id, &root);

    muse_select_harness(&mut app, workflow_id, step_id, true);
    let mut expectations = [MuseStepExpectation::explicit(
        workflow_id,
        step_id,
        HarnessRole::WorkflowPlan,
        Some("muse-ember-1.1"),
        Some("max"),
    )];
    muse_assert_persisted_and_rendered(
        &mut app,
        &root,
        workflow_id,
        &expectations,
        "persistence failure initial Muse selection",
    );
    muse_select_model_entry(&mut app, workflow_id, step_id, "muse-wonder-1.0", false);
    expectations[0] = MuseStepExpectation::explicit(
        workflow_id,
        step_id,
        HarnessRole::WorkflowPlan,
        Some("muse-wonder-1.0"),
        None,
    );
    muse_assert_persisted_and_rendered(
        &mut app,
        &root,
        workflow_id,
        &expectations,
        "persistence failure last successful Wonder selection",
    );
    let path = tui_config_path(&root);
    let before = fs::read(&path).unwrap();
    let fault = crate::artifacts::set_before_persist_fault_hook({
        let path = path.clone();
        move |persist_path| {
            if persist_path == path.as_std_path() {
                anyhow::bail!("injected Muse selection persist failure");
            }
            Ok(())
        }
    });
    muse_select_effort_entry(&mut app, workflow_id, step_id, "low", true);
    let warning = app.config_warning.as_deref().unwrap_or_default();
    assert!(
        warning.contains("TUI config save failed"),
        "TUI must report the save failure, got {warning:?}"
    );
    assert!(
        warning.contains("injected Muse selection persist failure"),
        "TUI warning must include the injected failure, got {warning:?}"
    );
    let rendered = {
        let _guard = super::super::guarded_fs::forbid_io();
        render_to_text(&mut app, 200, 30)
    };
    assert!(
        rendered.contains("TUI config save failed"),
        "rendered TUI must report the save failure: {rendered}"
    );
    assert_eq!(
        fs::read(&path).unwrap(),
        before,
        "failed persistence must leave the previously persisted file byte-for-byte unchanged"
    );
    drop(fault);
    drop(app);

    let mut app = muse_restart_workflow_app(&root, workflow_id, &root);
    assert!(
        app.config_warning.is_none(),
        "restart must not retain the injected save warning: {:?}",
        app.config_warning
    );
    muse_assert_restart_context(&mut app, &root, workflow_id, &expectations);
    muse_submit_and_verify(
        &mut app,
        &root,
        &root,
        workflow_id,
        "Verify last persisted Muse selection after failed effort save",
        &expectations,
    );
}
