use super::*;
use crate::tui::scheduler::{ActiveTaskPhase, read_tui_launch_manifest};
use uuid::Uuid;

fn queued(root: &Utf8Path, name: &str, dependencies: &[&RecentTask]) -> RecentTask {
    let mut task = queued_recent_task(
        root,
        name,
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(i64::from(name.as_bytes()[0])),
    );
    task.metadata.title = name.to_owned();
    if !dependencies.is_empty() {
        task.metadata.status = TaskStatus::WaitingForDependencies;
        task.metadata.depends_on = dependencies.iter().map(|task| task.metadata.id).collect();
    }
    save(&task);
    write_resume_manifest(&task);
    task
}

fn save(task: &RecentTask) {
    write_json(task_metadata_path(&task.task_dir), &task.metadata).unwrap();
}

fn paused(root: &Utf8Path, limit: usize) -> TuiApp {
    let mut app = test_app(root.to_owned());
    app.set_display_unavailable(true);
    app.max_active_tasks = limit;
    app
}

fn selection(app: &TuiApp, id: Uuid) -> TaskCardSelection {
    app.active_task_key_for_task_id(id)
        .map_or(TaskCardSelection::Recent(id), TaskCardSelection::Active)
}

fn promote(app: &mut TuiApp, task: &RecentTask) {
    let id = task.metadata.id;
    let launch = app.movable_launch(app.recent_task(id).unwrap()).unwrap();
    app.activate_dashboard_card_action(
        selection(app, id),
        DashboardCardAction::MoveToFront(launch),
        &test_channels().0,
    );
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
}

fn assert_front(app: &TuiApp, tasks: &[&RecentTask]) {
    let actual = app
        .dashboard_cards()
        .into_iter()
        .take(tasks.len())
        .map(|c| c.selection)
        .collect::<Vec<_>>();
    let expected = tasks
        .iter()
        .map(|t| selection(app, t.metadata.id))
        .collect::<Vec<_>>();
    assert_eq!(actual, expected);
}

fn assert_next(app: &TuiApp, task: &RecentTask) {
    let key = app.next_queued_task_key().expect("ready launch");
    assert_eq!(app.active_tasks[&key].task_id, Some(task.metadata.id));
}

fn render_move_action_hit(
    app: &mut TuiApp,
    width: u16,
    height: u16,
    task_id: Uuid,
) -> Option<MainContentHit> {
    render_to_buffer(app, width, height);
    let target = selection(app, task_id);
    app.layout
        .main_content_hits
        .iter()
        .find(|hit| {
            hit.scope == TaskDetailHitScope::Dashboard
                && matches!(
                    hit.kind,
                    MainContentHitKind::DashboardAction {
                        selection,
                        action: DashboardCardAction::MoveToFront(_)
                    } if selection == target
                )
        })
        .cloned()
}

#[test]
fn single_queued_task_has_no_move_button() {
    let (_temp, root) = temp_root();
    let a = queued(&root, "A", &[]);
    let mut app = paused(&root, 0);
    show_dashboard_for_modal(&mut app);
    assert_eq!(app.dashboard_cards().len(), 1);
    assert!(render_move_action_hit(&mut app, 130, 30, a.metadata.id).is_none());
    let text = render_to_text(&mut app, 130, 30);
    assert!(!text.contains("Move to front"), "{text}");
}

#[test]
fn only_first_queued_card_hides_move_button() {
    let (_temp, root) = temp_root();
    let a = queued(&root, "A", &[]);
    let b = queued(&root, "B", &[]);
    let c = queued(&root, "C", &[]);
    let mut app = paused(&root, 0);
    show_dashboard_for_modal(&mut app);
    assert_front(&app, &[&a, &b, &c]);
    assert!(render_move_action_hit(&mut app, 130, 44, a.metadata.id).is_none());
    assert!(render_move_action_hit(&mut app, 130, 44, b.metadata.id).is_some());
    assert!(render_move_action_hit(&mut app, 130, 44, c.metadata.id).is_some());
}

