use ratatui::backend::TestBackend;

use super::*;
use crate::prompt_catalog::{PROMPT_OVERRIDES_VERSION, PromptOverride, PromptOverridesFile};
use crate::test_support::temp_git_repo;

fn render_settings_for_test(
    app: &mut TuiApp,
    width: u16,
    height: u16,
    pane_id: u64,
    tab_id: u64,
) -> String {
    app.layout = UiLayout::default();
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            let area = frame.area();
            app.render_settings(frame, area, pane_id, tab_id, true);
            if app.settings.page == SettingsPage::Prompts
                && app.settings.prompts.confirmation.is_some()
            {
                app.render_prompt_confirmation_modal(frame, area);
            }
        })
        .unwrap();
    buffer_to_text(terminal.backend().buffer())
}

fn render_prompt_settings_text(
    app: &mut TuiApp,
    width: u16,
    height: u16,
    pane_id: u64,
    tab_id: u64,
) -> String {
    app.layout = UiLayout::default();
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            let area = frame.area();
            app.render_prompt_settings(frame, area, pane_id, tab_id, true);
            if app.settings.prompts.confirmation.is_some() {
                app.render_prompt_confirmation_modal(frame, area);
            }
        })
        .unwrap();
    buffer_to_text(terminal.backend().buffer())
}

fn buffer_to_text(buffer: &ratatui::buffer::Buffer) -> String {
    let mut text = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            text.push_str(buffer[(x, y)].symbol());
        }
        text.push('\n');
    }
    text
}

fn presentation_entry(
    id: &str,
    title: &str,
    category: &str,
) -> (PromptFamilyRowId, PromptFamilyEntry) {
    (
        PromptFamilyRowId::Family(id.to_owned()),
        PromptFamilyEntry {
            definition: Some(PromptFamilyDefinition {
                id: id.to_owned(),
                title: title.to_owned(),
                description: format!("Description for {title}."),
                category: category.to_owned(),
                member_ids: vec![id.to_owned()],
                risk_level: PromptRiskLevel::Low,
                call_sites: vec![title.to_owned()],
                default_template: String::new(),
                default_hash: String::new(),
                supported_variables: Vec::new(),
                recommended_variables: Vec::new(),
                required_structural_variables: Vec::new(),
                configured: false,
            }),
            members: Vec::new(),
            effective_template: String::new(),
            status: PromptEntryStatus::Default,
            mixed: false,
            warning: None,
        },
    )
}

fn orphan_presentation_entry(id: &str) -> (PromptFamilyRowId, PromptFamilyEntry) {
    (
        PromptFamilyRowId::Orphan(id.to_owned()),
        PromptFamilyEntry {
            definition: None,
            members: Vec::new(),
            effective_template: "orphaned template".to_owned(),
            status: PromptEntryStatus::Orphaned,
            mixed: false,
            warning: None,
        },
    )
}

fn prompt_hit(app: &TuiApp, kind: PromptHitKind) -> PromptHit {
    app.layout
        .prompt_hits
        .iter()
        .find(|hit| hit.kind == kind)
        .copied()
        .unwrap_or_else(|| panic!("missing prompt hit {kind:?}"))
}

fn select_family(app: &mut TuiApp, id: &str) {
    app.load_selected_prompt_item(Some(PromptListItem::Entry(PromptFamilyRowId::Family(
        id.to_owned(),
    ))))
    .unwrap();
}

#[test]
fn prompt_presentation_orders_canonical_unknown_and_orphaned_groups() {
    let collapsed = BTreeSet::new();
    let presentation = catalog_list::PromptPresentation::build(
        vec![
            orphan_presentation_entry("retired.prompt"),
            presentation_entry("custom.zeta", "Zeta", "Zeta custom"),
            presentation_entry("transport.skill", "Skill", "System & Transport"),
            presentation_entry("custom.alpha", "Alpha", "alpha custom"),
            presentation_entry("workflow.ask.ask", "Ask", "Ask & Interactive"),
            presentation_entry("shared.plan", "Plan", "Plan & Build"),
            presentation_entry(
                "callsite.task.tests_rework",
                "Tests Rework",
                "Rework & Recovery",
            ),
            presentation_entry(
                "workflow.__suggest_features.suggest_features",
                "Suggest Features",
                "Codebase & Batch",
            ),
        ],
        "",
        PromptFilterMode::All,
        &collapsed,
        None,
    );

    assert_eq!(
        presentation
            .groups
            .iter()
            .map(|group| group.category.as_str())
            .collect::<Vec<_>>(),
        [
            "Plan & Build",
            "Ask & Interactive",
            "Codebase & Batch",
            "Rework & Recovery",
            "System & Transport",
            "alpha custom",
            "Zeta custom",
            "Orphaned",
        ]
    );
}

#[test]
fn built_in_catalog_has_exact_runtime_ranks_with_zero_unranked_entries() {
    let (_temp, root) = temp_git_repo();
    let mut app = TuiApp::new(root).unwrap();
    app.open_prompt_settings();

    // Opening Settings -> Prompts starts with Plan (shared.plan), not a group header.
    assert_eq!(
        app.settings.prompts.selected_item,
        Some(PromptListItem::Entry(PromptFamilyRowId::Family(
            "shared.plan".to_owned()
        )))
    );

    // Default collapsed groups are Rework & Recovery and System & Transport.
    assert!(
        app.settings
            .prompts
            .collapsed_groups
            .contains("Rework & Recovery")
    );
    assert!(
        app.settings
            .prompts
            .collapsed_groups
            .contains("System & Transport")
    );
    assert!(
        !app.settings
            .prompts
            .collapsed_groups
            .contains("Plan & Build")
    );

    let presentation = app.prompt_presentation();
    assert_eq!(
        presentation
            .groups
            .iter()
            .map(|g| g.category.as_str())
            .collect::<Vec<_>>(),
        [
            "Plan & Build",
            "Ask & Interactive",
            "Codebase & Batch",
            "Rework & Recovery",
            "System & Transport",
        ]
    );

    for (category, expected) in [
        ("Plan & Build", catalog_list::PLAN_AND_BUILD_ORDER),
        ("Ask & Interactive", catalog_list::ASK_AND_INTERACTIVE_ORDER),
        ("Codebase & Batch", catalog_list::CODEBASE_AND_BATCH_ORDER),
        ("Rework & Recovery", catalog_list::REWORK_AND_RECOVERY_ORDER),
        (
            "System & Transport",
            catalog_list::SYSTEM_AND_TRANSPORT_ORDER,
        ),
    ] {
        let group = presentation
            .group(category)
            .unwrap_or_else(|| panic!("missing group {category}"));
        let actual: Vec<&str> = group
            .entries
            .iter()
            .map(|(id, _)| id.persisted_id())
            .collect();
        assert_eq!(actual, expected, "group {category} ordering mismatch");
    }
}

