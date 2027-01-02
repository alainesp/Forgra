use super::*;
use crate::harness_config::RefactorMinimum;
use crate::tui::{
    composer_workflow_plan_auxiliary_glyph, display_width, load_workflow_target_settings,
};

const WORKFLOW: &str = "plan_implement_review";

fn plan_aux_app(root: Utf8PathBuf, icon_mode: IconMode) -> TuiApp {
    let mut app = test_app(root);
    app.icon_mode = icon_mode;
    app.composer.mode = ComposerMode::Workflow;
    app.composer.workflow_id = WORKFLOW.to_owned();
    app.composer.focus = ComposerFocus::Prompt;
    app.composer.workflow_preview_reveal_step = None;
    app.focus_pane = FocusPane::Main;
    app
}

fn plan_aux_hit(app: &TuiApp, action: PlanAuxiliaryAction) -> ComposerWorkflowPlanAuxiliaryHit {
    app.layout
        .composer_workflow_plan_auxiliary_hits
        .iter()
        .find(|hit| hit.action == action)
        .cloned()
        .unwrap_or_else(|| panic!("no plan auxiliary hit for {action:?}"))
}

fn plan_title_hit(app: &TuiApp) -> ComposerWorkflowTitleHit {
    app.layout
        .composer_workflow_title_hits
        .iter()
        .find(|hit| hit.step_id == "plan")
        .cloned()
        .expect("no plan title hit")
}

#[test]
fn plan_auxiliary_glyphs_are_single_cell_in_every_icon_mode() {
    for (mode, classification, labeling) in [
        (IconMode::Ascii, "C", "L"),
        (IconMode::Unicode, "◈", "⚑"),
        (IconMode::Nerd, "\u{f0e4}", "\u{f02b}"),
    ] {
        assert_eq!(
            composer_workflow_plan_auxiliary_glyph(PlanAuxiliaryAction::Classification, mode),
            classification
        );
        assert_eq!(
            composer_workflow_plan_auxiliary_glyph(PlanAuxiliaryAction::Labeling, mode),
            labeling
        );
        assert_eq!(display_width(classification), 1);
        assert_eq!(display_width(labeling), 1);
    }
}

#[test]
fn plan_auxiliary_icons_render_right_aligned_with_colors_non_overlapping_hits_and_neutral_gap() {
    for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
        let (_temp, root) = temp_git_root();
        let mut app = plan_aux_app(root, mode);
        let c_glyph =
            composer_workflow_plan_auxiliary_glyph(PlanAuxiliaryAction::Classification, mode);
        let l_glyph = composer_workflow_plan_auxiliary_glyph(PlanAuxiliaryAction::Labeling, mode);

        let buffer = render_to_buffer(&mut app, 220, 44);
        let c_hit = plan_aux_hit(&app, PlanAuxiliaryAction::Classification);
        let l_hit = plan_aux_hit(&app, PlanAuxiliaryAction::Labeling);
        let title = plan_title_hit(&app);

        assert_eq!(c_hit.step_id, "plan");
        assert_eq!(l_hit.step_id, "plan");
        assert_eq!(c_hit.area.height, 1);
        assert_eq!(l_hit.area.height, 1);
        assert_eq!(c_hit.area.y, title.area.y);
        assert_eq!(l_hit.area.y, title.area.y);
        assert_eq!(c_hit.area.width, 2);
        assert_eq!(l_hit.area.width, 2);

        // Leading space + Classification glyph, neutral middle gap, Labeling glyph + trailing space, then border.
        let y = title.area.y;
        let gap_x = c_hit.area.x + 2;
        assert_eq!(l_hit.area.x, gap_x + 1);
        assert_eq!(buffer[(c_hit.area.x, y)].symbol(), " ");
        assert_eq!(buffer[(c_hit.area.x + 1, y)].symbol(), c_glyph);
        assert_eq!(buffer[(gap_x, y)].symbol(), " ");
        assert_eq!(buffer[(l_hit.area.x, y)].symbol(), l_glyph);
        assert_eq!(buffer[(l_hit.area.x + 1, y)].symbol(), " ");
        let border = buffer[(l_hit.area.x + 2, y)].symbol();
        assert!(border == "│" || border == "|", "border {border:?}");

        // PLAN title stays aligned and never overlaps Classification hit.
        let (title_col, _) = text_position_in_row(&buffer, "PLAN", y).expect("PLAN in row");
        assert_eq!(title_col, title.area.x);
        assert!(title.area.x + title.area.width <= c_hit.area.x);

        // Both enabled by default -> accent foreground, not bold/underlined while unfocused.
        let c_cell = &buffer[(c_hit.area.x + 1, y)];
        let l_cell = &buffer[(l_hit.area.x, y)];
        assert_eq!(c_cell.fg, app.palette.accent);
        assert_eq!(l_cell.fg, app.palette.accent);
        assert!(!c_cell.modifier.contains(Modifier::BOLD));
        assert!(!l_cell.modifier.contains(Modifier::BOLD));

        // Clicking the neutral gap does not open PlanAuxiliary.
        app.handle_composer_mouse_down(gap_x, y);
        assert!(app.composer.popover.is_none());

        // Disable classification only -> muted gray vs accent labeling.
        app.forgra_config.classification.enabled = false;
        let buffer = render_to_buffer(&mut app, 220, 44);
        assert_eq!(buffer[(c_hit.area.x + 1, y)].fg, app.palette.muted);
        assert_eq!(buffer[(l_hit.area.x, y)].fg, app.palette.accent);

        // Disable labeling as well -> both muted gray.
        app.forgra_config.labeling.enabled = false;
        let buffer = render_to_buffer(&mut app, 220, 44);
        assert_eq!(buffer[(c_hit.area.x + 1, y)].fg, app.palette.muted);
        assert_eq!(buffer[(l_hit.area.x, y)].fg, app.palette.muted);
    }
}