#[test]
fn blocked_first_queued_card_leaves_second_move_button_available() {
    let (_temp, root) = temp_root();
    let mut a = queued(&root, "A", &[]);
    a.metadata.status = TaskStatus::Blocked;
    save(&a);
    let b = queued(&root, "B", &[]);
    let mut app = paused(&root, 0);
    show_dashboard_for_modal(&mut app);
    assert_eq!(
        app.dashboard_cards()[0].selection,
        TaskCardSelection::Recent(a.metadata.id)
    );
    assert!(render_move_action_hit(&mut app, 130, 36, a.metadata.id).is_none());
    let hit =
        render_move_action_hit(&mut app, 130, 36, b.metadata.id).expect("second card move button");
    assert!(hit.area.width > 0);
}

#[test]
fn moving_task_transfers_move_button_visibility() {
    let (_temp, root) = temp_root();
    let a = queued(&root, "A", &[]);
    let b = queued(&root, "B", &[]);
    let c = queued(&root, "C", &[]);
    let mut app = paused(&root, 0);
    show_dashboard_for_modal(&mut app);
    assert!(render_move_action_hit(&mut app, 130, 44, a.metadata.id).is_none());
    assert!(render_move_action_hit(&mut app, 130, 44, b.metadata.id).is_some());
    assert!(render_move_action_hit(&mut app, 130, 44, c.metadata.id).is_some());

    promote(&mut app, &b);
    assert_front(&app, &[&b, &a, &c]);
    assert!(render_move_action_hit(&mut app, 130, 44, b.metadata.id).is_none());
    assert!(render_move_action_hit(&mut app, 130, 44, a.metadata.id).is_some());
    assert!(render_move_action_hit(&mut app, 130, 44, c.metadata.id).is_some());

    promote(&mut app, &c);
    assert_front(&app, &[&c, &b, &a]);
    assert!(render_move_action_hit(&mut app, 130, 44, c.metadata.id).is_none());
    assert!(render_move_action_hit(&mut app, 130, 44, b.metadata.id).is_some());
    assert!(render_move_action_hit(&mut app, 130, 44, a.metadata.id).is_some());
}

#[test]
fn repeated_stale_clicks_keep_state_and_reject_replaced_launch() {
    let (_temp, root) = temp_root();
    let a = queued(&root, "A", &[]);
    let b = queued(&root, "B", &[]);
    let c = queued(&root, "C", &[]);
    let mut app = paused(&root, 0);
    show_dashboard_for_modal(&mut app);
    let _ = render_to_buffer(&mut app, 130, 44);
    let hit = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(kind, MainContentHitKind::DashboardAction {
            selection: TaskCardSelection::Recent(id), action: DashboardCardAction::MoveToFront(_)
        } if *id == b.metadata.id)
    });
    let target_selection = selection(&app, b.metadata.id);
    let action = match hit.kind {
        MainContentHitKind::DashboardAction { action, .. } => action,
        _ => unreachable!(),
    };
    app.dashboard_scroll = 3;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert_front(&app, &[&b, &a, &c]);
    assert_eq!(app.selected_task_card, Some(selection(&app, b.metadata.id)));
    assert_eq!(app.dashboard_scroll, 0);
    assert!(app.status_message.as_deref().unwrap().contains("Moved"));

    app.selected_task_card = Some(selection(&app, a.metadata.id));
    app.dashboard_scroll = 2;
    let path = forgra_root(&root).join("tui-queue-order.json");
    let saved = fs::read(&path).unwrap();
    app.activate_dashboard_card_action(target_selection, action, &test_channels().0);
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    assert_eq!(
        app.status_message.as_deref(),
        Some("B is already at the front")
    );
    assert_eq!(app.selected_task_card, Some(selection(&app, a.metadata.id)));
    assert_eq!(app.dashboard_scroll, 2);
    assert_front(&app, &[&b, &a, &c]);
    assert_eq!(fs::read(&path).unwrap(), saved);

    write_resume_manifest(&b);
    app.activate_dashboard_card_action(target_selection, action, &test_channels().0);
    assert!(app.error_message.take().unwrap().contains("queued launch"));
    assert_eq!(app.selected_task_card, Some(selection(&app, a.metadata.id)));
    assert_eq!(app.dashboard_scroll, 2);
    assert_eq!(fs::read(&path).unwrap(), saved);
}

