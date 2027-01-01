use super::*;
use crate::tui::{composer_workflow_profile_glyph, display_width};

const PROFILE_WORKFLOW: &str = "plan_implement_review";

fn profile_workflow_app(root: Utf8PathBuf, icon_mode: IconMode) -> TuiApp {
    let mut app = test_app(root);
    app.icon_mode = icon_mode;
    app.composer.mode = ComposerMode::Workflow;
    app.composer.workflow_id = PROFILE_WORKFLOW.to_owned();
    app.composer.focus = ComposerFocus::Prompt;
    app.composer.workflow_preview_reveal_step = None;
    app.focus_pane = FocusPane::Main;
    app
}

fn profile_hit(app: &TuiApp, step_id: &str) -> ComposerWorkflowProfileHit {
    app.layout
        .composer_workflow_profile_hits
        .iter()
        .find(|hit| hit.step_id == step_id)
        .cloned()
        .unwrap_or_else(|| panic!("no profile hit for {step_id}"))
}

fn set_step_manual(app: &mut TuiApp, step_id: &str) {
    assert!(
        app.update_workflow_node_override(PROFILE_WORKFLOW, step_id, |node| node.role_selection =
            Some(crate::task_options::RoleSelection::Manual),)
    );
    assert!(app.composer_workflow_step_is_manual(PROFILE_WORKFLOW, step_id));
}

#[test]
fn workflow_profile_glyphs_are_single_cell_in_every_icon_mode() {
    for (mode, automatic, manual) in [
        (IconMode::Ascii, "P", "R"),
        (IconMode::Unicode, "▦", "↺"),
        (IconMode::Nerd, "\u{f0ce}", "\u{f0e2}"),
    ] {
        assert_eq!(composer_workflow_profile_glyph(false, mode), automatic);
        assert_eq!(composer_workflow_profile_glyph(true, mode), manual);
        assert_eq!(display_width(automatic), 1);
        assert_eq!(display_width(manual), 1);
    }
}

#[test]
fn workflow_profile_glyph_renders_with_three_column_hit_and_opens_dialog() {
    for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
        let (_temp, root) = temp_git_root();
        let mut app = profile_workflow_app(root, mode);
        let automatic = composer_workflow_profile_glyph(false, mode);
        let buffer = render_to_buffer(&mut app, 220, 44);
        for (step_id, title) in [("implement", "IMPLEMENT"), ("review", "REVIEW")] {
            let hit = profile_hit(&app, step_id);
            assert_eq!(hit.action, ComposerWorkflowProfileAction::OpenProfiles);
            assert_eq!(hit.area.width, 3);
            assert_eq!(hit.area.height, 1);
            // Gap cell, glyph cell, right padding cell.
            assert_eq!(buffer[(hit.area.x, hit.area.y)].symbol(), " ");
            assert_eq!(buffer[(hit.area.x + 1, hit.area.y)].symbol(), automatic);
            assert_eq!(buffer[(hit.area.x + 2, hit.area.y)].symbol(), " ");
            // The cell after the hit is the node border, not title text.
            let border = buffer[(hit.area.x + 3, hit.area.y)].symbol();
            assert!(border == "│" || border == "|", "border {border:?}");
            // Title hit stays aligned with the rendered centered title and
            // does not overlap the profile hit.
            let title_hit = app
                .layout
                .composer_workflow_title_hits
                .iter()
                .find(|title_hit| title_hit.step_id == step_id)
                .unwrap_or_else(|| panic!("no title hit for {step_id}"));
            let (title_column, _) =
                text_position_in_row(&buffer, title, hit.area.y).expect("node title in buffer row");
            assert_eq!(title_column, title_hit.area.x);
            assert_eq!(title_hit.area.y, hit.area.y);
            assert!(
                title_hit.area.x + title_hit.area.width <= hit.area.x
                    || hit.area.x + hit.area.width <= title_hit.area.x
            );
        }
        let hit = profile_hit(&app, "implement");
        app.handle_composer_mouse_down(hit.area.x + 1, hit.area.y);
        assert!(matches!(
            app.composer.popover,
            Some(ComposerPopover::WorkflowProfiles { ref step_id, .. }) if step_id == "implement"
        ));
    }
}