#[test]
fn ask_workflow_omits_plan_auxiliary_icons_and_minimal_plan_box_never_collides() {
    let (_temp, root) = temp_git_root();
    let mut app = plan_aux_app(root, IconMode::Unicode);
    app.composer.workflow_id = "ask".to_owned();
    let _buffer = render_to_buffer(&mut app, 220, 44);
    assert!(app.layout.composer_workflow_plan_auxiliary_hits.is_empty());

    // Switch back to plan_implement_review with minimal detail row ("Auto/Auto")
    // and narrow viewport forcing Minimal density.
    app.composer.workflow_id = WORKFLOW.to_owned();
    app.forgra_config.harness_profiles.insert(
        "plan_min".to_owned(),
        HarnessProfile {
            opencode_agent: None,
            harness: HarnessKind::Claude,
            model: None,
            effort: None,
            codex_service_tier: None,
            codex_sandbox: None,
            approval_policy: None,
        },
    );
    app.forgra_config
        .roles
        .insert(HarnessRole::WorkflowPlan, "plan_min".to_owned());
    let buffer = render_to_buffer(&mut app, 70, 44);
    let title = plan_title_hit(&app);
    let c_hit = plan_aux_hit(&app, PlanAuxiliaryAction::Classification);
    let l_hit = plan_aux_hit(&app, PlanAuxiliaryAction::Labeling);
    assert!(title.area.x + title.area.width <= c_hit.area.x);
    assert_eq!(c_hit.area.x + c_hit.area.width + 1, l_hit.area.x);
    assert_eq!(buffer[(c_hit.area.x + 1, title.area.y)].symbol(), "◈");
    assert_eq!(buffer[(l_hit.area.x, title.area.y)].symbol(), "⚑");
}