#[test]
fn mouse_icons_narrow_cards_selection_and_disk_free_repaints() {
    let (_temp, root) = temp_root();
    let a = queued(&root, "A", &[]);
    let b = queued(&root, "B", &[]);
    let mut app = paused(&root, 0);
    show_dashboard_for_modal(&mut app);
    for (mode, icon) in [
        (IconMode::Ascii, "<"),
        (IconMode::Unicode, "←"),
        (IconMode::Nerd, ""),
    ] {
        app.icon_mode = mode;
        let _guard = crate::tui::guarded_fs::forbid_io();
        for width in [130_u16, 90, 52] {
            for _ in 0..2 {
                let buffer = render_to_buffer(&mut app, width, 36);
                let hit = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
                    matches!(kind, MainContentHitKind::DashboardAction {
                        selection: TaskCardSelection::Recent(id), action: DashboardCardAction::MoveToFront(_)
                    } if *id == b.metadata.id)
                });
                assert!(
                    (0..hit.area.width)
                        .any(|x| buffer[(hit.area.x + x, hit.area.y)].symbol() == icon),
                    "{mode:?} at width {width}"
                );
                assert!(
                    !app.layout.main_content_hits.iter().any(|hit| matches!(
                        hit.kind,
                        MainContentHitKind::DashboardAction {
                            selection: TaskCardSelection::Recent(id),
                            action: DashboardCardAction::MoveToFront(_)
                        } if id == a.metadata.id
                    )),
                    "{mode:?} at width {width} exposed hidden move target"
                );
                let cleanup = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
                    matches!(kind, MainContentHitKind::DashboardAction {
                            selection: TaskCardSelection::Recent(id), action: DashboardCardAction::Cleanup
                        } if *id == a.metadata.id)
                });
                let card = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
                    matches!(kind, MainContentHitKind::DashboardCard(
                            TaskCardSelection::Recent(id)
                        ) if *id == a.metadata.id)
                });
                let row = buffer_row_text(
                    &buffer,
                    cleanup.area.y,
                    card.area.x.saturating_add(1),
                    card.area.width.saturating_sub(2),
                );
                assert!(!row.contains(icon), "{mode:?} at width {width}: {row:?}");
                assert!(
                    !row.contains("Move to front"),
                    "{mode:?} at width {width}: {row:?}"
                );
            }
        }
    }
    let hit = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(kind, MainContentHitKind::DashboardAction {
            selection: TaskCardSelection::Recent(id), action: DashboardCardAction::MoveToFront(_)
        } if *id == b.metadata.id)
    });
    app.dashboard_scroll = 3;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert_front(&app, &[&b, &a]);
    assert_eq!(app.dashboard_scroll, 0);
    assert_eq!(app.selected_task_card, Some(selection(&app, b.metadata.id)));
    assert!(app.status_message.as_deref().unwrap().contains("Moved"));
    let _guard = crate::tui::guarded_fs::forbid_io();
    for _ in 0..2 {
        render_to_buffer(&mut app, 90, 36);
        let b_selection = selection(&app, b.metadata.id);
        let a_selection = selection(&app, a.metadata.id);
        assert!(
            !app.layout.main_content_hits.iter().any(|hit| matches!(
                hit.kind,
                MainContentHitKind::DashboardAction {
                    selection,
                    action: DashboardCardAction::MoveToFront(_)
                } if selection == b_selection
            )),
            "first card kept move target after move"
        );
        assert!(app.layout.main_content_hits.iter().any(|hit| matches!(
            hit.kind,
            MainContentHitKind::DashboardAction {
                selection,
                action: DashboardCardAction::MoveToFront(_)
            } if selection == a_selection
        )));
    }
}