#[test]
fn workflow_profile_manual_glyph_restores_automatic_profiles() {
    for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
        let (_temp, root) = temp_git_root();
        let mut app = profile_workflow_app(root, mode);
        set_step_manual(&mut app, "implement");
        let manual_glyph = composer_workflow_profile_glyph(true, mode);
        let buffer = render_to_buffer(&mut app, 220, 44);
        let hit = profile_hit(&app, "implement");
        assert_eq!(hit.action, ComposerWorkflowProfileAction::RestoreProfiles);
        assert_eq!(hit.area.width, 3);
        let cell = &buffer[(hit.area.x + 1, hit.area.y)];
        assert_eq!(cell.symbol(), manual_glyph);
        assert_eq!(cell.fg, app.palette.renamed);
        assert!(
            !cell
                .modifier
                .contains(Modifier::BOLD | Modifier::UNDERLINED)
        );

        app.handle_composer_mouse_down(hit.area.x + 1, hit.area.y);
        assert!(!app.composer_workflow_step_is_manual(PROFILE_WORKFLOW, "implement"));
        assert_eq!(
            app.workflow_node_override(PROFILE_WORKFLOW, "implement")
                .and_then(|node| node.role_selection),
            Some(crate::task_options::RoleSelection::ByDifficulty)
        );
        let buffer = render_to_buffer(&mut app, 220, 44);
        let hit = profile_hit(&app, "implement");
        assert_eq!(hit.action, ComposerWorkflowProfileAction::OpenProfiles);
        assert_eq!(
            buffer[(hit.area.x + 1, hit.area.y)].symbol(),
            composer_workflow_profile_glyph(false, mode)
        );
    }
}

#[test]
fn workflow_profile_icon_focused_styling_keeps_mode_color() {
    for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
        let (_temp, root) = temp_git_root();
        let mut app = profile_workflow_app(root, mode);
        app.focus_pane = FocusPane::Composer;
        app.composer.focus = ComposerFocus::Implement;
        let buffer = render_to_buffer(&mut app, 220, 44);
        let hit = profile_hit(&app, "implement");
        let cell = &buffer[(hit.area.x + 1, hit.area.y)];
        assert_eq!(cell.fg, app.palette.accent);
        assert!(
            cell.modifier
                .contains(Modifier::BOLD | Modifier::UNDERLINED)
        );

        set_step_manual(&mut app, "implement");
        let buffer = render_to_buffer(&mut app, 220, 44);
        let hit = profile_hit(&app, "implement");
        let cell = &buffer[(hit.area.x + 1, hit.area.y)];
        assert_eq!(cell.fg, app.palette.renamed);
        assert!(
            cell.modifier
                .contains(Modifier::BOLD | Modifier::UNDERLINED)
        );
    }
}

#[test]
fn workflow_profiles_dialog_anchors_to_manual_profile_hit_without_title_hit() {
    let (_temp, root) = temp_git_root();
    let mut app = profile_workflow_app(root, IconMode::Unicode);
    set_step_manual(&mut app, "review");
    let _buffer = render_to_buffer(&mut app, 220, 44);
    let hit = profile_hit(&app, "review");
    assert_eq!(hit.action, ComposerWorkflowProfileAction::RestoreProfiles);
    app.layout
        .composer_workflow_title_hits
        .retain(|title_hit| title_hit.step_id != "review");
    let rect = app.composer_workflow_profiles_dialog_rect(
        "review",
        40,
        7,
        40,
        7,
        Rect {
            x: 0,
            y: 0,
            width: 220,
            height: 44,
        },
    );
    assert_eq!(rect.y + rect.height, hit.area.y);
    assert_eq!(rect.height, 7);
}

