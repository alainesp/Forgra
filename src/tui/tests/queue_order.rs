use super::*;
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