#[test]
fn repeated_moves_rebalance_window_restore_and_expire_individually() {
    let (_temp, root) = temp_root();
    let a = queued(&root, "A", &[]);
    let b = queued(&root, "B", &[]);
    let c = queued(&root, "C", &[]);
    let d = queued(&root, "D", &[]);
    let tx = test_channels().0;
    let mut app = paused(&root, 1);
    app.restore_queued_tasks(&tx);
    assert_next(&app, &a);
    promote(&mut app, &c);
    assert_next(&app, &c);
    promote(&mut app, &d);
    assert_eq!(app.active_tasks.len(), 1);
    assert_next(&app, &d);
    assert_front(&app, &[&d, &c, &a, &b]);
    promote(&mut app, &d);
    assert!(app.status_message.as_deref().unwrap().contains("already"));
    drop(app);
    let mut app = paused(&root, 1);
    app.restore_queued_tasks(&tx);
    assert_next(&app, &d);
    let key = app.next_queued_task_key().unwrap();
    app.stop_queued_run(key).unwrap();
    app.try_start_queued_tasks(&tx);
    assert_next(&app, &c);
    save(&d);
    write_resume_manifest(&d);
    app.refresh_tasks();
    assert_front(&app, &[&c, &a, &b, &d]);
    write_resume_manifest(&c);
    app.refresh_tasks();
    assert_front(&app, &[&a, &b, &c, &d]);
    app.try_start_queued_tasks(&tx);
    assert_next(&app, &a);
}

#[test]
fn moving_later_card_keeps_reserved_slot_and_precedes_unreserved_answers() {
    let (_temp, root) = temp_root();
    let a = queued(&root, "A", &[]);
    let b = queued(&root, "B", &[]);
    let c = queued(&root, "C", &[]);
    for (task, order) in [(&b, 2), (&c, 1)] {
        let mut manifest = read_tui_launch_manifest(&task.task_dir).unwrap();
        manifest.answer_order = Some(order);
        crate::tui::scheduler::write_tui_launch_manifest(&task.task_dir, &manifest).unwrap();
    }
    let tx = test_channels().0;
    let mut app = paused(&root, 1);
    app.restore_queued_tasks(&tx);
    assert_front(&app, &[&a, &b, &c]);
    assert_next(&app, &c);
    let key = app.next_queued_task_key().unwrap();
    app.active_tasks.get_mut(&key).unwrap().reservation = Some(SlotReservation::Reserved);
    promote(&mut app, &b);
    assert_next(&app, &c);
    assert_eq!(app.active_task_slot_count(), 1);
    assert_eq!(app.active_tasks.len(), 1);

    // Restart releases the reservation but retains the move and answer order.
    drop(app);
    let mut app = paused(&root, 1);
    app.restore_queued_tasks(&tx);
    assert_next(&app, &b);
    app.stop_queued_run(app.next_queued_task_key().unwrap())
        .unwrap();
    app.try_start_queued_tasks(&tx);
    assert_next(&app, &c);
}

#[test]
fn replaced_launch_is_reconsidered_before_dispatch() {
    let (_temp, root) = temp_root();
    let a = queued(&root, "A", &[]);
    let b = queued(&root, "B", &[]);
    let mut app = paused(&root, 1);
    promote(&mut app, &b);
    write_resume_manifest(&b);
    app.set_display_unavailable(false);
    app.try_start_queued_tasks(&test_channels().0);
    assert!(app.active_tasks.is_empty());
    assert_front(&app, &[&a, &b]);
    assert!(app.error_message.is_none());
}

