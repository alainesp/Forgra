use super::*;
use crate::workflows::types::{FeatureEvidence, FeatureSuggestion, ResearchEvidenceKind};
use uuid::Uuid;

fn fs_item(
    title: &str,
    score: u32,
    sourced: bool,
    rationale_lines: usize,
) -> FeatureSuggestionDialogItem {
    let rationale = (0..rationale_lines)
        .map(|index| format!("Reason {index} for {title} in enough detail to scroll."))
        .collect::<Vec<_>>()
        .join("\n\n");
    FeatureSuggestionDialogItem {
        suggestion: FeatureSuggestion {
            title: title.to_owned(),
            rationale,
            score,
            evidence: vec![FeatureEvidence {
                kind: if sourced {
                    ResearchEvidenceKind::External
                } else {
                    ResearchEvidenceKind::LocalInference
                },
                summary: "Supporting evidence summary for this suggestion.".into(),
                url: sourced.then(|| "https://source.example/report".to_owned()),
            }],
        },
        added: false,
    }
}

fn fs_dialog(task_id: Uuid, items: Vec<FeatureSuggestionDialogItem>) -> FeatureSuggestionsDialog {
    FeatureSuggestionsDialog {
        task_id,
        features: items,
        filter: FeatureSuggestionFilter::All,
        selected: 0,
        scroll: 0,
        list_scroll: 0,
        detail_scroll: 0,
        detail_selected: None,
        reveal_selection: false,
        last_inner_width: 0,
        last_inner_height: 0,
    }
}