#[test]
fn group_folding_keyboard_mouse_group_overview_and_search_auto_expand() {
    let (_temp, root) = temp_git_repo();
    let mut app = TuiApp::new(root).unwrap();
    app.open_prompt_settings();

    // Left from Plan jumps to Plan & Build group header.
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
    assert_eq!(
        app.settings.prompts.selected_item,
        Some(PromptListItem::Group("Plan & Build".to_owned()))
    );

    // Group Overview renders on the right pane when a group header is selected.
    let overview = render_prompt_settings_text(&mut app, 120, 28, 1, 1);
    assert!(overview.contains("Group Overview"), "{overview}");
    assert!(overview.contains("Plan & Build"), "{overview}");
    assert!(overview.contains("9 prompts"), "{overview}");
    assert!(overview.contains("[Collapse]"), "{overview}");

    // Enter folds Plan & Build; Enter again unfolds it.
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(
        app.settings
            .prompts
            .collapsed_groups
            .contains("Plan & Build")
    );
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
    assert!(
        !app.settings
            .prompts
            .collapsed_groups
            .contains("Plan & Build")
    );

    // Click Rework & Recovery header to expand and select it.
    let _ = render_prompt_settings_text(&mut app, 120, 32, 1, 1);
    let pres = app.prompt_presentation();
    let rework_row = pres
        .visible_rows
        .iter()
        .position(|r| matches!(r, catalog_list::PromptVisibleRow::Group { category, .. } if category == "Rework & Recovery"))
        .unwrap();
    assert!(
        app.settings
            .prompts
            .collapsed_groups
            .contains("Rework & Recovery")
    );
    let hit = prompt_hit(&app, PromptHitKind::GroupHeader(rework_row));
    app.handle_prompt_mouse_down(hit, hit.area.x, hit.area.y);
    assert!(
        !app.settings
            .prompts
            .collapsed_groups
            .contains("Rework & Recovery")
    );
    assert_eq!(
        app.settings.prompts.selected_item,
        Some(PromptListItem::Group("Rework & Recovery".to_owned()))
    );

    // Fold Rework & Recovery back via the Group Overview [Collapse] action button.
    let _ = render_prompt_settings_text(&mut app, 120, 32, 1, 1);
    let toggle = prompt_hit(
        &app,
        PromptHitKind::HeaderAction(PromptHeaderAction::ToggleSelectedGroup),
    );
    app.handle_prompt_mouse_down(toggle, toggle.area.x, toggle.area.y);
    assert!(
        app.settings
            .prompts
            .collapsed_groups
            .contains("Rework & Recovery")
    );

    // Search temporarily auto-expands collapsed groups and restores manual fold state when cleared.
    app.settings.prompts.filter = "transport.skill".to_owned();
    app.sync_selection_after_filter_change();
    let searched = app.prompt_presentation();
    assert_eq!(searched.groups.len(), 1);
    assert_eq!(searched.groups[0].category, "System & Transport");
    assert!(searched.visible_rows.iter().any(|r| matches!(
        r,
        catalog_list::PromptVisibleRow::Entry { row_id, .. } if row_id.persisted_id() == "transport.skill"
    )));
    // Clearing search via [×] restores System & Transport back to collapsed.
    let _ = render_prompt_settings_text(&mut app, 120, 28, 1, 1);
    let clear_hit = prompt_hit(&app, PromptHitKind::SearchClear);
    app.handle_prompt_mouse_down(clear_hit, clear_hit.area.x, clear_hit.area.y);
    assert!(app.settings.prompts.filter.is_empty());
    assert!(
        app.settings
            .prompts
            .collapsed_groups
            .contains("System & Transport")
    );
    let restored = app.prompt_presentation();
    assert!(restored.visible_rows.iter().all(|r| !matches!(
        r,
        catalog_list::PromptVisibleRow::Entry { row_id, .. } if row_id.persisted_id() == "transport.skill"
    )));
}

#[test]
fn grouped_search_uses_member_metadata_and_omits_empty_groups() {
    let (_temp, root) = temp_git_repo();
    let mut app = TuiApp::new(root).unwrap();
    app.open_prompt_settings();
    app.settings.prompts.filter = "workflow.plan_implement_review.plan".to_owned();
    app.sync_selection_after_filter_change();

    let presentation = app.prompt_presentation();
    assert_eq!(presentation.groups.len(), 1);
    assert_eq!(presentation.groups[0].category, "Plan & Build");
    assert_eq!(presentation.groups[0].entries.len(), 1);
    assert_eq!(
        presentation.groups[0].entries[0].0.persisted_id(),
        "shared.plan"
    );
    let text = render_prompt_settings_text(&mut app, 72, 18, 1, 1);
    assert!(text.contains("Plan & Build (1)"), "{text}");
    assert!(!text.contains("Ask & Interactive ("), "{text}");
}

#[test]
fn adaptive_breakpoints_render_1_2_and_3_pane_layouts_cleanly() {
    let (_temp, root) = temp_git_repo();
    let mut app = TuiApp::new(root).unwrap();
    app.open_prompt_settings();

    // <84 cols: single-pane + separated Catalog/Prompt region switcher in top nav.
    let narrow = render_settings_for_test(&mut app, 72, 22, 1, 1);
    assert_eq!(app.settings.prompts.layout_mode, PromptLayoutMode::Narrow);
    assert!(
        app.layout
            .prompt_hits
            .iter()
            .any(|h| h.kind == PromptHitKind::NarrowRegion(false))
    );
    assert!(
        app.layout
            .prompt_hits
            .iter()
            .any(|h| h.kind == PromptHitKind::NarrowRegion(true))
    );
    assert!(narrow.contains("Catalog"), "{narrow}");
    assert!(narrow.contains("Prompt"), "{narrow}");

    // 84..147 cols: 2-pane Master-Detail + inline Editor Variables quick-bar + clean top nav.
    let medium = render_settings_for_test(&mut app, 110, 26, 1, 1);
    assert_eq!(app.settings.prompts.layout_mode, PromptLayoutMode::Medium);
    assert!(
        app.layout
            .prompt_hits
            .iter()
            .all(|h| !matches!(h.kind, PromptHitKind::NarrowRegion(_)))
    );
    assert!(
        app.layout
            .prompt_hits
            .iter()
            .any(|h| matches!(h.kind, PromptHitKind::VariableChip(_)))
    );
    assert!(
        app.layout
            .prompt_hits
            .iter()
            .any(|h| matches!(h.kind, PromptHitKind::WorkspaceTab(_)))
    );
    assert!(medium.contains("35 prompts"), "{medium}");

    // >=148 cols: 3-pane live authoring + live Reference pane + NO redundant VariableChip bar.
    let wide = render_settings_for_test(&mut app, 160, 30, 1, 1);
    assert_eq!(app.settings.prompts.layout_mode, PromptLayoutMode::Wide);
    assert!(
        app.layout
            .prompt_hits
            .iter()
            .all(|h| !matches!(h.kind, PromptHitKind::VariableChip(_)))
    );
    assert!(
        app.layout
            .prompt_hits
            .iter()
            .any(|h| matches!(h.kind, PromptHitKind::ReferenceTab(_)))
    );
    assert!(wide.contains("Template Editor"), "{wide}");
    assert!(wide.contains("Reference"), "{wide}");
}