#[test]
fn plan_auxiliary_icons_clip_with_horizontal_scroll() {
    for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
        let (_temp, root) = temp_git_root();
        let mut app = plan_aux_app(root, mode);
        let c_glyph =
            composer_workflow_plan_auxiliary_glyph(PlanAuxiliaryAction::Classification, mode);
        let l_glyph = composer_workflow_plan_auxiliary_glyph(PlanAuxiliaryAction::Labeling, mode);

        let buffer = render_to_buffer(&mut app, 80, 44);
        let c_hit = plan_aux_hit(&app, PlanAuxiliaryAction::Classification);
        let l_hit = plan_aux_hit(&app, PlanAuxiliaryAction::Labeling);
        let preview = app.layout.composer_workflow_preview_area.expect("preview");
        let content_c =
            (c_hit.area.x + 1 - preview.x) as usize + app.composer.workflow_preview_scroll_x;
        let content_l =
            (l_hit.area.x - preview.x) as usize + app.composer.workflow_preview_scroll_x;
        assert_eq!(buffer[(c_hit.area.x + 1, c_hit.area.y)].symbol(), c_glyph);
        assert_eq!(buffer[(l_hit.area.x, l_hit.area.y)].symbol(), l_glyph);

        // Scroll past Classification glyph: Classification hit disappears, Labeling remains visible.
        app.composer.workflow_preview_scroll_x = content_c + 1;
        let buffer = render_to_buffer(&mut app, 80, 44);
        assert!(
            !app.layout
                .composer_workflow_plan_auxiliary_hits
                .iter()
                .any(|hit| hit.action == PlanAuxiliaryAction::Classification)
        );
        let l_hit = plan_aux_hit(&app, PlanAuxiliaryAction::Labeling);
        assert_eq!(l_hit.area.width, 2);
        assert_eq!(buffer[(l_hit.area.x, l_hit.area.y)].symbol(), l_glyph);

        // Scroll past Labeling glyph: only its trailing padding cell remains in the hit rect.
        app.composer.workflow_preview_scroll_x = content_l + 1;
        let buffer = render_to_buffer(&mut app, 80, 44);
        let l_hit = plan_aux_hit(&app, PlanAuxiliaryAction::Labeling);
        assert_eq!(l_hit.area.x, preview.x);
        assert_eq!(l_hit.area.width, 1);
        assert_ne!(buffer[(l_hit.area.x, l_hit.area.y)].symbol(), l_glyph);

        // Fully off-screen: neither hit exists.
        app.composer.workflow_preview_scroll_x = content_l + 5;
        let _buffer = render_to_buffer(&mut app, 80, 44);
        assert!(app.layout.composer_workflow_plan_auxiliary_hits.is_empty());
    }
}

#[test]
fn focused_plan_styling_and_keyboard_title_menu_flow() {
    let (_temp, root) = temp_git_root();
    let (app_tx, log_tx) = test_channels();
    let mut app = plan_aux_app(root, IconMode::Unicode);
    app.forgra_config.labeling.enabled = false;
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Target;

    // Default Replan is Disabled: Tab moves Target -> Plan -> Implement.
    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.focus, ComposerFocus::Plan);

    // Focused Plan highlights PLAN and adds BOLD | UNDERLINED to both icons while keeping enabled/disabled colors.
    let buffer = render_to_buffer(&mut app, 220, 44);
    let title = plan_title_hit(&app);
    let c_hit = plan_aux_hit(&app, PlanAuxiliaryAction::Classification);
    let l_hit = plan_aux_hit(&app, PlanAuxiliaryAction::Labeling);
    let title_cell = &buffer[(title.area.x, title.area.y)];
    assert_eq!(title_cell.fg, app.palette.accent);
    assert!(
        title_cell
            .modifier
            .contains(Modifier::BOLD | Modifier::UNDERLINED)
    );
    let c_cell = &buffer[(c_hit.area.x + 1, c_hit.area.y)];
    let l_cell = &buffer[(l_hit.area.x, l_hit.area.y)];
    assert_eq!(c_cell.fg, app.palette.accent);
    assert!(
        c_cell
            .modifier
            .contains(Modifier::BOLD | Modifier::UNDERLINED)
    );
    assert_eq!(l_cell.fg, app.palette.muted);
    assert!(
        l_cell
            .modifier
            .contains(Modifier::BOLD | Modifier::UNDERLINED)
    );

    // Next Tab goes to Implement (Replan disabled), Shift+Tab returns to Plan.
    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.focus, ComposerFocus::Implement);
    app.handle_key(
        KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.focus, ComposerFocus::Plan);

    // With Replan enabled, Tab moves Plan -> ReplanDifficulty -> Implement.
    app.forgra_config.replan.minimum_difficulty = RefactorMinimum::High;
    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.focus, ComposerFocus::ReplanDifficulty);
    app.handle_key(
        KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.focus, ComposerFocus::Plan);

    // Enter on Plan opens Plan title menu with Classification and Labeling at the top.
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowTitleMenu { ref step_id, selected: 0 }) if step_id == "plan"
    ));
    let menu_text = render_to_text(&mut app, 220, 44);
    assert!(menu_text.contains("Classification: Enabled"), "{menu_text}");
    assert!(menu_text.contains("Labeling: Disabled"), "{menu_text}");

    // Activate Classification entry -> opens PlanAuxiliary(Classification).
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::PlanAuxiliary(ref dialog))
            if dialog.action == PlanAuxiliaryAction::Classification
    ));

    // Esc dismisses and restores Plan focus.
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.composer.popover.is_none());
    assert_eq!(app.composer.focus, ComposerFocus::Plan);

    // Reopen title menu, move down to Labeling, Enter -> opens PlanAuxiliary(Labeling).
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
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::PlanAuxiliary(ref dialog))
            if dialog.action == PlanAuxiliaryAction::Labeling
    ));
}