#[test]
fn shared_prerequisites_use_stable_topological_order_and_survive_stop() {
    let (_temp, root) = temp_root();
    let a = queued(&root, "A", &[]);
    let b = queued(&root, "B", &[]);
    let c = queued(&root, "C", &[&b]);
    let d = queued(&root, "D", &[&b]);
    let e = queued(&root, "E", &[&d, &c, &b]);
    let mut app = paused(&root, 5);
    promote(&mut app, &e);
    assert_front(&app, &[&e, &b, &c, &d, &a]);
    assert!(
        app.status_message
            .as_ref()
            .unwrap()
            .contains("3 prerequisites")
    );
    assert_next(&app, &b);
    app.stop_queued_run(app.active_task_key_for_task_id(e.metadata.id).unwrap())
        .unwrap();
    assert_front(&app, &[&b, &c, &d, &a]);
    assert_next(&app, &b);
}

#[test]
fn chain_transitions_and_git_wait_yield_to_ready_tasks() {
    let (_temp, root) = temp_root();
    let a = queued(&root, "A", &[]);
    let mut b = queued(&root, "B", &[]);
    let mut c = queued(&root, "C", &[&b]);
    let d = queued(&root, "D", &[&c]);
    let mut app = paused(&root, 1);
    let tx = test_channels().0;
    app.dashboard_task_projections
        .get_mut(&b.metadata.id)
        .unwrap()
        .git_wait = Some("waiting for Git".to_owned());
    promote(&mut app, &d);
    assert_front(&app, &[&d, &b, &c, &a]);
    assert_next(&app, &a);
    assert!(app.dashboard_cards()[1].status.contains("Git"));
    app.refresh_tasks();
    app.try_start_queued_tasks(&tx);
    assert_next(&app, &b);
    for (previous, next) in [(&mut b, c.metadata.id), (&mut c, d.metadata.id)] {
        let key = app.next_queued_task_key().unwrap();
        app.active_tasks.remove(&key);
        previous.metadata.status = TaskStatus::Completed;
        save(previous);
        app.refresh_tasks();
        app.try_start_queued_tasks(&tx);
        assert_eq!(
            app.active_tasks[&app.next_queued_task_key().unwrap()].task_id,
            Some(next)
        );
    }
}

fn batch_item(root: &Utf8Path, name: &str) -> RecentTask {
    let mut task = queued(root, name, &[]);
    task.metadata.serial = true;
    task.metadata.input = Some(WorkflowInput {
        target: root.to_owned(),
        input: Some(json!({"for_each":{"serial":true,"batch_id":"batch"}})),
        user_prompt: "item".to_owned(),
        image_attachments: vec![],
    });
    save(&task);
    task
}

#[test]
fn serial_batch_projection_only_checks_predecessors_for_the_first_queued_item() {
    use crate::tui::projections::SERIAL_PREDECESSOR_CHECKS;

    let (_temp, root) = temp_root();
    let mut a = batch_item(&root, "A");
    let b = batch_item(&root, "B");
    let c = batch_item(&root, "C");
    write_resume_manifest_with_serial_predecessors(&c, [a.metadata.id, b.metadata.id]);
    let mut app = paused(&root, 1);
    SERIAL_PREDECESSOR_CHECKS.set(0);
    app.refresh_tasks();
    assert_eq!(SERIAL_PREDECESSOR_CHECKS.get(), 0);
    assert!(app.dashboard_task_projections[&a.metadata.id].serial_ready);
    assert!(!app.dashboard_task_projections[&b.metadata.id].serial_ready);
    assert!(!app.dashboard_task_projections[&c.metadata.id].serial_ready);

    for (status, ready) in [(TaskStatus::Failed, false), (TaskStatus::Completed, true)] {
        a.metadata.status = status;
        save(&a);
        SERIAL_PREDECESSOR_CHECKS.set(0);
        app.refresh_tasks();
        assert_eq!(SERIAL_PREDECESSOR_CHECKS.get(), 1);
        assert_eq!(
            app.dashboard_task_projections[&b.metadata.id].serial_ready,
            ready
        );
        assert!(!app.dashboard_task_projections[&c.metadata.id].serial_ready);
    }
}