#[test]
fn uses_tab_hidden_for_single_member_and_shown_for_shared_families_and_preview_switches() {
    let (_temp, root) = temp_git_repo();
    let mut app = TuiApp::new(root).unwrap();
    app.open_prompt_settings();

    // Shared family: shared.commit_message has 3 members -> Uses (3) visible.
    select_family(&mut app, "shared.commit_message");
    let text = render_settings_for_test(&mut app, 120, 28, 1, 1);
    assert!(text.contains("Uses (3)"), "{text}");
    assert!(
        app.layout
            .prompt_hits
            .iter()
            .any(|h| h.kind == PromptHitKind::WorkspaceTab(PromptWorkspaceTab::Uses))
    );

    // Switch to Preview tab and cycle call-site context via click and arrow keys.
    app.settings.prompts.workspace_tab = PromptWorkspaceTab::Preview;
    app.settings.prompts.reference_tab = PromptReferenceTab::Preview;
    app.settings.prompts.region = PromptSettingsRegion::Reference;
    let first_preview = render_prompt_settings_text(&mut app, 120, 28, 1, 1);
    assert!(first_preview.contains("Workflow Git"), "{first_preview}");
    let cycle_hit = prompt_hit(&app, PromptHitKind::PreviewMemberCycle);
    app.handle_prompt_mouse_down(cycle_hit, cycle_hit.area.x, cycle_hit.area.y);
    assert_eq!(app.settings.prompts.member_selected, 1);
    let second_preview = render_prompt_settings_text(&mut app, 120, 28, 1, 1);
    assert!(
        second_preview.contains("Queue Delivery"),
        "{second_preview}"
    );
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
    assert_eq!(app.settings.prompts.member_selected, 2);

    // Switch to single-member prompt while on Uses -> Uses tab hidden and fallback applied.
    app.settings.prompts.workspace_tab = PromptWorkspaceTab::Uses;
    app.settings.prompts.reference_tab = PromptReferenceTab::Uses;
    select_family(&mut app, "workflow.ask.ask");
    assert_ne!(app.settings.prompts.workspace_tab, PromptWorkspaceTab::Uses);
    assert_ne!(app.settings.prompts.reference_tab, PromptReferenceTab::Uses);
    let single = render_settings_for_test(&mut app, 120, 28, 1, 1);
    assert!(!single.contains("Uses ("), "{single}");
    assert!(
        app.layout
            .prompt_hits
            .iter()
            .all(|h| h.kind != PromptHitKind::WorkspaceTab(PromptWorkspaceTab::Uses))
    );
}

#[test]
fn variables_and_diff_tabs_render_badges_descriptions_empty_state_and_themed_diff() {
    let (_temp, root) = temp_git_repo();
    let mut app = TuiApp::new(root).unwrap();
    app.open_prompt_settings();
    select_family(&mut app, "tui.question.explain");

    // Variables tab shows Required · Present, description, formatted limit, and sample.
    app.settings.prompts.workspace_tab = PromptWorkspaceTab::Variables;
    app.settings.prompts.reference_tab = PromptReferenceTab::Variables;
    app.settings.prompts.region = PromptSettingsRegion::Reference;
    let vars_text = render_prompt_settings_text(&mut app, 120, 28, 1, 1);
    assert!(vars_text.contains("{{question_context}}"), "{vars_text}");
    assert!(vars_text.contains("Required · Present"), "{vars_text}");
    assert!(vars_text.contains("≤64k"), "{vars_text}");
    assert!(vars_text.contains("Sanitized question"), "{vars_text}");
    assert!(vars_text.contains("Sample:"), "{vars_text}");

    // Diff tab shows clean empty state when template matches default.
    app.settings.prompts.workspace_tab = PromptWorkspaceTab::Diff;
    app.settings.prompts.reference_tab = PromptReferenceTab::Diff;
    let empty_diff = render_prompt_settings_text(&mut app, 120, 28, 1, 1);
    assert!(
        empty_diff.contains("No differences — template matches the built-in default."),
        "{empty_diff}"
    );

    // Modifying draft shows diff summary and +/- lines.
    app.insert_prompt_text("\nExtra guidance line.");
    let active_diff = render_prompt_settings_text(&mut app, 120, 28, 1, 1);
    assert!(
        active_diff.contains("lines vs built-in default"),
        "{active_diff}"
    );
    assert!(
        active_diff.contains("+ Extra guidance line."),
        "{active_diff}"
    );
}

#[test]
fn editor_gutter_mouse_mapping_syntax_undo_redo_and_navigation() {
    // Gutter hidden below 36 cols, shown at >= 36 cols.
    assert_eq!(editor::prompt_editor_gutter_width(35, 10), 0);
    assert_eq!(editor::prompt_editor_gutter_width(36, 10), 5);
    assert_eq!(editor::prompt_editor_gutter_width(60, 100), 6);

    // Soft-wrapped rows mark line_number = Some(n) on first row, None on continuation.
    let wrapped = editor::prompt_visual_layout("abcdef\ngh", 4);
    assert_eq!(wrapped.rows.len(), 3);
    assert_eq!(wrapped.rows[0].line_number, Some(1));
    assert_eq!(wrapped.rows[1].line_number, None);
    assert_eq!(wrapped.rows[2].line_number, Some(2));
    assert_eq!(wrapped.caret_position("abcdef\ngh", 4), (1, 0));

    // Wide Unicode & emoji grapheme mapping.
    for grapheme in ["👩‍💻", "👍🏽"] {
        let text = format!("{grapheme}x");
        let grapheme_end = grapheme.chars().count();
        let layout = editor::prompt_visual_layout(&text, 2);
        assert_eq!(layout.rows.len(), 2);
        assert_eq!(layout.caret_position(&text, grapheme_end), (1, 0));
        assert_eq!(layout.cursor_for_display_column(&text, 0, 1), grapheme_end);
    }

    // Mouse click respects gutter offset when width >= 36.
    let (_temp, root) = temp_git_repo();
    let mut app = TuiApp::new(root).unwrap();
    app.open_prompt_settings();
    app.settings.prompts.draft = "hello world".to_owned();
    app.settings.prompts.cursor = 0;
    app.settings.prompts.editor_scroll = 0;
    let body = PromptHit {
        pane_id: 1,
        tab_id: 1,
        area: Rect::new(10, 5, 40, 6), // width 40 >= 36 -> gutter_width = 5
        kind: PromptHitKind::EditorBody,
    };
    // Click at x = 10 + 5 (gutter) + 6 ("hello ") -> cursor 6.
    app.handle_prompt_mouse_down(body, 21, 5);
    assert_eq!(app.settings.prompts.cursor, 6);
    // Click inside gutter snaps to column 0.
    app.handle_prompt_mouse_down(body, 11, 5);
    assert_eq!(app.settings.prompts.cursor, 0);

    // Syntax highlighting covers Markdown heading, valid var, conditional, escaped, and invalid.
    let allowed: BTreeSet<String> = ["user_prompt", "plan"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    let palette = ThemePalette::dark();
    let sample = "# Heading\n{{user_prompt}} {{#if plan}}ok{{/if}} \\{{lit}} {{bad}}";
    let styles = editor::prompt_syntax_styles(sample, &allowed, palette);
    assert!(styles[0].add_modifier.contains(Modifier::BOLD));
    let var_pos = sample.find("{{user_prompt}}").unwrap();
    assert_eq!(styles[var_pos].fg, Some(palette.accent));
    let cond_pos = sample.find("{{#if plan}}").unwrap();
    assert_eq!(styles[cond_pos].fg, Some(palette.markdown_accent));
    let esc_pos = sample.find(r"\{{lit").unwrap();
    assert_eq!(styles[esc_pos].fg, Some(palette.muted));
    let bad_pos = sample.find("{{bad}}").unwrap();
    assert_eq!(styles[bad_pos].fg, Some(palette.error));
    assert!(styles[bad_pos].add_modifier.contains(Modifier::UNDERLINED));

    // Undo / Redo + Ctrl+Left/Right + Ctrl+Home/End + PageUp/PageDown.
    app.settings.prompts.region = PromptSettingsRegion::Editor;
    app.settings.prompts.draft = "alpha beta gamma".to_owned();
    app.settings.prompts.cursor = 0;
    app.settings.prompts.undo.clear();
    app.settings.prompts.redo.clear();
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Right, KeyModifiers::CONTROL));
    assert_eq!(app.settings.prompts.cursor, 6);
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::End, KeyModifiers::CONTROL));
    assert_eq!(app.settings.prompts.cursor, 16);
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL));
    assert_eq!(app.settings.prompts.cursor, 11);
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Home, KeyModifiers::CONTROL));
    assert_eq!(app.settings.prompts.cursor, 0);

    app.insert_prompt_text("prefix ");
    assert_eq!(app.settings.prompts.draft, "prefix alpha beta gamma");
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
    assert_eq!(app.settings.prompts.draft, "alpha beta gamma");
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL));
    assert_eq!(app.settings.prompts.draft, "prefix alpha beta gamma");
}