#[test]
fn plan_auxiliary_dialog_content_skipped_states_and_anchoring() {
    let (_temp, root) = temp_git_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "clf_claude": {"harness": "claude", "model": "claude-haiku-4-5"},
                "lbl_opencode": {"harness": "opencode", "model": "", "effort": ""}
            },
            "roles": {
                "classification": "clf_claude",
                "labeling": "lbl_opencode"
            }
        }"#,
    );
    let mut app = plan_aux_app(root, IconMode::Unicode);
    let _buffer = render_to_buffer(&mut app, 220, 44);
    let c_hit = plan_aux_hit(&app, PlanAuxiliaryAction::Classification);
    let title = plan_title_hit(&app);

    // Click Classification icon -> anchored immediately above icon, shows Claude / compact model / Auto.
    app.handle_composer_mouse_down(c_hit.area.x + 1, c_hit.area.y);
    let buffer = render_to_buffer(&mut app, 220, 44);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Plan classification"), "{text}");
    assert!(text.contains("Status: Enabled"), "{text}");
    assert!(text.contains("Provider: Claude"), "{text}");
    assert!(text.contains("Model: Haiku 4.5"), "{text}");
    assert!(text.contains("Effort: Auto"), "{text}");
    assert!(text.contains("[ Disable ]"), "{text}");
    let body_hit = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowPlanAuxiliaryBody)
    });
    assert_eq!(body_hit.area.y + body_hit.area.height, c_hit.area.y);
    assert_eq!(body_hit.area.x, c_hit.area.x);

    // Fallback to Plan title hit when icon hits are absent, and centered fallback when neither exists.
    app.layout.composer_workflow_plan_auxiliary_hits.clear();
    let area = Rect::new(0, 0, 220, 44);
    let fallback_rect =
        app.plan_auxiliary_dialog_rect(PlanAuxiliaryAction::Classification, 32, 8, area);
    assert_eq!(fallback_rect.y + fallback_rect.height, title.area.y);
    assert_eq!(fallback_rect.x, title.area.x);
    app.layout.composer_workflow_title_hits.clear();
    let centered = app.plan_auxiliary_dialog_rect(PlanAuxiliaryAction::Classification, 32, 8, area);
    assert_eq!(centered, centered_rect(32, 8, area));

    // Enabled-but-skipped Classification: manual Implement & Review and disabled Replan & Refactor.
    app.dismiss_plan_auxiliary_dialog();
    app.forgra_config.replan.minimum_difficulty = RefactorMinimum::Disabled;
    app.forgra_config.refactor.minimum_difficulty = RefactorMinimum::Disabled;
    for step_id in ["implement", "review"] {
        assert!(
            app.update_workflow_node_override(WORKFLOW, step_id, |node| {
                node.role_selection = Some(crate::task_options::RoleSelection::Manual);
            })
        );
    }
    let buffer = render_to_buffer(&mut app, 220, 44);
    let c_hit = plan_aux_hit(&app, PlanAuxiliaryAction::Classification);
    // Icon stays accent even when skipped.
    assert_eq!(
        buffer[(c_hit.area.x + 1, c_hit.area.y)].fg,
        app.palette.accent
    );
    app.handle_composer_mouse_down(c_hit.area.x + 1, c_hit.area.y);
    let text = render_to_text(&mut app, 220, 44);
    assert!(
        text.contains("Status: Enabled (skipped: no step needs a rating)"),
        "{text}"
    );
    app.dismiss_plan_auxiliary_dialog();

    // Enabled-but-skipped Labeling (empty label definitions) + OpenCode Default fields.
    app.label_definitions.clear();
    if let Some(profile) = app.forgra_config.harness_profiles.get_mut("lbl_opencode") {
        profile.model = Some(String::new());
        profile.effort = Some(String::new());
    }
    let buffer = render_to_buffer(&mut app, 220, 44);
    let l_hit = plan_aux_hit(&app, PlanAuxiliaryAction::Labeling);
    assert_eq!(buffer[(l_hit.area.x, l_hit.area.y)].fg, app.palette.accent);
    app.handle_composer_mouse_down(l_hit.area.x, l_hit.area.y);
    let text = render_to_text(&mut app, 220, 44);
    assert!(text.contains("Task labeling"), "{text}");
    assert!(
        text.contains("Status: Enabled (skipped: no label definitions)"),
        "{text}"
    );
    assert!(text.contains("Provider: OpenCode"), "{text}");
    assert!(text.contains("Model: Default"), "{text}");
    assert!(text.contains("Effort: Default"), "{text}");
    assert!(text.contains("[ Disable ]"), "{text}");
}