#[test]
fn serial_batch_and_recorded_predecessors_pass_unrelated_work() {
    let (_temp, root) = temp_root();
    let a = queued(&root, "A", &[]);
    let b = queued(&root, "B", &[]);
    let c = batch_item(&root, "C");
    let d = batch_item(&root, "D");
    write_resume_manifest_with_serial_predecessors(&d, [b.metadata.id]);
    let mut app = paused(&root, 4);
    promote(&mut app, &d);
    assert_front(&app, &[&d, &b, &c, &a]);
    assert_next(&app, &b);
    assert_eq!(
        read_tui_launch_manifest(&d.task_dir)
            .unwrap()
            .serial_predecessors(),
        &[b.metadata.id, c.metadata.id]
    );
    assert!(
        read_tui_launch_manifest(&c.task_dir)
            .unwrap()
            .serial_predecessors()
            .is_empty()
    );
    promote(&mut app, &c);
    assert_next(&app, &c);
    app.set_display_unavailable(false);
    app.max_active_tasks = 5;
    let running = queued(&root, "Running", &[]);
    insert_scheduler_task(&mut app, &running, ActiveTaskPhase::Running);
    app.try_start_queued_tasks(&test_channels().0);
    assert_eq!(app.active_task_slot_count(), 1);
}

#[test]
fn promoted_serial_rehydration_does_not_adopt_replacement_worker() {
    let (_temp, root) = temp_root();
    let mut a = queued(&root, "A", &[]);
    a.metadata.status = TaskStatus::Running;
    save(&a);
    let mut b = queued(&root, "B", &[]);
    let mut c = queued(&root, "C", &[]);
    c.metadata.serial = true;
    save(&c);
    write_resume_manifest_with_serial_predecessors(&c, [a.metadata.id]);
    let mut app = paused(&root, 2);
    let tx = test_channels().0;
    let first = insert_scheduler_task(&mut app, &a, ActiveTaskPhase::Running);
    app.dashboard_task_projections
        .get_mut(&b.metadata.id)
        .unwrap()
        .git_wait = Some("waiting for Git".to_owned());
    promote(&mut app, &c);
    assert!(app.active_task_key_for_task_id(c.metadata.id).is_some());

    app.refresh_tasks();
    app.try_start_queued_tasks(&tx);
    assert!(app.active_task_key_for_task_id(c.metadata.id).is_none());
    let replacement = app.active_task_key_for_task_id(b.metadata.id).unwrap();
    app.active_tasks.get_mut(&replacement).unwrap().phase = ActiveTaskPhase::Running;
    app.active_tasks.remove(&first);
    a.metadata.status = TaskStatus::Completed;
    save(&a);
    app.refresh_tasks();
    app.try_start_queued_tasks(&tx);
    assert_next(&app, &c);
    assert_eq!(
        read_tui_launch_manifest(&c.task_dir)
            .unwrap()
            .serial_predecessors(),
        &[a.metadata.id]
    );
    app.active_tasks.remove(&replacement);
    b.metadata.status = TaskStatus::Failed;
    save(&b);
    app.refresh_tasks();
    assert_next(&app, &c);
}