#[test]
fn explicit_save_discard_modals_and_drift_acknowledgement() {
    let (_temp, root) = temp_git_repo();
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.open_prompt_settings();
    let original = app.settings.prompts.draft.clone();

    // Edits do NOT autosave after debounce or servicing.
    app.insert_prompt_text("\nCustom note.");
    assert!(app.settings.prompts.dirty());
    app.service_prompt_settings(Instant::now() + Duration::from_secs(5), None);
    assert!(app.settings.prompts.dirty());
    assert!(!crate::prompt_catalog::prompts_path(&root).exists());

    // [Discard] reverts unsaved edits cleanly.
    let _ = render_prompt_settings_text(&mut app, 120, 28, 1, 1);
    let discard_hit = prompt_hit(
        &app,
        PromptHitKind::HeaderAction(PromptHeaderAction::Discard),
    );
    app.handle_prompt_mouse_down(discard_hit, discard_hit.area.x, discard_hit.area.y);
    assert!(!app.settings.prompts.dirty());
    assert_eq!(app.settings.prompts.draft, original);

    // Clean low-risk edit saves immediately on Ctrl+S without modal.
    app.insert_prompt_text("\nSaved note.");
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
    assert!(app.settings.prompts.confirmation.is_none());
    assert!(!app.settings.prompts.dirty());
    assert!(crate::prompt_catalog::prompts_path(&root).exists());

    // Elevated prompt edit opens centered ApplyWarnings modal on Ctrl+S.
    select_family(&mut app, "workflow.plan_implement_review.implement");
    app.insert_prompt_text("\nExtra check.");
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
    assert!(matches!(
        app.settings.prompts.confirmation.as_ref().map(|m| &m.kind),
        Some(PromptConfirmationKind::ApplyWarnings { warnings, .. }) if !warnings.is_empty()
    ));
    let modal_text = render_prompt_settings_text(&mut app, 120, 28, 1, 1);
    assert!(modal_text.contains("[ Save anyway ]"), "{modal_text}");
    assert!(modal_text.contains("[ Cancel ]"), "{modal_text}");

    // Clicking outside (backdrop) is consumed and keeps modal open.
    let backdrop = prompt_hit(&app, PromptHitKind::ConfirmBackdrop);
    app.handle_prompt_mouse_down(backdrop, 0, 0);
    assert!(app.settings.prompts.confirmation.is_some());

    // Clicking [Save anyway] persists the override.
    let save_btn = prompt_hit(&app, PromptHitKind::ConfirmButton(0));
    app.handle_prompt_mouse_down(save_btn, save_btn.area.x, save_btn.area.y);
    assert!(app.settings.prompts.confirmation.is_none());
    assert!(!app.settings.prompts.dirty());

    // Unsaved changes navigation modal: test Cancel, Save & continue, and Discard.
    select_family(&mut app, "shared.plan");
    let before_edit = app.settings.prompts.draft.clone();
    app.insert_prompt_text("\nUnsaved edit.");
    app.request_leave_prompt_settings(SettingsPage::GitHub);
    assert!(matches!(
        app.settings.prompts.confirmation.as_ref().map(|m| &m.kind),
        Some(PromptConfirmationKind::UnsavedChanges {
            save_state: PromptUnsavedSaveState::Clean,
            ..
        })
    ));
    let unsaved_text = render_prompt_settings_text(&mut app, 120, 28, 1, 1);
    assert!(
        unsaved_text.contains("[ Save & continue ]"),
        "{unsaved_text}"
    );
    assert!(unsaved_text.contains("[ Discard ]"), "{unsaved_text}");
    assert!(unsaved_text.contains("[ Cancel ]"), "{unsaved_text}");

    // Cancel keeps us on Prompts with draft intact.
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert_eq!(app.settings.page, SettingsPage::Prompts);
    assert!(app.settings.prompts.dirty());

    // Discard leaves to GitHub without saving.
    app.request_leave_prompt_settings(SettingsPage::GitHub);
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
    assert_eq!(app.settings.page, SettingsPage::GitHub);
    app.open_prompt_settings();
    assert_eq!(app.settings.prompts.draft, before_edit);

    // Save & continue persists AND navigates to GitHub.
    app.insert_prompt_text("\nSaved on leave.");
    let expected_saved = app.settings.prompts.draft.clone();
    app.request_leave_prompt_settings(SettingsPage::GitHub);
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
    assert_eq!(app.settings.page, SettingsPage::GitHub);
    let reloaded = PromptCatalog::load_from_owner(&root).unwrap();
    assert_eq!(
        reloaded
            .effective_template("workflow.plan_implement_review.plan", None)
            .as_deref(),
        Some(expected_saved.as_str())
    );

    // Keep & clear drift clears Drifted -> Modified while preserving custom template.
    let path = crate::prompt_catalog::prompts_path(&root);
    let mut raw: serde_json::Value = crate::artifacts::read_json(&path).unwrap();
    raw["overrides"]["workflow.plan_implement_review.plan"]["base_hash"] =
        serde_json::json!("older-default");
    raw["overrides"]["tui.interactive.plan"]["base_hash"] = serde_json::json!("older-default");
    crate::artifacts::write_json(&path, &raw).unwrap();
    app.open_prompt_settings();
    app.reload_prompt_catalog(Some("shared.plan")).unwrap();
    assert_eq!(
        app.selected_prompt_family_entry().unwrap().status,
        PromptEntryStatus::Drifted
    );
    let drifted_text = render_prompt_settings_text(&mut app, 130, 28, 1, 1);
    assert!(
        drifted_text.contains("[Keep & clear drift]"),
        "{drifted_text}"
    );
    let keep_hit = prompt_hit(
        &app,
        PromptHitKind::HeaderAction(PromptHeaderAction::KeepDrift),
    );
    app.handle_prompt_mouse_down(keep_hit, keep_hit.area.x, keep_hit.area.y);
    assert_eq!(
        app.selected_prompt_family_entry().unwrap().status,
        PromptEntryStatus::Modified
    );
    assert_eq!(app.settings.prompts.draft, expected_saved);
}