#[test]
fn plan_auxiliary_toggle_persists_syncs_preview_and_quota_relevance_and_handles_dismissal() {
    let (_temp, root) = temp_git_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "clf_claude": {"harness": "claude", "model": "claude-haiku-4-5"},
                "lbl_muse": {"harness": "muse"}
            },
            "roles": {
                "classification": "clf_claude",
                "labeling": "lbl_muse"
            }
        }"#,
    );
    let (app_tx, log_tx) = test_channels();
    let mut app = plan_aux_app(root.clone(), IconMode::Unicode);
    app.composer.set_prompt("keep this draft".to_owned());
    app.composer.focus = ComposerFocus::Prompt;
    let graph = app.workflow_graph_for_id(WORKFLOW).unwrap();
    let implement = graph.step("implement").unwrap();

    // Initial state: classification enabled, 4 implement candidates, Claude & Muse relevant.
    assert_eq!(
        app.workflow_preview_profiles(WORKFLOW)
            .candidates(implement)
            .len(),
        4
    );
    app.sync_limit_relevance();
    assert!(app.limit_relevance.provider_relevant(HarnessKind::Claude));
    assert!(app.limit_relevance.provider_relevant(HarnessKind::Muse));

    // Open Classification via icon click, click inside dialog body (stays open), click outside (dismisses without saving).
    let _buffer = render_to_buffer(&mut app, 220, 44);
    let c_hit = plan_aux_hit(&app, PlanAuxiliaryAction::Classification);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            c_hit.area.x + 1,
            c_hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::PlanAuxiliary(_))
    ));
    let _buffer = render_to_buffer(&mut app, 220, 44);
    let body = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowPlanAuxiliaryBody)
    });
    let toggle = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowPlanAuxiliaryToggle)
    });
    // Clicking inside body (top-left of inner panel, not on toggle) keeps dialog open.
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            body.area.x + 1,
            body.area.y + 1,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::PlanAuxiliary(_))
    ));
    // Right-clicking toggle does not trigger save or close.
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Right),
            toggle.area.x,
            toggle.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::PlanAuxiliary(_))
    ));
    // Clicking outside dismisses without modifying config and restores Prompt focus.
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), 0, 0),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.composer.popover.is_none());
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    assert_eq!(app.composer.prompt, "keep this draft");
    assert!(app.forgra_config.classification.enabled);

    // Reopen and left-click [ Disable ].
    app.harness_limits_refresh_due = false;
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            c_hit.area.x + 1,
            c_hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let _buffer = render_to_buffer(&mut app, 220, 44);
    let toggle = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowPlanAuxiliaryToggle)
    });
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            toggle.area.x,
            toggle.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.composer.popover.is_none());
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    assert_eq!(
        app.status_message.as_deref(),
        Some("Plan classification disabled")
    );
    assert!(!app.forgra_config.classification.enabled);
    assert!(app.harness_limits_refresh_due);
    assert!(!app.limit_relevance.provider_relevant(HarnessKind::Claude));
    assert_eq!(
        app.workflow_preview_profiles(WORKFLOW)
            .candidates(implement)
            .len(),
        1
    );
    let saved = crate::runtime_config::load_validated_forgra_config(&root).unwrap();
    assert!(!saved.classification.enabled);

    // Re-render verifies muted icon, then reopen via keyboard Plan title menu and press Space to re-enable.
    let buffer = render_to_buffer(&mut app, 220, 44);
    assert_eq!(
        buffer[(c_hit.area.x + 1, c_hit.area.y)].fg,
        app.palette.muted
    );
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Plan;
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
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
    let text = render_to_text(&mut app, 220, 44);
    assert!(text.contains("Status: Disabled"), "{text}");
    assert!(text.contains("[ Enable ]"), "{text}");
    app.harness_limits_refresh_due = false;
    app.handle_key(
        KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.composer.popover.is_none());
    assert_eq!(app.composer.focus, ComposerFocus::Plan);
    assert_eq!(
        app.status_message.as_deref(),
        Some("Plan classification enabled")
    );
    assert!(app.forgra_config.classification.enabled);
    assert!(app.harness_limits_refresh_due);
    assert!(app.limit_relevance.provider_relevant(HarnessKind::Claude));
    assert_eq!(
        app.workflow_preview_profiles(WORKFLOW)
            .candidates(implement)
            .len(),
        4
    );

    // Toggle Labeling off via Enter and back on via Enter.
    let buffer = render_to_buffer(&mut app, 220, 44);
    let l_hit = plan_aux_hit(&app, PlanAuxiliaryAction::Labeling);
    assert_eq!(buffer[(l_hit.area.x, l_hit.area.y)].fg, app.palette.accent);
    app.composer.focus = ComposerFocus::Prompt;
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            l_hit.area.x,
            l_hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.harness_limits_refresh_due = false;
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.composer.popover.is_none());
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    assert_eq!(
        app.status_message.as_deref(),
        Some("Task labeling disabled")
    );
    assert!(!app.forgra_config.labeling.enabled);
    assert!(app.harness_limits_refresh_due);
    assert!(!app.limit_relevance.provider_relevant(HarnessKind::Muse));
    let saved = crate::runtime_config::load_validated_forgra_config(&root).unwrap();
    assert!(!saved.labeling.enabled);
}