#[tokio::test(flavor = "current_thread")]
async fn multiple_workers_keep_running_work_and_pending_confirmations() {
    let (_temp, root) = temp_root();
    let a = queued(&root, "A", &[]);
    let b = queued(&root, "B", &[]);
    let c = queued(&root, "C", &[]);
    let d = queued(&root, "D", &[]);
    let mut app = paused(&root, 3);
    let running = insert_scheduler_task(&mut app, &a, ActiveTaskPhase::Running);
    let pending = insert_scheduler_task(&mut app, &b, ActiveTaskPhase::Queued);
    app.active_tasks
        .get_mut(&pending)
        .unwrap()
        .pending_limit_risk_confirmation = Some("quota".to_owned());
    app.restore_queued_tasks(&test_channels().0);
    assert!(app.active_task_key_for_task_id(c.metadata.id).is_some());
    app.set_display_unavailable(false);
    promote(&mut app, &d);
    assert_eq!(app.active_tasks[&running].phase, ActiveTaskPhase::Running);
    assert_eq!(
        app.active_tasks[&pending]
            .pending_limit_risk_confirmation
            .as_deref(),
        Some("quota")
    );
    assert_admission_pending(
        &app.active_tasks[&app.active_task_key_for_task_id(d.metadata.id).unwrap()],
    );
    assert!(app.movable_launch(&d).is_none());
    assert!(app.movable_launch(&a).is_none());
    assert_eq!(app.active_tasks.len(), 3);
}

#[test]
fn stale_click_and_failed_write_leave_order_untouched() {
    let (_temp, root) = temp_root();
    let a = queued(&root, "A", &[]);
    let b = queued(&root, "B", &[]);
    let c = queued(&root, "C", &[]);
    let mut app = paused(&root, 0);
    promote(&mut app, &b);
    let path = forgra_root(&root).join("tui-queue-order.json");
    let saved = fs::read(&path).unwrap();
    let launch = app.movable_launch(&c).unwrap();
    let action = DashboardCardAction::MoveToFront(launch);
    let selection = selection(&app, c.metadata.id);
    let fault = set_before_persist_fault_hook(|path| {
        if path.ends_with("tui-queue-order.json") {
            anyhow::bail!("injected failure");
        }
        Ok(())
    });
    app.activate_dashboard_card_action(selection, action, &test_channels().0);
    assert!(
        app.error_message
            .take()
            .unwrap()
            .contains("injected failure")
    );
    drop(fault);
    write_resume_manifest(&c);
    app.activate_dashboard_card_action(selection, action, &test_channels().0);
    assert!(app.error_message.take().unwrap().contains("changed"));
    assert_front(&app, &[&b, &a, &c]);
    assert_eq!(fs::read(&path).unwrap(), saved);
}

#[test]
fn unavailable_launches_and_unsupported_records_are_untouched() {
    let (_temp, root) = temp_root();
    let mut a = queued(&root, "A", &[]);
    let b = queued(&root, "B", &[]);
    let path = b.task_dir.join("tui-launch.json");
    write_json(&path, &json!({"version": 99})).unwrap();
    let mut app = paused(&root, 0);
    assert!(app.movable_launch(&b).is_none());
    for status in [
        TaskStatus::Blocked,
        TaskStatus::Running,
        TaskStatus::Completed,
    ] {
        a.metadata.status = status;
        assert!(app.movable_launch(&a).is_none());
    }
    a.metadata.status = TaskStatus::Queued;
    let passive = test_app(root.clone());
    assert!(!passive.owns_workspace());
    assert!(passive.movable_launch(&a).is_none());
    let order = forgra_root(&root).join("tui-queue-order.json");
    write_json(&order, &json!({"version": 42, "promoted": []})).unwrap();
    assert!(
        app.promote_launch(app.movable_launch(&a).unwrap(), &[])
            .is_err()
    );
    assert_eq!(
        read_json::<serde_json::Value>(&order).unwrap()["version"],
        42
    );
    assert_eq!(
        read_json::<serde_json::Value>(&path).unwrap()["version"],
        99
    );
}