#[test]
fn tab_close_and_mouse_tab_switch_guard_pending_family_draft() {
    let (_temp, root) = temp_git_repo();
    let mut app = TuiApp::new(root).unwrap();
    app.onboarding = None;
    app.open_core_tab(MainView::Settings);
    let settings_id = app.active_tab_id().unwrap();
    let dashboard_id = app.push_tab(MainTabKind::Core(MainView::Dashboard));
    app.activate_tab_by_id(settings_id);
    app.open_prompt_settings();
    app.settings.prompts.source_mixed = true;

    app.close_active_tab();
    assert!(app.tabs.iter().any(|tab| tab.id == settings_id));
    assert!(matches!(
        app.settings.prompts.confirmation.as_ref().map(|m| &m.kind),
        Some(PromptConfirmationKind::UnsavedChanges {
            save_state: PromptUnsavedSaveState::BlockedMixed,
            action: PromptUnsavedAction::Continue(PromptSettingsContinuation::CloseTab(id)),
            ..
        }) if *id == settings_id
    ));
    app.handle_prompt_confirmation_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(!app.tabs.iter().any(|tab| tab.id == settings_id));

    // Reopen Settings and test mouse tab switch guard.
    app.open_core_tab(MainView::Settings);
    let settings_id = app.active_tab_id().unwrap();
    app.open_prompt_settings();
    app.settings.prompts.source_mixed = true;

    let backend = TestBackend::new(120, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| app.render_shell(frame, frame.area()))
        .unwrap();
    let dashboard_hit = app
        .layout
        .tab_hits
        .iter()
        .find(|hit| hit.id == dashboard_id)
        .cloned()
        .unwrap();
    let tab_strip_y = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id == dashboard_hit.pane_id)
        .unwrap()
        .tab_strip
        .y;
    assert!(app.handle_tab_strip_mouse_down(
        dashboard_hit.x_start + (dashboard_hit.x_end - dashboard_hit.x_start) / 2,
        tab_strip_y,
    ));
    assert_eq!(app.active_tab_id(), Some(settings_id));
    assert!(app.settings.prompts.confirmation.is_some());
    app.handle_prompt_confirmation_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.active_tab_id(), Some(dashboard_id));
}

#[test]
fn prompt_settings_omit_retired_prompts_and_surface_their_overrides_as_read_only_orphans() {
    let (_temp, root) = temp_git_repo();
    let retired = [
        "context.required_artifacts",
        "callsite.task.mutating_no_diff_retry",
        "tui.task.repair",
    ];
    let path = PromptCatalog::load_for_target(&root).unwrap().path();
    let overrides = retired
        .iter()
        .map(|id| {
            (
                (*id).to_owned(),
                PromptOverride {
                    template: format!("retired override for {id}"),
                    base_hash: "retired-default".to_owned(),
                    acknowledged_warnings: Vec::new(),
                },
            )
        })
        .collect::<BTreeMap<_, _>>();
    crate::artifacts::write_json(
        &path,
        &PromptOverridesFile {
            version: PROMPT_OVERRIDES_VERSION,
            overrides,
        },
    )
    .unwrap();
    let raw_before: serde_json::Value = crate::artifacts::read_json(&path).unwrap();

    let mut app = TuiApp::new(root).unwrap();
    app.open_prompt_settings();
    let presentation = app.prompt_presentation();
    let orphaned = presentation
        .group("Orphaned")
        .expect("Orphaned group present");
    assert_eq!(orphaned.entries.len(), retired.len());

    // Select an orphan and confirm it is strictly read-only (no Save/Discard/Reset buttons).
    app.load_selected_prompt_item(Some(PromptListItem::Entry(PromptFamilyRowId::Orphan(
        retired[0].to_owned(),
    ))))
    .unwrap();
    let original = app.settings.prompts.draft.clone();
    let text = render_prompt_settings_text(&mut app, 120, 28, 1, 1);
    assert!(text.contains("Read-only orphaned override"), "{text}");
    assert!(app.layout.prompt_hits.iter().all(|h| !matches!(
        h.kind,
        PromptHitKind::HeaderAction(PromptHeaderAction::Save | PromptHeaderAction::Reset)
    )));
    app.settings.prompts.region = PromptSettingsRegion::Editor;
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
    app.handle_prompt_settings_paste("pasted");
    assert_eq!(app.settings.prompts.draft, original);

    let raw_after: serde_json::Value = crate::artifacts::read_json(&path).unwrap();
    assert_eq!(raw_after, raw_before);
}

#[test]
fn prompt_navigation_labels_adapt_without_clipping_and_general_nav_reserves_row() {
    let (_temp, root) = temp_git_repo();
    let mut app = TuiApp::new(root).unwrap();
    let _ = render_settings_for_test(&mut app, 100, 24, 17, 23);
    assert_eq!(
        prompt_hit(&app, PromptHitKind::Page(SettingsPage::General))
            .area
            .y,
        0
    );
    let first_settings_row = app
        .layout
        .main_content_hits
        .iter()
        .filter(|hit| matches!(hit.kind, MainContentHitKind::SettingsCell { .. }))
        .map(|hit| hit.area.y)
        .min();
    assert_eq!(first_settings_row, Some(3));

    // Ultra-narrow Prompts nav (9 cols) adapts all 5 tabs without clipping.
    app.settings.page = SettingsPage::Prompts;
    app.settings.prompts.catalog = None;
    let _ = render_settings_for_test(&mut app, 9, 12, 17, 23);
    let hits = &app.layout.prompt_hits;
    assert_eq!(hits.len(), 5);
    assert!(hits.iter().all(|hit| hit.pane_id == 17 && hit.tab_id == 23));
    assert!(
        hits.iter()
            .all(|hit| hit.area.x.saturating_add(hit.area.width) <= 9)
    );
}