#[test]
fn plan_auxiliary_cross_repo_target_persists_to_target_repo_only() {
    let (_ws_temp, ws_root) = temp_git_root();
    let (_other_temp, other_root) = temp_git_root();
    let (app_tx, log_tx) = test_channels();
    let mut app = plan_aux_app(ws_root.clone(), IconMode::Unicode);

    // Point composer target at the second repository and populate its cached settings.
    app.target_input = other_root.to_string();
    app.workflow_target_git_root = Some(other_root.clone());
    app.workflow_target_settings_cache =
        load_workflow_target_settings(&app.state_dir, Some(other_root.as_path()));
    assert!(app.workflow_target_settings_cache.is_some());

    let _buffer = render_to_buffer(&mut app, 220, 44);
    let c_hit = plan_aux_hit(&app, PlanAuxiliaryAction::Classification);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            c_hit.area.x + 1,
            c_hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let expected_hint = format!(
        "Saves to {} for new tasks",
        other_root.file_name().unwrap_or(other_root.as_str())
    );
    let text = render_to_text(&mut app, 220, 44);
    assert!(text.contains(&expected_hint), "{text}");

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.composer.popover.is_none());
    assert!(app.forgra_config.classification.enabled);
    assert!(
        !app.workflow_target_settings_cache
            .as_ref()
            .unwrap()
            .config
            .classification
            .enabled
    );
    let other_saved = crate::runtime_config::load_validated_forgra_config(&other_root).unwrap();
    assert!(!other_saved.classification.enabled);
    let ws_saved = crate::runtime_config::load_validated_forgra_config(&ws_root).unwrap();
    assert!(ws_saved.classification.enabled);
}