#[test]
fn workflow_profile_icon_clips_with_horizontal_scroll() {
    for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
        let (_temp, root) = temp_git_root();
        let mut app = profile_workflow_app(root, mode);
        let glyph = composer_workflow_profile_glyph(false, mode);
        let buffer = render_to_buffer(&mut app, 80, 44);
        let hit = profile_hit(&app, "implement");
        let preview = app.layout.composer_workflow_preview_area.expect("preview");
        let content_glyph =
            (hit.area.x + 1 - preview.x) as usize + app.composer.workflow_preview_scroll_x;
        assert_eq!(buffer[(hit.area.x + 1, hit.area.y)].symbol(), glyph);

        // Glyph scrolled off the left edge: only the right padding cell of
        // the three-column hit remains visible.
        app.composer.workflow_preview_scroll_x = content_glyph + 1;
        let buffer = render_to_buffer(&mut app, 80, 44);
        let hit = profile_hit(&app, "implement");
        assert_eq!(hit.area.x, preview.x);
        assert_eq!(hit.area.width, 1);
        assert_ne!(buffer[(hit.area.x, hit.area.y)].symbol(), glyph);

        // Fully off-screen: no hit at all.
        app.composer.workflow_preview_scroll_x = content_glyph + 10;
        let _buffer = render_to_buffer(&mut app, 80, 44);
        assert!(
            !app.layout
                .composer_workflow_profile_hits
                .iter()
                .any(|hit| hit.step_id == "implement")
        );
    }
}

#[test]
fn disabled_review_omits_profile_glyph_and_hit() {
    let (_temp, root) = temp_git_root();
    let mut app = profile_workflow_app(root, IconMode::Unicode);
    app.forgra_config.review.minimum_impact = ReviewMinimum::Disabled;
    app.workflow_target_git_root = None;
    app.workflow_target_settings_cache = None;
    let graph = app.workflow_graph_for_id(PROFILE_WORKFLOW).unwrap();
    let layout = app.composer_workflow_graph_layout_for_preview(PROFILE_WORKFLOW, &graph, 220);
    let implement = layout
        .nodes
        .iter()
        .find(|node| node.step_id == "implement")
        .unwrap();
    assert!(implement.profile_control);
    let review = layout
        .nodes
        .iter()
        .find(|node| node.step_id == "review")
        .unwrap();
    assert!(review.disabled);
    assert!(!review.profile_control);

    let _buffer = render_to_buffer(&mut app, 220, 44);
    assert_eq!(profile_hit(&app, "implement").area.width, 3);
    assert!(
        !app.layout
            .composer_workflow_profile_hits
            .iter()
            .any(|hit| hit.step_id == "review")
    );
}

#[test]
fn disabled_plan_classification_narrows_preview_but_keeps_manual_and_four_tier_dialog() {
    let (_temp, root) = temp_git_root();
    let mut app = profile_workflow_app(root, IconMode::Unicode);
    app.forgra_config.classification.enabled = false;
    app.workflow_target_git_root = None;
    app.workflow_target_settings_cache = None;
    let graph = app.workflow_graph_for_id(PROFILE_WORKFLOW).unwrap();

    let profiles = app.workflow_preview_profiles(PROFILE_WORKFLOW);
    for step_id in ["implement", "review"] {
        let step = graph.step(step_id).unwrap();
        assert_eq!(
            profiles.candidates(step).len(),
            1,
            "{step_id} should preview only the 9–10 fallback"
        );
        assert_eq!(
            profiles.comparison_profiles(step).len(),
            4,
            "{step_id} keeps all four comparison profiles"
        );
    }
    assert!(profiles.classification(PROFILE_WORKFLOW, &graph).is_none());
    drop(profiles);

    let _buffer = render_to_buffer(&mut app, 220, 44);
    let implement = graph.step("implement").unwrap();
    let layout = app.composer_workflow_graph_layout_for_preview(PROFILE_WORKFLOW, &graph, 220);
    let node = layout
        .nodes
        .iter()
        .find(|node| node.step_id == "implement")
        .unwrap();
    assert!(node.profile_control);
    for step_id in ["implement", "review"] {
        let hit = profile_hit(&app, step_id);
        assert_eq!(hit.action, ComposerWorkflowProfileAction::OpenProfiles);
        assert_eq!(hit.area.width, 3);
    }

    // View profiles still shows all four difficulty tiers.
    let hit = profile_hit(&app, "implement");
    app.handle_composer_mouse_down(hit.area.x + 1, hit.area.y);
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowProfiles { .. })
    ));
    let buffer = render_to_buffer(&mut app, 220, 44);
    let text = buffer_to_text(&buffer);
    for range in ["9–10", "7–8", "4–6", "1–3"] {
        assert!(text.contains(range), "missing {range}:\n{text}");
    }
    app.dismiss_composer_workflow_profiles_dialog();

    // Manual override and the profile toggle remain usable.
    set_step_manual(&mut app, "implement");
    let _buffer = render_to_buffer(&mut app, 220, 44);
    let hit = profile_hit(&app, "implement");
    assert_eq!(hit.action, ComposerWorkflowProfileAction::RestoreProfiles);
    app.handle_composer_mouse_down(hit.area.x + 1, hit.area.y);
    assert!(!app.composer_workflow_step_is_manual(PROFILE_WORKFLOW, "implement"));
    let profiles = app.workflow_preview_profiles(PROFILE_WORKFLOW);
    assert_eq!(profiles.candidates(implement).len(), 1);
}