#[test]
fn all_four_themes_render_prompts_and_modals_without_panicking() {
    let (_temp, root) = temp_git_repo();
    for theme in ThemeId::ALL {
        let mut app = TuiApp::new(root.clone()).unwrap();
        let palette = ThemePalette::from_theme_id(theme);
        app.palette = palette;
        app.open_prompt_settings();
        select_family(&mut app, "workflow.ask.ask");
        app.insert_prompt_text("\nTheme check {{user_prompt}}");
        app.settings.prompts.workspace_tab = PromptWorkspaceTab::Diff;
        app.settings.prompts.reference_tab = PromptReferenceTab::Diff;
        let diff_text = render_settings_for_test(&mut app, 160, 30, 1, 1);
        assert!(
            diff_text.contains("+ Theme check"),
            "{theme:?}\n{diff_text}"
        );

        // Verify Diff actually applies the theme's diff_add_bg palette color.
        app.layout = UiLayout::default();
        let backend = TestBackend::new(160, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                app.render_settings(frame, area, 1, 1, true);
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        let has_themed_diff_bg = (0..buf.area.height)
            .flat_map(|y| (0..buf.area.width).map(move |x| buf[(x, y)].bg))
            .any(|bg| bg == palette.diff_add_bg);
        assert!(
            has_themed_diff_bg,
            "expected theme diff_add_bg for {theme:?}"
        );

        app.request_leave_prompt_settings(SettingsPage::General);
        let modal_text = render_settings_for_test(&mut app, 120, 28, 1, 1);
        assert!(modal_text.contains("Unsaved Changes"), "{theme:?}");
    }
}

#[test]
fn external_conflict_reset_group_customized_filter_and_variable_chips_work_end_to_end() {
    let (_temp, root) = temp_git_repo();
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.open_prompt_settings();

    // Insert a variable via the inline Editor Variables quick-bar chip in 2-pane mode.
    let _ = render_settings_for_test(&mut app, 110, 26, 1, 1);
    let chip_hit = prompt_hit(&app, PromptHitKind::VariableChip(0));
    let before = app.settings.prompts.draft.clone();
    app.handle_prompt_mouse_down(chip_hit, chip_hit.area.x, chip_hit.area.y);
    assert_ne!(app.settings.prompts.draft, before);
    assert_eq!(app.settings.prompts.region, PromptSettingsRegion::Editor);
    // Save clean edit.
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
    assert!(!app.settings.prompts.dirty());

    // Modify a prompt in collapsed Rework & Recovery, then verify Customized filter auto-expands it.
    select_family(&mut app, "callsite.task.tests_rework");
    app.insert_prompt_text("\nExtra test rework hint.");
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
    assert!(!app.settings.prompts.dirty());
    assert!(
        app.settings
            .prompts
            .collapsed_groups
            .contains("Rework & Recovery")
    );
    let _ = render_settings_for_test(&mut app, 120, 28, 1, 1);
    let custom_chip = prompt_hit(
        &app,
        PromptHitKind::FilterChip(PromptFilterMode::Customized),
    );
    app.handle_prompt_mouse_down(custom_chip, custom_chip.area.x, custom_chip.area.y);
    assert_eq!(
        app.settings.prompts.filter_mode,
        PromptFilterMode::Customized
    );
    let custom_pres = app.prompt_presentation();
    assert!(custom_pres.visible_rows.iter().any(|r| matches!(
        r,
        catalog_list::PromptVisibleRow::Entry { row_id, .. } if row_id.persisted_id() == "callsite.task.tests_rework"
    )));
    // Switching back to All restores Rework & Recovery to collapsed.
    let _ = render_settings_for_test(&mut app, 120, 28, 1, 1);
    let all_chip = prompt_hit(&app, PromptHitKind::FilterChip(PromptFilterMode::All));
    app.handle_prompt_mouse_down(all_chip, all_chip.area.x, all_chip.area.y);
    assert!(
        app.settings
            .prompts
            .collapsed_groups
            .contains("Rework & Recovery")
    );

    // Group Overview [Reset group] resets only Rework & Recovery, leaving Plan & Build customized.
    app.load_selected_prompt_item(Some(PromptListItem::Group("Rework & Recovery".to_owned())))
        .unwrap();
    let overview = render_prompt_settings_text(&mut app, 120, 28, 1, 1);
    assert!(overview.contains("[Reset group]"), "{overview}");
    let reset_grp = prompt_hit(
        &app,
        PromptHitKind::HeaderAction(PromptHeaderAction::ResetSelectedGroup),
    );
    app.handle_prompt_mouse_down(reset_grp, reset_grp.area.x, reset_grp.area.y);
    assert!(matches!(
        app.settings.prompts.confirmation.as_ref().map(|m| &m.kind),
        Some(PromptConfirmationKind::ResetGroup {
            category,
            customized_count: 1
        }) if category == "Rework & Recovery"
    ));
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let cat = app.settings.prompts.catalog.as_ref().unwrap();
    assert_eq!(
        cat.family_entry("callsite.task.tests_rework")
            .unwrap()
            .status,
        PromptEntryStatus::Default
    );
    assert_eq!(
        cat.family_entry("shared.plan").unwrap().status,
        PromptEntryStatus::Modified
    );

    // External conflict banner [Reload] and [Overwrite] work cleanly.
    select_family(&mut app, "shared.plan");
    app.insert_prompt_text("\nLocal conflicting edit.");
    let path = crate::prompt_catalog::prompts_path(&root);
    let mut raw: serde_json::Value = crate::artifacts::read_json(&path).unwrap();
    raw["overrides"]["workflow.plan_implement_review.plan"]["template"] =
        serde_json::json!("External disk version {{user_prompt}}");
    crate::artifacts::write_json(&path, &raw).unwrap();
    app.settings.prompts.external_conflict = true;
    let conflict_text = render_prompt_settings_text(&mut app, 130, 28, 1, 1);
    assert!(conflict_text.contains("[Reload]"), "{conflict_text}");
    assert!(conflict_text.contains("[Overwrite]"), "{conflict_text}");
    let overwrite_hit = prompt_hit(
        &app,
        PromptHitKind::HeaderAction(PromptHeaderAction::OverwriteExternal),
    );
    app.handle_prompt_mouse_down(overwrite_hit, overwrite_hit.area.x, overwrite_hit.area.y);
    assert!(!app.settings.prompts.external_conflict);
    assert!(!app.settings.prompts.dirty());
}

#[test]
fn passive_prompt_settings_blocks_every_mutation_including_drift_and_chips() {
    let (_temp, root) = temp_git_repo();
    let prompts_path = crate::prompt_catalog::prompts_path(&root);
    // Seed a drifted override on disk (both members of shared.plan) before opening in passive mode.
    crate::artifacts::write_json(
        &prompts_path,
        &PromptOverridesFile {
            version: PROMPT_OVERRIDES_VERSION,
            overrides: BTreeMap::from([
                (
                    "workflow.plan_implement_review.plan".to_owned(),
                    PromptOverride {
                        template: "Custom {{user_prompt}}".to_owned(),
                        base_hash: "old-hash".to_owned(),
                        acknowledged_warnings: Vec::new(),
                    },
                ),
                (
                    "tui.interactive.plan".to_owned(),
                    PromptOverride {
                        template: "Custom {{user_prompt}}".to_owned(),
                        base_hash: "old-hash".to_owned(),
                        acknowledged_warnings: Vec::new(),
                    },
                ),
            ]),
        },
    )
    .unwrap();
    let raw_before: serde_json::Value = crate::artifacts::read_json(&prompts_path).unwrap();

    let mut app = TuiApp::new(root).unwrap();
    app.workspace_owner = None;
    assert!(!app.owns_workspace());
    app.open_prompt_settings();
    let original_draft = app.settings.prompts.draft.clone();

    // Navigation and search still work.
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
    assert!(app.settings.prompts.search_editing);
    app.handle_prompt_settings_paste("plan");
    assert_eq!(app.settings.prompts.filter, "plan");
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    app.settings.prompts.filter.clear();
    app.sync_selection_after_filter_change();

    // All keyboard mutations are blocked.
    app.settings.prompts.region = PromptSettingsRegion::Editor;
    for key in [
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
        KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL),
        KeyEvent::new(KeyCode::Char('r'), KeyModifiers::ALT),
        KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL),
        KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL),
    ] {
        app.error_message = None;
        app.handle_prompt_settings_key(key);
        assert_eq!(app.settings.prompts.draft, original_draft, "{key:?}");
        assert!(app.settings.prompts.confirmation.is_none(), "{key:?}");
        assert!(
            app.error_message.is_some(),
            "expected passive notice for {key:?}"
        );
    }
    app.error_message = None;
    app.handle_prompt_settings_paste("pasted text");
    assert_eq!(app.settings.prompts.draft, original_draft);
    assert!(app.error_message.is_some());

    // Header actions (Discard, Reset, KeepDrift, ResetSelectedGroup) & VariableChip blocked.
    for action in [
        PromptHeaderAction::Save,
        PromptHeaderAction::Discard,
        PromptHeaderAction::Reset,
        PromptHeaderAction::KeepDrift,
        PromptHeaderAction::ResetSelectedGroup,
    ] {
        app.error_message = None;
        app.handle_prompt_header_action(action);
        assert!(
            app.error_message.is_some(),
            "expected passive notice for {action:?}"
        );
    }
    app.error_message = None;
    app.insert_prompt_variable_at(0);
    assert_eq!(app.settings.prompts.draft, original_draft);
    assert!(app.error_message.is_some());

    app.settings.prompts.region = PromptSettingsRegion::List;
    app.error_message = None;
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::SHIFT));
    assert!(app.settings.prompts.confirmation.is_none());
    assert!(app.error_message.is_some());

    let raw_after: serde_json::Value = crate::artifacts::read_json(&prompts_path).unwrap();
    assert_eq!(raw_after, raw_before);
}