fn fs_app(
    items: Vec<FeatureSuggestionDialogItem>,
) -> (
    TestTempDir,
    TuiApp,
    Uuid,
    mpsc::UnboundedSender<TuiMessage>,
    mpsc::UnboundedSender<crate::task_runner::TaskEvent>,
) {
    let (temp, root) = temp_root();
    let mut app = test_app(root);
    let (app_tx, log_tx) = test_channels();
    let task_id = Uuid::new_v4();
    app.open_core_tab(MainView::Dashboard);
    app.feature_suggestions_dialogs
        .push_back(fs_dialog(task_id, items));
    app.visible_non_question_modal = Some(VisibleNonQuestionModal::FeatureSuggestions { task_id });
    (temp, app, task_id, app_tx, log_tx)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn center(area: Rect) -> (u16, u16) {
    (
        area.x.saturating_add(area.width / 2),
        area.y.saturating_add(area.height / 2),
    )
}

fn selected(app: &TuiApp) -> usize {
    app.pending_feature_suggestions_dialog()
        .expect("dialog open")
        .selected
}

#[test]
fn page_keys_scroll_details_without_changing_selection() {
    let (_temp, mut app, _task_id, app_tx, _log_tx) = fs_app(vec![
        fs_item("First long", 80, true, 40),
        fs_item("Second long", 70, true, 40),
    ]);
    render_to_buffer(&mut app, 140, 40);
    let info = app
        .layout
        .feature_suggestions_layout_info
        .expect("layout info");
    assert!(info.split && info.detail_row_count > info.detail_viewport);

    app.handle_feature_suggestions_dialog_key(key(KeyCode::PageDown), &app_tx);
    let dialog = app.pending_feature_suggestions_dialog().unwrap();
    assert_eq!(dialog.selected, 0);
    assert!(dialog.detail_scroll > 0, "page down scrolled details");

    app.handle_feature_suggestions_dialog_key(key(KeyCode::Down), &app_tx);
    let dialog = app.pending_feature_suggestions_dialog().unwrap();
    assert_eq!(dialog.selected, 1);
    assert_eq!(
        dialog.detail_scroll, 0,
        "selection change resets detail reading"
    );

    app.handle_feature_suggestions_dialog_key(key(KeyCode::PageDown), &app_tx);
    app.handle_feature_suggestions_dialog_key(key(KeyCode::PageUp), &app_tx);
    let dialog = app.pending_feature_suggestions_dialog().unwrap();
    assert_eq!(dialog.selected, 1, "paging never changes selection");
}

#[test]
fn wheel_routes_to_the_hovered_pane_only() {
    let items: Vec<_> = (0..10)
        .map(|index| fs_item(&format!("Suggestion {index}"), 50 + index, true, 30))
        .collect();
    let (_temp, mut app, _task_id, app_tx, log_tx) = fs_app(items);
    let _ = app_tx;
    render_to_buffer(&mut app, 140, 24);
    let info = app
        .layout
        .feature_suggestions_layout_info
        .expect("layout info");
    assert!(info.split && info.list_row_count > info.list_viewport);
    let list_area = app.layout.feature_suggestion_list_area.expect("list area");
    let detail_area = app
        .layout
        .feature_suggestion_detail_area
        .expect("detail area");
    let header_area = app
        .layout
        .feature_suggestion_filter_all_hit
        .expect("filter hit");

    let (x, y) = center(detail_area);
    app.handle_mouse_event_with_channels(mouse(MouseEventKind::ScrollDown, x, y), &app_tx, &log_tx)
        .unwrap();
    let dialog = app.pending_feature_suggestions_dialog().unwrap();
    assert!(
        dialog.detail_scroll > 0,
        "wheel over details scrolls details"
    );
    assert_eq!(dialog.list_scroll, 0, "wheel over details leaves the list");

    let (x, y) = center(list_area);
    app.handle_mouse_event_with_channels(mouse(MouseEventKind::ScrollDown, x, y), &app_tx, &log_tx)
        .unwrap();
    let dialog = app.pending_feature_suggestions_dialog().unwrap();
    assert!(dialog.list_scroll > 0, "wheel over list scrolls the list");
    let detail_after = dialog.detail_scroll;

    let (x, y) = center(header_area);
    app.handle_mouse_event_with_channels(mouse(MouseEventKind::ScrollDown, x, y), &app_tx, &log_tx)
        .unwrap();
    let dialog = app.pending_feature_suggestions_dialog().unwrap();
    assert_eq!(
        dialog.detail_scroll, detail_after,
        "wheel over header controls does nothing"
    );
    assert_eq!(dialog.selected, 0, "wheel never changes selection");
}

#[test]
fn clickable_filters_rows_and_add_actions() {
    let (_temp, mut app, _task_id, app_tx, _log_tx) = fs_app(vec![
        fs_item("Local first", 60, false, 6),
        fs_item("Sourced second", 70, true, 40),
        fs_item("Sourced third", 80, true, 6),
    ]);
    render_to_buffer(&mut app, 140, 40);

    let sourced_hit = app
        .layout
        .feature_suggestion_filter_sourced_hit
        .expect("sourced filter hit");
    let (x, y) = center(sourced_hit);
    assert!(app.handle_feature_suggestions_dialog_mouse_down(x, y, &app_tx));
    let dialog = app.pending_feature_suggestions_dialog().unwrap();
    assert_eq!(dialog.filter, FeatureSuggestionFilter::Sourced);
    assert_eq!(
        dialog.selected, 1,
        "selection moves to first visible sourced suggestion"
    );

    render_to_buffer(&mut app, 140, 40);
    app.handle_feature_suggestions_dialog_key(key(KeyCode::PageDown), &app_tx);
    let detail_before = app
        .pending_feature_suggestions_dialog()
        .unwrap()
        .detail_scroll;
    assert!(detail_before > 0);

    let all_hit = app
        .layout
        .feature_suggestion_filter_all_hit
        .expect("all filter hit");
    let (x, y) = center(all_hit);
    assert!(app.handle_feature_suggestions_dialog_mouse_down(x, y, &app_tx));
    let dialog = app.pending_feature_suggestions_dialog().unwrap();
    assert_eq!(dialog.filter, FeatureSuggestionFilter::All);
    assert_eq!(dialog.selected, 1, "preserved selection stays selected");
    assert_eq!(
        dialog.detail_scroll, detail_before,
        "preserved selection keeps detail scroll"
    );

    render_to_buffer(&mut app, 140, 40);
    let third_add = app
        .layout
        .feature_suggestion_add_hits
        .iter()
        .find(|hit| hit.index == 2)
        .expect("add hit for third row")
        .area;
    let (x, y) = center(third_add);
    assert!(app.handle_feature_suggestions_dialog_mouse_down(x, y, &app_tx));
    let dialog = app.pending_feature_suggestions_dialog().unwrap();
    assert_eq!(dialog.selected, 2, "background Add selects its row first");
    assert!(dialog.features[2].added, "background Add adds its row");
}

#[test]
fn enter_adds_once_and_failure_keeps_item_unadded() {
    let (_temp, mut app, _task_id, app_tx, _log_tx) = fs_app(vec![
        fs_item("Addable", 75, true, 4),
        fs_item("Also addable", 65, false, 4),
    ]);
    render_to_buffer(&mut app, 140, 40);
    let backlog_before = app.backlog_items.len();

    app.handle_feature_suggestions_dialog_key(key(KeyCode::Enter), &app_tx);
    let dialog = app.pending_feature_suggestions_dialog().unwrap();
    assert!(dialog.features[0].added);
    assert_eq!(dialog.selected, 0, "selection stays after adding");
    assert_eq!(app.backlog_items.len(), backlog_before + 1);

    app.handle_feature_suggestions_dialog_key(key(KeyCode::Enter), &app_tx);
    assert_eq!(
        app.backlog_items.len(),
        backlog_before + 1,
        "repeated Add is a no-op"
    );

    app.workspace_owner = None;
    app.handle_feature_suggestions_dialog_key(key(KeyCode::Down), &app_tx);
    app.handle_feature_suggestions_dialog_key(key(KeyCode::Enter), &app_tx);
    let dialog = app.pending_feature_suggestions_dialog().unwrap();
    assert!(
        !dialog.features[1].added,
        "failed add leaves the item unadded"
    );
    assert!(
        app.error_message.is_some(),
        "failure surfaces on the error channel"
    );
}

#[test]
fn add_all_confirmation_accept_cancel_and_modal_precedence() {
    let (_temp, mut app, task_id, app_tx, log_tx) = fs_app(vec![
        fs_item("One", 60, true, 4),
        fs_item("Two", 70, false, 4),
    ]);
    render_to_buffer(&mut app, 140, 40);

    // Cancel path first.
    app.handle_feature_suggestions_dialog_key(key(KeyCode::Char('a')), &app_tx);
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::AddVisibleFeatureSuggestions { task_id: id }) if *id == task_id
    ));
    render_to_buffer(&mut app, 140, 40);
    assert_eq!(
        app.current_visible_modal_dialog(),
        Some(VisibleModalDialog::Confirmation),
        "confirmation takes precedence over the suggestions dialog"
    );
    let filter_before = app.pending_feature_suggestions_dialog().unwrap().filter;
    let sourced_hit = app.layout.feature_suggestion_filter_sourced_hit;
    if let Some(area) = sourced_hit {
        let (x, y) = center(area);
        app.handle_mouse_event_with_channels(
            mouse(MouseEventKind::Down(MouseButton::Left), x, y),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    assert_eq!(
        app.pending_feature_suggestions_dialog().unwrap().filter,
        filter_before,
        "controls behind the confirmation cannot activate"
    );
    app.handle_confirmation_key(key(KeyCode::Esc), &app_tx, &log_tx)
        .unwrap();
    assert!(app.confirmation.is_none());
    assert!(!app.pending_feature_suggestions_dialog().unwrap().features[0].added);

    // Accept path through the clickable Add All control.
    render_to_buffer(&mut app, 140, 40);
    let add_all_hit = app
        .layout
        .feature_suggestion_add_all_hit
        .expect("enabled Add All hit");
    let (x, y) = center(add_all_hit);
    assert!(app.handle_feature_suggestions_dialog_mouse_down(x, y, &app_tx));
    assert!(
        app.confirmation.is_some(),
        "clicking Add All requests confirmation"
    );
    app.handle_confirmation_key(key(KeyCode::Enter), &app_tx, &log_tx)
        .unwrap();
    let dialog = app
        .pending_feature_suggestions_dialog()
        .expect("dialog stays open");
    assert!(dialog.features.iter().all(|item| item.added));
    assert_eq!(
        dialog.selected, 1,
        "bulk add leaves selection on the last added suggestion"
    );
}

#[test]
fn resize_across_breakpoint_preserves_selection_and_detail_position() {
    let (_temp, mut app, _task_id, app_tx, _log_tx) = fs_app(vec![
        fs_item("First", 60, true, 40),
        fs_item("Second", 70, true, 40),
        fs_item("Third", 80, false, 40),
    ]);
    render_to_buffer(&mut app, 140, 40);
    app.handle_feature_suggestions_dialog_key(key(KeyCode::Down), &app_tx);
    app.handle_feature_suggestions_dialog_key(key(KeyCode::Down), &app_tx);
    app.handle_feature_suggestions_dialog_key(key(KeyCode::PageDown), &app_tx);
    let detail_before = app
        .pending_feature_suggestions_dialog()
        .unwrap()
        .detail_scroll;
    assert!(detail_before > 0);

    render_to_buffer(&mut app, 84, 32);
    assert_eq!(
        selected(&app),
        2,
        "selection survives the breakpoint change"
    );
    let info = app
        .layout
        .feature_suggestions_layout_info
        .expect("inline info");
    assert!(!info.split);

    render_to_buffer(&mut app, 140, 40);
    assert_eq!(selected(&app), 2);
    assert!(
        app.pending_feature_suggestions_dialog()
            .unwrap()
            .detail_scroll
            > 0,
        "detail reading position survives the round trip"
    );
}

#[test]
fn inline_selection_scrolls_the_combined_body() {
    let items: Vec<_> = (0..12)
        .map(|index| fs_item(&format!("Inline {index}"), 60, true, 2))
        .collect();
    let (_temp, mut app, _task_id, app_tx, _log_tx) = fs_app(items);
    render_to_buffer(&mut app, 84, 24);
    let info = app
        .layout
        .feature_suggestions_layout_info
        .expect("layout info");
    assert!(!info.split);

    for _ in 0..8 {
        app.handle_feature_suggestions_dialog_key(key(KeyCode::Down), &app_tx);
    }
    render_to_buffer(&mut app, 84, 24);
    assert_eq!(selected(&app), 8);
    let dialog = app.pending_feature_suggestions_dialog().unwrap();
    assert!(dialog.scroll > 0, "inline body reveals the selected row");
    assert_eq!(
        dialog.detail_scroll, 0,
        "selection change starts details at top"
    );
    assert!(
        app.layout
            .feature_suggestion_row_hits
            .iter()
            .any(|hit| hit.index == 8),
        "selected row is visible"
    );
}

#[test]
fn inline_scroll_back_to_top_clears_detail_reading() {
    let (_temp, mut app, _task_id, app_tx, _log_tx) =
        fs_app(vec![fs_item("Only long", 80, true, 30)]);
    render_to_buffer(&mut app, 84, 24);
    let info = app
        .layout
        .feature_suggestions_layout_info
        .expect("layout info");
    assert!(!info.split);

    app.handle_feature_suggestions_dialog_key(key(KeyCode::PageDown), &app_tx);
    let dialog = app.pending_feature_suggestions_dialog().unwrap();
    assert!(dialog.scroll > 0);
    assert!(dialog.detail_scroll > 0);

    app.handle_feature_suggestions_dialog_key(key(KeyCode::PageUp), &app_tx);
    let dialog = app.pending_feature_suggestions_dialog().unwrap();
    assert_eq!(dialog.scroll, 0);
    assert_eq!(dialog.detail_scroll, 0);

    render_to_buffer(&mut app, 140, 40);
    let info = app
        .layout
        .feature_suggestions_layout_info
        .expect("layout info");
    assert!(info.split);
    assert_eq!(
        app.pending_feature_suggestions_dialog()
            .unwrap()
            .detail_scroll,
        0
    );
}

#[test]
fn shrink_to_inline_at_top_keeps_selected_row_visible() {
    let (_temp, mut app, _task_id, app_tx, _log_tx) = fs_app(vec![
        fs_item("First", 60, true, 6),
        fs_item("Second", 70, true, 6),
        fs_item("Third", 80, true, 6),
    ]);
    render_to_buffer(&mut app, 140, 40);
    app.handle_feature_suggestions_dialog_key(key(KeyCode::Down), &app_tx);
    render_to_buffer(&mut app, 140, 40);
    assert_eq!(selected(&app), 1);

    render_to_buffer(&mut app, 84, 32);
    let info = app
        .layout
        .feature_suggestions_layout_info
        .expect("layout info");
    assert!(!info.split);
    assert_eq!(selected(&app), 1);
    assert!(
        app.layout
            .feature_suggestion_row_hits
            .iter()
            .any(|hit| hit.index == 1),
        "selected row stays visible when details start at the top"
    );
}

#[test]
fn inline_resize_while_reading_details_keeps_reading_position() {
    let (_temp, mut app, _task_id, app_tx, _log_tx) =
        fs_app(vec![fs_item("Only long", 80, true, 30)]);
    render_to_buffer(&mut app, 84, 24);
    app.handle_feature_suggestions_dialog_key(key(KeyCode::PageDown), &app_tx);
    let before = app
        .pending_feature_suggestions_dialog()
        .unwrap()
        .detail_scroll;
    assert!(before > 0);

    render_to_buffer(&mut app, 80, 24);
    let info = app
        .layout
        .feature_suggestions_layout_info
        .expect("layout info");
    assert!(!info.split);
    let after = app
        .pending_feature_suggestions_dialog()
        .unwrap()
        .detail_scroll;
    assert!(after > 0, "inline resize preserves detail reading position");
}

#[test]
fn filter_change_reveals_new_selection_in_long_list() {
    let items: Vec<_> = (0..20)
        .map(|index| {
            fs_item(
                &format!("Suggestion {index}"),
                60 + index,
                index % 2 == 1,
                2,
            )
        })
        .collect();
    let (_temp, mut app, _task_id, app_tx, log_tx) = fs_app(items);
    render_to_buffer(&mut app, 140, 24);
    let info = app
        .layout
        .feature_suggestions_layout_info
        .expect("layout info");
    assert!(info.split && info.list_row_count > info.list_viewport);
    let list_area = app.layout.feature_suggestion_list_area.expect("list area");
    let (x, y) = center(list_area);
    for _ in 0..4 {
        app.handle_mouse_event_with_channels(
            mouse(MouseEventKind::ScrollDown, x, y),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    assert!(
        app.pending_feature_suggestions_dialog()
            .unwrap()
            .list_scroll
            > 0
    );
    render_to_buffer(&mut app, 140, 24);
    let sourced_hit = app
        .layout
        .feature_suggestion_filter_sourced_hit
        .expect("sourced filter hit");
    let (x, y) = center(sourced_hit);
    assert!(app.handle_feature_suggestions_dialog_mouse_down(x, y, &app_tx));
    assert_eq!(selected(&app), 1, "first sourced suggestion selected");

    render_to_buffer(&mut app, 140, 24);
    assert_eq!(selected(&app), 1);
    assert!(
        app.layout
            .feature_suggestion_row_hits
            .iter()
            .any(|hit| hit.index == 1),
        "new selection scrolls into view"
    );
}

#[test]
fn filter_change_with_retained_selection_keeps_row_visible() {
    let items: Vec<_> = (0..20)
        .map(|index| fs_item(&format!("Suggestion {index}"), 60 + index, index >= 10, 2))
        .collect();
    let (_temp, mut app, _task_id, app_tx, _log_tx) = fs_app(items);
    render_to_buffer(&mut app, 140, 24);
    for _ in 0..10 {
        app.handle_feature_suggestions_dialog_key(key(KeyCode::Down), &app_tx);
    }
    render_to_buffer(&mut app, 140, 24);
    assert_eq!(selected(&app), 10);
    assert!(
        app.pending_feature_suggestions_dialog()
            .unwrap()
            .list_scroll
            > 0
    );

    let sourced_hit = app
        .layout
        .feature_suggestion_filter_sourced_hit
        .expect("sourced filter hit");
    let (x, y) = center(sourced_hit);
    assert!(app.handle_feature_suggestions_dialog_mouse_down(x, y, &app_tx));

    render_to_buffer(&mut app, 140, 24);
    assert_eq!(selected(&app), 10, "visible selection is retained");
    assert!(
        app.layout
            .feature_suggestion_row_hits
            .iter()
            .any(|hit| hit.index == 10),
        "retained selection stays visible after filtering"
    );
}

#[test]
fn hit_targets_follow_list_scrolling() {
    let items: Vec<_> = (0..10)
        .map(|index| fs_item(&format!("Suggestion {index}"), 50 + index, true, 3))
        .collect();
    let (_temp, mut app, _task_id, app_tx, log_tx) = fs_app(items);
    render_to_buffer(&mut app, 140, 24);
    let detail_area = app
        .layout
        .feature_suggestion_detail_area
        .expect("detail area");
    let (x, y) = center(detail_area);
    app.handle_mouse_event_with_channels(mouse(MouseEventKind::ScrollDown, x, y), &app_tx, &log_tx)
        .unwrap();
    let list_area = app.layout.feature_suggestion_list_area.expect("list area");
    let (x, y) = center(list_area);
    app.handle_mouse_event_with_channels(mouse(MouseEventKind::ScrollDown, x, y), &app_tx, &log_tx)
        .unwrap();
    app.handle_mouse_event_with_channels(mouse(MouseEventKind::ScrollDown, x, y), &app_tx, &log_tx)
        .unwrap();

    render_to_buffer(&mut app, 140, 24);
    let first_hit = app
        .layout
        .feature_suggestion_row_hits
        .first()
        .copied()
        .expect("visible row hit after scrolling");
    assert!(first_hit.index > 0, "hits moved with the scrolled list");
    let (x, y) = center(first_hit.area);
    assert!(app.handle_feature_suggestions_dialog_mouse_down(x, y, &app_tx));
    assert_eq!(selected(&app), first_hit.index);
}