#[test]
fn workflow_header_omits_profile_controls_and_ellipsizes_when_narrow() {
    let (_temp, root) = temp_git_root();
    let mut app = profile_workflow_app(root, IconMode::Unicode);
    let automatic_header = composer_header_line_text(&mut app, 220, 44);
    assert!(automatic_header.contains("Workflow: plan_implement_review"));
    set_step_manual(&mut app, "implement");
    let manual_header = composer_header_line_text(&mut app, 220, 44);
    assert_eq!(automatic_header, manual_header);
    for header in [&automatic_header, &manual_header] {
        assert!(!header.contains("[4 profiles]"), "{header}");
        assert!(!header.contains("Manual"), "{header}");
        assert!(!header.contains("[Use profiles]"), "{header}");
    }

    let narrow_header = composer_header_line_text(&mut app, 36, 44);
    assert!(narrow_header.contains('…'), "{narrow_header}");
    assert!(narrow_header.contains("Workflow:"), "{narrow_header}");
    let header_y = app.layout.composer.expect("composer layout").y;
    assert!(
        app.layout
            .composer_control_hits
            .iter()
            .any(|hit| hit.control == ComposerChip::Target && hit.y == header_y)
    );
}

#[test]
fn labeling_preview_and_limit_relevance_track_enabled_setting_and_configured_labels() {
    let (_temp, root) = temp_git_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "label_claude": {"harness": "claude", "model": "claude-haiku-4-5"}
            },
            "roles": {
                "labeling": "label_claude"
            }
        }"#,
    );
    let mut app = profile_workflow_app(root.clone(), IconMode::Unicode);
    let graph = app.workflow_graph_for_id(PROFILE_WORKFLOW).unwrap();

    // Enabled with default labels: Labeling profile is active and Claude is relevant.
    assert!(
        app.workflow_preview_profiles(PROFILE_WORKFLOW)
            .labeling(PROFILE_WORKFLOW, &graph)
            .is_some_and(|profile| profile.harness == HarnessKind::Claude)
    );
    app.sync_limit_relevance();
    assert!(app.limit_relevance.provider_relevant(HarnessKind::Claude));

    // Explicit empty configured labels omit Labeling from preview and footer relevance.
    app.label_definitions.clear();
    assert!(
        app.workflow_preview_profiles(PROFILE_WORKFLOW)
            .labeling(PROFILE_WORKFLOW, &graph)
            .is_none()
    );
    app.sync_limit_relevance();
    assert!(!app.limit_relevance.provider_relevant(HarnessKind::Claude));

    // Restore labels, then disable labeling.enabled: Labeling is omitted again.
    app.label_definitions = crate::tui::config::default_label_definitions();
    app.forgra_config.labeling.enabled = false;
    assert!(
        app.workflow_preview_profiles(PROFILE_WORKFLOW)
            .labeling(PROFILE_WORKFLOW, &graph)
            .is_none()
    );
    app.sync_limit_relevance();
    assert!(!app.limit_relevance.provider_relevant(HarnessKind::Claude));
}