#[tokio::test]
async fn prompt_settings_render_and_typing_perform_no_ui_thread_disk_io() {
    let (_temp, root) = temp_git_repo();
    let mut app = TuiApp::new(root).unwrap();
    app.onboarding = None;
    app.open_core_tab(MainView::Settings);
    app.open_prompt_settings();
    app.settings.prompts.region = PromptSettingsRegion::Editor;

    let (tx, mut rx) = mpsc::unbounded_channel();
    {
        let _guard = crate::tui::guarded_fs::forbid_io();
        let _ = render_settings_for_test(&mut app, 160, 30, 1, 1);
        let _ = render_settings_for_test(&mut app, 110, 26, 1, 1);
        let _ = render_settings_for_test(&mut app, 72, 22, 1, 1);
        app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE));
        let _ = render_settings_for_test(&mut app, 120, 26, 1, 1);
        let now = Instant::now();
        assert!(app.prompt_settings_service_deadline(now).is_some());
        // Service hook spawns only the off-thread external poll worker (no autosave, no UI I/O).
        assert!(!app.service_prompt_settings(now, Some(&tx)));
    }

    let msg = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("external poll worker should respond")
        .expect("channel open");
    assert!(matches!(
        msg,
        TuiMessage::PromptSettings(
            super::super::super::messages::PromptSettingsMessage::ExternalPoll { .. }
        )
    ));
    app.handle_tui_message(msg);
    assert!(app.settings.prompts.dirty());
}

#[test]
fn dirty_search_clear_and_group_header_click_execute_expected_actions_after_modal() {
    let (_temp, root) = temp_git_repo();
    let mut app = TuiApp::new(root).unwrap();
    app.open_prompt_settings();

    // Filter to a collapsed group, edit the matching prompt, then click [×] SearchClear.
    app.settings.prompts.filter = "transport.skill".to_owned();
    app.sync_selection_after_filter_change();
    app.insert_prompt_text(" ");
    assert!(app.settings.prompts.dirty());

    let _ = render_prompt_settings_text(&mut app, 120, 28, 1, 1);
    let clear_hit = prompt_hit(&app, PromptHitKind::SearchClear);
    app.handle_prompt_mouse_down(clear_hit, clear_hit.area.x, clear_hit.area.y);
    assert!(matches!(
        app.settings.prompts.confirmation.as_ref().map(|m| &m.kind),
        Some(PromptConfirmationKind::UnsavedChanges {
            action: PromptUnsavedAction::ClearSearch,
            ..
        })
    ));
    // Discard confirms and clears the search filter (without entering search_editing).
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
    assert!(app.settings.prompts.filter.is_empty());
    assert!(!app.settings.prompts.search_editing);
    assert!(
        app.settings
            .prompts
            .collapsed_groups
            .contains("System & Transport")
    );

    // Edit Plan, click collapsed Rework & Recovery header, then Save & continue -> toggles + selects it.
    select_family(&mut app, "shared.plan");
    app.insert_prompt_text("\nSaved before group click.");
    let _ = render_prompt_settings_text(&mut app, 120, 32, 1, 1);
    let pres = app.prompt_presentation();
    let rework_row = pres
        .visible_rows
        .iter()
        .position(|r| matches!(r, catalog_list::PromptVisibleRow::Group { category, .. } if category == "Rework & Recovery"))
        .unwrap();
    let header_hit = prompt_hit(&app, PromptHitKind::GroupHeader(rework_row));
    app.handle_prompt_mouse_down(header_hit, header_hit.area.x, header_hit.area.y);
    assert!(matches!(
        app.settings.prompts.confirmation.as_ref().map(|m| &m.kind),
        Some(PromptConfirmationKind::UnsavedChanges {
            save_state: PromptUnsavedSaveState::Clean,
            action: PromptUnsavedAction::ToggleGroup(cat),
            ..
        }) if cat == "Rework & Recovery"
    ));
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
    assert_eq!(
        app.settings.prompts.selected_item,
        Some(PromptListItem::Group("Rework & Recovery".to_owned()))
    );
    assert!(
        !app.settings
            .prompts
            .collapsed_groups
            .contains("Rework & Recovery")
    );
}

#[test]
fn header_discard_preserves_mixed_family_and_save_on_tab_switch_keeps_prompts_page() {
    let (_temp, root) = temp_git_repo();
    let path = crate::prompt_catalog::prompts_path(&root);
    // Seed differing overrides for the two shared.plan members -> Mixed family.
    crate::artifacts::write_json(
        &path,
        &PromptOverridesFile {
            version: PROMPT_OVERRIDES_VERSION,
            overrides: BTreeMap::from([(
                "workflow.plan_implement_review.plan".to_owned(),
                PromptOverride {
                    template: "Workflow-only custom plan {{user_prompt}}".to_owned(),
                    base_hash: PromptCatalog::load_from_owner(&root)
                        .unwrap()
                        .definition("workflow.plan_implement_review.plan")
                        .unwrap()
                        .default_hash
                        .clone(),
                    acknowledged_warnings: Vec::new(),
                },
            )]),
        },
    )
    .unwrap();

    let mut app = TuiApp::new(root.clone()).unwrap();
    app.open_core_tab(MainView::Settings);
    let settings_id = app.active_tab_id().unwrap();
    let dashboard_id = app.push_tab(MainTabKind::Core(MainView::Dashboard));
    app.activate_tab_by_id(settings_id);
    app.open_prompt_settings();
    assert!(app.settings.prompts.source_mixed);

    // Edit the mixed draft, then click header [Discard]: draft reverts AND source_mixed stays true!
    let member_template = app.settings.prompts.draft.clone();
    app.insert_prompt_text("\nTemporary edit.");
    assert!(app.settings.prompts.dirty());
    let pane_id = app.active_pane_id;
    let _ = render_prompt_settings_text(&mut app, 120, 28, pane_id, settings_id);
    let discard_hit = prompt_hit(
        &app,
        PromptHitKind::HeaderAction(PromptHeaderAction::Discard),
    );
    app.handle_prompt_mouse_down(discard_hit, discard_hit.area.x, discard_hit.area.y);
    assert_eq!(app.settings.prompts.draft, member_template);
    assert!(!app.settings.prompts.dirty());
    assert!(app.settings.prompts.source_mixed);
    assert!(app.settings.prompts.pending_family_draft());

    // Saving still opens unification modal and unifies all members.
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
    assert!(matches!(
        app.settings.prompts.confirmation.as_ref().map(|m| &m.kind),
        Some(PromptConfirmationKind::ApplyWarnings { mixed_members, .. }) if mixed_members.len() == 2
    ));
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(!app.settings.prompts.source_mixed);

    // Now edit cleanly and switch to Dashboard via Save & continue -> Settings stays on Prompts page.
    app.insert_prompt_text("\nSaved across tab switch.");
    app.activate_tab_by_id(dashboard_id);
    assert!(matches!(
        app.settings.prompts.confirmation.as_ref().map(|m| &m.kind),
        Some(PromptConfirmationKind::UnsavedChanges {
            save_state: PromptUnsavedSaveState::Clean,
            ..
        })
    ));
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
    assert_eq!(app.active_tab_id(), Some(dashboard_id));
    assert_eq!(app.settings.page, SettingsPage::Prompts);
}