#[test]
fn legacy_launch_keeps_priority_across_git_deferral_until_resume() {
    let (_temp, root) = temp_root();
    let a = queued(&root, "A", &[]);
    let mut b = queued(&root, "B", &[]);
    let path = b.task_dir.join("tui-launch.json");
    let mut legacy: serde_json::Value = read_json(&path).unwrap();
    legacy.as_object_mut().unwrap().remove("launch_id");
    write_json(&path, &legacy).unwrap();
    let mut app = paused(&root, 1);
    let tx = test_channels().0;
    promote(&mut app, &b);
    let key = app.next_queued_task_key().unwrap();
    app.handle_tui_message_with_sender(
        TuiMessage::Task(TuiTaskMessage::Deferred {
            task_key: key,
            reason: "waiting for Git".to_owned(),
        }),
        &tx,
    );
    app.refresh_tasks();
    app.try_start_queued_tasks(&tx);
    assert_next(&app, &b);
    assert_eq!(read_json::<serde_json::Value>(&path).unwrap(), legacy);
    app.active_tasks.clear();
    b.metadata.status = TaskStatus::Stopped;
    save(&b);
    app.refresh_tasks();
    app.launch_resume_task(b.metadata.id, &tx).unwrap();
    assert!(
        read_tui_launch_manifest(&b.task_dir)
            .unwrap()
            .launch_id
            .is_some()
    );
    assert_next(&app, &a);
    assert_front(&app, &[&a, &b]);
}

#[test]
fn passing_a_serial_launch_preserves_its_tab_and_quota_decision() {
    let (_temp, root) = temp_root();
    let mut a = queued(&root, "A", &[]);
    a.metadata.serial = true;
    save(&a);
    let b = queued(&root, "B", &[]);
    let mut app = paused(&root, 1);
    let tx = test_channels().0;
    app.restore_queued_tasks(&tx);
    let key = app.next_queued_task_key().unwrap();
    app.open_or_focus_active_task_output(key);
    let active = app.active_tasks.get_mut(&key).unwrap();
    let tab_id = active.tab_id.unwrap();
    active.limit_risk_accepted = true;
    promote(&mut app, &b);
    assert_next(&app, &b);
    assert!(
        matches!(&app.tab_by_id(tab_id).unwrap().kind, MainTabKind::Task(tab) if tab.task_id == a.metadata.id)
    );
    app.stop_queued_run(app.next_queued_task_key().unwrap())
        .unwrap();
    app.try_start_queued_tasks(&tx);
    assert_next(&app, &a);
    let restored = &app.active_tasks[&app.next_queued_task_key().unwrap()];
    assert!(restored.limit_risk_accepted);
    assert_eq!(restored.tab_id, Some(tab_id));
}

#[test]
fn folded_card_moves_the_displayed_child_and_keeps_parent_selected() {
    let (_temp, root) = temp_root();
    let a = queued(&root, "A", &[]);
    let (parent, _, child) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Completed,
        TaskStatus::Queued,
    );
    write_resume_manifest(&child);
    let mut app = paused(&root, 1);
    show_dashboard_for_modal(&mut app);
    assert_eq!(
        app.dashboard_cards()[0].selection,
        selection(&app, a.metadata.id)
    );
    assert_eq!(
        app.dashboard_cards()[1].selection,
        TaskCardSelection::Recent(parent.metadata.id)
    );
    assert!(render_move_action_hit(&mut app, 130, 36, a.metadata.id).is_none());
    assert!(render_move_action_hit(&mut app, 130, 36, child.metadata.id).is_some());
    promote(&mut app, &child);
    assert_next(&app, &child);
    assert_eq!(
        app.dashboard_cards()[0].selection,
        TaskCardSelection::Recent(parent.metadata.id)
    );
    assert_eq!(
        app.dashboard_cards()[1].selection,
        selection(&app, a.metadata.id)
    );
    assert!(render_move_action_hit(&mut app, 130, 36, child.metadata.id).is_none());
    assert!(render_move_action_hit(&mut app, 130, 36, a.metadata.id).is_some());
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(parent.metadata.id))
    );
}
