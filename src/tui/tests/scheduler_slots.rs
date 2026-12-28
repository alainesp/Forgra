use super::*;
use crate::tui::scheduler::{
    ActiveTaskPhase, TuiLaunchManifest, read_tui_launch_manifest, write_tui_launch_manifest,
};
use tokio::time::advance;

#[tokio::test(start_paused = true)]
async fn scheduler_blocked_dependency_withdraws_answer_order_but_preserves_launch() {
    let (_temp, root) = temp_root();
    let mut dependency = queued_recent_task(&root, "dependency", OffsetDateTime::UNIX_EPOCH);
    set_recent_task_status(&mut dependency, TaskStatus::Failed);
    let mut task = queued_recent_task(&root, "answer", OffsetDateTime::UNIX_EPOCH);
    task.metadata.depends_on = vec![dependency.metadata.id];
    task.metadata.status = TaskStatus::WaitingForDependencies;
    write_json(task_metadata_path(&task.task_dir), &task.metadata).unwrap();
    let mut manifest = TuiLaunchManifest::resume_workflow(TaskOptions::default())
        .with_serial_predecessors([dependency.metadata.id]);
    manifest.answer_order = Some(7);
    write_tui_launch_manifest(&task.task_dir, &manifest).unwrap();
    let (mut app, tx, _) = test_app_with_channels(root);
    app.restore_queued_tasks(&tx);
    assert!(app.active_tasks.is_empty());
    assert_eq!(
        app.recent_task(task.metadata.id).unwrap().metadata.status,
        TaskStatus::Blocked
    );
    let saved = read_tui_launch_manifest(&task.task_dir).unwrap();
    assert_eq!(saved.answer_order, None);
    assert_eq!(saved.serial_predecessors(), manifest.serial_predecessors());
    assert_eq!(saved.workflow_options(), manifest.workflow_options());
}

#[tokio::test(start_paused = true)]
async fn scheduler_automatic_steps_and_rework_keep_one_worker() {
    let (_temp, root) = temp_root();
    let mut running = queued_recent_task(&root, "workflow", OffsetDateTime::UNIX_EPOCH);
    let other = queued_recent_task(&root, "other", OffsetDateTime::UNIX_EPOCH);
    write_resume_manifest(&other);
    let (mut app, tx, _) = test_app_with_channels(root);
    app.max_active_tasks = 1;
    set_recent_task_status(&mut running, TaskStatus::Running);
    let key = insert_scheduler_task(&mut app, &running, ActiveTaskPhase::Running);
    for step in ["implement", "review", "implement", "tests"] {
        let task_id = running.metadata.id;
        app.handle_task_event(
            key,
            TaskEvent::StepStarted {
                task_id,
                step_id: step.into(),
                worktree: None,
                transcript_path: None,
                transcript_boundary: 0,
            },
        );
        app.handle_task_event(
            key,
            TaskEvent::StepFinished {
                task_id,
                step_id: step.into(),
                harness: None,
            },
        );
        advance(Duration::from_secs(180)).await;
        app.try_start_queued_tasks(&tx);
        assert_eq!(app.active_tasks.len(), 1);
        assert!(app.active_tasks[&key].occupies_slot());
    }
}