#[test]
fn short_terminal_modal_never_panics_and_narrow_height_exposes_region_switcher() {
    let (_temp, root) = temp_git_repo();
    let mut app = TuiApp::new(root).unwrap();
    app.open_prompt_settings();
    app.insert_prompt_text("\nUnsaved edit.");
    app.request_leave_prompt_settings(SettingsPage::General);

    // Previously root.height in 5..=7 panicked in desired_height.clamp(6, 5).
    for height in [4_u16, 5, 6, 7, 8, 10] {
        let _ = render_settings_for_test(&mut app, 48, height, 1, 1);
    }
    app.settings.prompts.confirmation = None;

    // Width >= 84 with content height < 12 enters Narrow mode AND shows Catalog/Prompt nav switcher.
    let short_wide = render_settings_for_test(&mut app, 100, 11, 1, 1);
    assert_eq!(app.settings.prompts.layout_mode, PromptLayoutMode::Narrow);
    assert!(
        app.layout
            .prompt_hits
            .iter()
            .any(|h| h.kind == PromptHitKind::NarrowRegion(false)),
        "{short_wide}"
    );
    assert!(
        app.layout
            .prompt_hits
            .iter()
            .any(|h| h.kind == PromptHitKind::NarrowRegion(true)),
        "{short_wide}"
    );
}

#[test]
fn editor_accepts_altgr_braces_normalizes_crlf_paste_and_resets_member_on_switch() {
    let (_temp, root) = temp_git_repo();
    let mut app = TuiApp::new(root).unwrap();
    app.onboarding = None;
    app.open_core_tab(MainView::Settings);
    app.focus_pane = FocusPane::Main;
    app.open_prompt_settings();
    select_family(&mut app, "shared.commit_message");
    app.settings.prompts.member_selected = 2;

    // Switching to another shared family resets member_selected to 0.
    select_family(&mut app, "shared.plan");
    assert_eq!(app.settings.prompts.member_selected, 0);

    // AltGr (CONTROL | ALT) characters like '{', '}', '\' reach Editor through full shell handle_key.
    app.settings.prompts.region = PromptSettingsRegion::Editor;
    app.settings.prompts.draft.clear();
    app.settings.prompts.cursor = 0;
    let (app_tx, _) = mpsc::unbounded_channel();
    let (log_tx, _) = mpsc::unbounded_channel();
    for ch in ['\\', '{', '{', '}'] {
        let key = KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL | KeyModifiers::ALT);
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    }
    assert_eq!(app.settings.prompts.draft, r"\{{}");

    // Pasting CRLF normalizes line endings to LF.
    app.handle_prompt_settings_paste("\r\nline1\r\nline2\rline3");
    assert_eq!(app.settings.prompts.draft, "\\{{}\nline1\nline2\nline3");
    assert!(!app.settings.prompts.draft.contains('\r'));
}

#[test]
fn untouched_default_ctrl_r_inline_insert_invalid_fallback_and_collapsed_clear() {
    let (_temp, root) = temp_git_repo();
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.open_prompt_settings();

    // Ctrl+R on an untouched Default prompt does not open Reset modal or create prompts.json.
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
    assert!(app.settings.prompts.confirmation.is_none());
    assert!(!crate::prompt_catalog::prompts_path(&root).exists());

    // Clicking [+ Insert] on the selected variable row inserts the variable and focuses Editor.
    select_family(&mut app, "tui.question.explain");
    app.settings.prompts.workspace_tab = PromptWorkspaceTab::Variables;
    app.settings.prompts.reference_tab = PromptReferenceTab::Variables;
    app.settings.prompts.region = PromptSettingsRegion::Reference;
    let _ = render_prompt_settings_text(&mut app, 120, 28, 1, 1);
    let insert_hit = prompt_hit(&app, PromptHitKind::VariableInsert(0));
    let before = app.settings.prompts.draft.clone();
    app.handle_prompt_mouse_down(insert_hit, insert_hit.area.x, insert_hit.area.y);
    assert!(app.settings.prompts.draft.len() > before.len());
    assert_eq!(app.settings.prompts.region, PromptSettingsRegion::Editor);

    // External conflict blocks offering Save & continue in UnsavedChanges modal.
    app.settings.prompts.external_conflict = true;
    app.request_leave_prompt_settings(SettingsPage::General);
    assert!(matches!(
        app.settings.prompts.confirmation.as_ref().map(|m| &m.kind),
        Some(PromptConfirmationKind::UnsavedChanges {
            save_state: PromptUnsavedSaveState::BlockedExternalConflict,
            ..
        })
    ));
    let conflict_modal = render_prompt_settings_text(&mut app, 120, 28, 1, 1);
    assert!(
        !conflict_modal.contains("Save & continue"),
        "{conflict_modal}"
    );
    assert!(conflict_modal.contains("[ Discard ]"), "{conflict_modal}");
    app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));

    // InvalidFallback entry surfaces its warning in the contextual header banner.
    let path = crate::prompt_catalog::prompts_path(&root);
    crate::artifacts::write_json(
        &path,
        &PromptOverridesFile {
            version: PROMPT_OVERRIDES_VERSION,
            overrides: BTreeMap::from([(
                "workflow.ask.ask".to_owned(),
                PromptOverride {
                    template: "Broken {{unknown_var}}".to_owned(),
                    base_hash: "any".to_owned(),
                    acknowledged_warnings: Vec::new(),
                },
            )]),
        },
    )
    .unwrap();
    app.open_prompt_settings();
    app.reload_prompt_catalog(Some("workflow.ask.ask")).unwrap();
    let fallback_text = render_prompt_settings_text(&mut app, 120, 28, 1, 1);
    assert!(
        fallback_text.contains("Stored override invalid (using default)"),
        "{fallback_text}"
    );

    // When all groups are manually collapsed, clearing search selects the visible group header.
    for group in catalog_list::PROMPT_GROUP_ORDER {
        app.settings
            .prompts
            .collapsed_groups
            .insert((*group).to_owned());
    }
    app.settings.prompts.filter = "workflow.ask.ask".to_owned();
    app.sync_selection_after_filter_change();
    app.settings.prompts.filter.clear();
    app.sync_selection_after_filter_change();
    assert_eq!(
        app.settings.prompts.selected_item,
        Some(PromptListItem::Group("Plan & Build".to_owned()))
    );
    // Group Overview shortcut bar reflects Group Overview controls, not Variable insertion.
    app.settings.prompts.region = PromptSettingsRegion::Reference;
    let group_bar = render_prompt_settings_text(&mut app, 120, 24, 1, 1);
    assert!(group_bar.contains("Enter/Space Fold"), "{group_bar}");
    assert!(!group_bar.contains("Enter Insert"), "{group_bar}");
}