#[test]
fn plan_auxiliary_passive_unavailable_and_save_failure_stay_disk_free_and_keep_dialog_open() {
    // 1. Unresolved target (non-git temp_root): disk-free open/render/body-click, toggle fails cleanly.
    let (_temp, root) = temp_root();
    let (app_tx, log_tx) = test_channels();
    let mut app = plan_aux_app(root.clone(), IconMode::Unicode);
    let path = forgra_config_path(&root);
    let original = fs::read(&path).ok();
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let _buffer = render_to_buffer(&mut app, 220, 44);
        let c_hit = plan_aux_hit(&app, PlanAuxiliaryAction::Classification);
        app.handle_mouse_event_with_channels(
            mouse(
                MouseEventKind::Down(MouseButton::Left),
                c_hit.area.x + 1,
                c_hit.area.y,
            ),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        let buffer = render_to_buffer(&mut app, 220, 44);
        let (x, y) = text_position(&buffer, "Git target settings unavailable").unwrap();
        app.handle_mouse_event_with_channels(
            mouse(MouseEventKind::Down(MouseButton::Left), x, y),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        assert!(matches!(
            app.composer.popover,
            Some(ComposerPopover::PlanAuxiliary(_))
        ));
    }
    app.confirm_plan_auxiliary_toggle();
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::PlanAuxiliary(_))
    ));
    let text = render_to_text(&mut app, 220, 44);
    assert!(text.contains("Git target unavailable"), "{text}");
    assert_eq!(fs::read(&path).ok(), original);

    // 2. Passive (non-owning) TUI: disk-free open/render, toggle fails with inline error and writes nothing.
    let (_git_temp, git_root) = temp_git_root();
    let mut app = plan_aux_app(git_root.clone(), IconMode::Unicode);
    app.workspace_owner = None;
    let git_config_path = forgra_config_path(&git_root);
    let git_original = fs::read(&git_config_path).ok();
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let _buffer = render_to_buffer(&mut app, 220, 44);
        let l_hit = plan_aux_hit(&app, PlanAuxiliaryAction::Labeling);
        app.handle_mouse_event_with_channels(
            mouse(
                MouseEventKind::Down(MouseButton::Left),
                l_hit.area.x,
                l_hit.area.y,
            ),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        let _buffer = render_to_buffer(&mut app, 220, 44);
        app.confirm_plan_auxiliary_toggle();
        assert!(matches!(
            app.composer.popover,
            Some(ComposerPopover::PlanAuxiliary(_))
        ));
        let buffer = render_to_buffer(&mut app, 220, 44);
        let (ex, ey) = text_position(&buffer, "Passive TUI cannot save settings").unwrap();
        assert_eq!(buffer[(ex, ey)].fg, app.palette.error);
    }
    assert!(app.forgra_config.labeling.enabled);
    assert_eq!(fs::read(&git_config_path).ok(), git_original);

    // 3. Save failure (corrupt .forgra/config.json on disk): keeps dialog open with inline error.
    let (_bad_temp, bad_root) = temp_git_root();
    let mut app = plan_aux_app(bad_root.clone(), IconMode::Unicode);
    write_forgra_config(&bad_root, "{not valid json");
    let _buffer = render_to_buffer(&mut app, 220, 44);
    let c_hit = plan_aux_hit(&app, PlanAuxiliaryAction::Classification);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            c_hit.area.x + 1,
            c_hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.confirm_plan_auxiliary_toggle();
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::PlanAuxiliary(_))
    ));
    assert!(app.forgra_config.classification.enabled);
    let text = render_to_text(&mut app, 220, 44);
    assert!(text.contains("[ Disable ]"), "{text}");
    // Esc closes after inspecting the error.
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.composer.popover.is_none());
}
