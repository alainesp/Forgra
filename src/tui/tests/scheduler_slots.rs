use super::*;
use crate::tui::scheduler::{
    ActiveTaskPhase, TuiLaunchManifest, read_tui_launch_manifest, tui_launch_manifest_path,
    write_tui_launch_manifest,
};
use tokio::time::advance;

fn waiting_worker(app: &mut TuiApp, run: &RecentTask) -> TaskKey {
    let key = insert_scheduler_task(app, run, ActiveTaskPhase::Running);
    report_wait(app, key, run);
    key
}

fn report_wait(app: &mut TuiApp, task_key: TaskKey, run: &RecentTask) {
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Finished {
        task_key,
        result: Ok(crate::task_runner::TaskOutcome {
            task_id: run.metadata.id,
            status: TaskStatus::WaitingForUser,
            task_dir: run.task_dir.clone(),
        }),
    }));
}

fn implementation_prompt(root: &Utf8Path) -> RecentTask {
    let mut run = implementation_checkpoint_task(root, &[]);
    run.metadata.set_test_graph(workflow_render_test_graph());
    ArtifactStore::open(root, run.metadata.id)
        .unwrap()
        .replace_metadata(&run.metadata)
        .unwrap();
    write_resume_manifest(&run);
    run
}

fn answered_manifest(run: &RecentTask, order: u64) {
    let mut manifest = TuiLaunchManifest::resume_workflow(TaskOptions::default());
    manifest.answer_order = Some(order);
    write_tui_launch_manifest(&run.task_dir, &manifest).unwrap();
}

#[tokio::test(start_paused = true)]
async fn scheduler_reserved_answer_survives_failed_dashboard_refresh() {
    let (_temp, root) = temp_root();
    let mut prompt = implementation_prompt(&root);
    let older = queued_recent_task(&root, "older", OffsetDateTime::UNIX_EPOCH);
    answered_manifest(&older, 1);
    let (mut app, tx, _) = test_app_with_channels(root.clone());
    app.max_active_tasks = 1;
    let old = waiting_worker(&mut app, &prompt);
    let reason = app.answer_resume_reason(prompt.metadata.id);
    set_recent_task_status(&mut prompt, TaskStatus::Stopped);
    app.refresh_tasks();

    // Fail the dashboard read after the answer, leaving the stopped snapshot.
    let sessions = interactive_sessions_dir(&root);
    fs::create_dir_all(sessions.parent().unwrap()).unwrap();
    fs::write(&sessions, b"not a directory").unwrap();
    app.launch_resume_with_reason(prompt.metadata.id, reason, &tx)
        .unwrap();
    assert!(app.error_message.is_some());
    advance(Duration::from_secs(121)).await;
    app.try_start_queued_tasks(&tx);
    assert_eq!(app.active_task_slot_count(), 1);
    assert!(app.active_task_key_for_task_id(older.metadata.id).is_none());

    fs::remove_file(sessions).unwrap();
    app.refresh_tasks();
    app.try_start_queued_tasks(&tx);
    let key = app.active_task_key_for_task_id(prompt.metadata.id).unwrap();
    assert_ne!(old, key);
    assert_admission_pending(&app.active_tasks[&key]);
    assert_eq!(app.active_tasks.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn scheduler_cleanup_releases_missing_serial_prompt_but_keeps_live_worker() {
    let (_temp, root) = temp_root();
    let mut prompt = implementation_prompt(&root);
    prompt.metadata.serial = true;
    write_json(task_metadata_path(&prompt.task_dir), &prompt.metadata).unwrap();
    let other = queued_recent_task(&root, "other", OffsetDateTime::UNIX_EPOCH);
    write_resume_manifest(&other);
    let (mut app, tx, _) = test_app_with_channels(root);
    app.max_active_tasks = 1;
    let old = waiting_worker(&mut app, &prompt);
    assert!(app.has_running_serial_run());
    fs::remove_dir_all(&prompt.task_dir).unwrap();
    app.refresh_tasks();
    app.try_start_queued_tasks(&tx);
    assert!(!app.active_tasks.contains_key(&old));
    let key = app.active_task_key_for_task_id(other.metadata.id).unwrap();
    assert_admission_pending(&app.active_tasks[&key]);
    app.set_recent_tasks(Vec::new());
    app.try_start_queued_tasks(&tx);
    assert_admission_pending(&app.active_tasks[&key]);
}

#[tokio::test(start_paused = true)]
async fn scheduler_stop_during_dependency_admission_withdraws_answer() {
    for stop_before_result in [true, false] {
        let (_temp, root) = temp_root();
        let mut dependency = queued_recent_task(&root, "dependency", OffsetDateTime::UNIX_EPOCH);
        let mut task = queued_recent_task(&root, "answer", OffsetDateTime::UNIX_EPOCH);
        task.metadata.depends_on = vec![dependency.metadata.id];
        write_json(task_metadata_path(&task.task_dir), &task.metadata).unwrap();
        answered_manifest(&task, 1);
        let (mut app, tx, _) = test_app_with_channels(root.clone());
        let key = insert_scheduler_task(&mut app, &task, ActiveTaskPhase::Queued);
        let active = app.active_tasks.get_mut(&key).unwrap();
        active.live_answer_sender = Some(mpsc::unbounded_channel().0);
        let control = TaskControl {
            tui_owned: true,
            cancellation_token: active.cancellation_token.clone(),
            ..Default::default()
        };
        if stop_before_result {
            app.stop_queued_run(key).unwrap();
        }
        let outcome = crate::launch_manifest::execute_tui_launch_manifest(
            root.clone(),
            task.metadata.id,
            read_tui_launch_manifest(&task.task_dir).unwrap(),
            control,
        )
        .await
        .unwrap();
        if stop_before_result {
            assert_eq!(outcome.status, TaskStatus::Stopped);
        } else {
            assert_eq!(outcome.status, TaskStatus::WaitingForDependencies);
            assert_eq!(
                read_tui_launch_manifest(&task.task_dir)
                    .unwrap()
                    .answer_order,
                Some(1)
            );
            app.stop_queued_run(key).unwrap();
        }
        app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Finished {
            task_key: key,
            result: Ok(outcome),
        }));
        set_recent_task_status(&mut dependency, TaskStatus::Completed);
        app.refresh_tasks();
        app.try_start_queued_tasks(&tx);
        assert!(app.active_tasks.is_empty());
        assert_eq!(
            app.recent_task(task.metadata.id).unwrap().metadata.status,
            TaskStatus::Stopped
        );
        assert!(!tui_launch_manifest_path(&task.task_dir).exists());
    }
}

#[tokio::test(start_paused = true)]
async fn scheduler_reserved_reply_precedes_older_answers_through_confirmation_and_cancellation() {
    let (_temp, root) = temp_root();
    let mut prompt = implementation_prompt(&root);
    let older = queued_recent_task(&root, "older", OffsetDateTime::UNIX_EPOCH);
    answered_manifest(&older, 41);
    let (mut app, tx, log) = test_app_with_channels(root);
    app.max_active_tasks = 1;
    waiting_worker(&mut app, &prompt);
    let reason = app.answer_resume_reason(prompt.metadata.id);
    set_recent_task_status(&mut prompt, TaskStatus::Stopped);
    app.refresh_tasks();
    // Pause starts to inspect the handoff before admission.
    app.max_active_tasks = 0;
    app.launch_resume_with_reason(prompt.metadata.id, reason, &tx)
        .unwrap();
    let key = app.active_task_key_for_task_id(prompt.metadata.id).unwrap();
    let active = app.active_tasks.get_mut(&key).unwrap();
    assert_eq!(active.answer_order, Some(42));
    active.pending_limit_risk_confirmation = Some("Continue?".into());
    app.max_active_tasks = 1;
    advance(Duration::from_secs(300)).await;
    app.try_start_queued_tasks(&tx);
    assert_eq!(app.next_queued_task_key(), Some(key));
    assert_eq!(app.active_task_slot_count(), 1);
    assert!(
        matches!(app.confirmation, Some((_, ConfirmAction::ContinueLimitRisk { task_key })) if task_key == key)
    );
    app.handle_confirmation_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &log)
        .unwrap();
    assert!(!tui_launch_manifest_path(&prompt.task_dir).exists());
    assert_eq!(app.active_task_slot_count(), 0);
    app.try_start_queued_tasks(&tx);
    let key = app.active_task_key_for_task_id(older.metadata.id).unwrap();
    assert_admission_pending(&app.active_tasks[&key]);
}

#[tokio::test(start_paused = true)]
async fn scheduler_answered_serial_waits_for_recorded_and_batch_predecessors_outside_window() {
    for batch in [false, true] {
        let (_temp, root) = temp_root();
        let mut first =
            queued_recent_task_with_serial(&root, "first", OffsetDateTime::UNIX_EPOCH, true);
        let mut second = queued_recent_task_with_serial(
            &root,
            "second",
            OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
            true,
        );
        let mut manifest = TuiLaunchManifest::resume_workflow(TaskOptions::serial());
        manifest.answer_order = Some(1);
        if batch {
            for run in [&mut first, &mut second] {
                run.metadata.input = Some(WorkflowInput {
                    target: root.clone(),
                    user_prompt: "item".into(),
                    input: Some(json!({"for_each":{"serial":true, "batch_id":"same"}})),
                    image_attachments: Vec::new(),
                });
                write_json(task_metadata_path(&run.task_dir), &run.metadata).unwrap();
            }
        } else {
            manifest = manifest.with_serial_predecessors([first.metadata.id]);
        }
        write_tui_launch_manifest(&second.task_dir, &manifest).unwrap();
        write_resume_manifest(&first);
        let (mut app, tx, _) = test_app_with_channels(root);
        app.max_active_tasks = 1;
        app.restore_queued_tasks(&tx);
        let key = app.active_task_key_for_task_id(first.metadata.id).unwrap();
        assert_admission_pending(&app.active_tasks[&key]);
        assert_eq!(
            read_tui_launch_manifest(&second.task_dir)
                .unwrap()
                .serial_predecessors(),
            [first.metadata.id]
        );
        app.refresh_tasks();
        app.try_start_queued_tasks(&tx);
        assert_eq!(app.active_tasks.len(), 1);
        assert_admission_pending(&app.active_tasks[&key]);
    }
}

#[tokio::test(start_paused = true)]
async fn scheduler_dependency_wait_releases_reservation_and_preserves_answer_order() {
    let (_temp, root) = temp_root();
    let mut dependency = queued_recent_task(&root, "dependency", OffsetDateTime::UNIX_EPOCH);
    let mut prompt = implementation_prompt(&root);
    prompt.metadata.depends_on = vec![dependency.metadata.id];
    write_json(task_metadata_path(&prompt.task_dir), &prompt.metadata).unwrap();
    let other = queued_recent_task(&root, "other", OffsetDateTime::UNIX_EPOCH);
    write_resume_manifest(&other);
    let (mut app, tx, _) = test_app_with_channels(root);
    app.max_active_tasks = 1;
    waiting_worker(&mut app, &prompt);
    let reason = app.answer_resume_reason(prompt.metadata.id);
    set_recent_task_status(&mut prompt, TaskStatus::Stopped);
    app.refresh_tasks();
    app.launch_resume_with_reason(prompt.metadata.id, reason, &tx)
        .unwrap();
    assert_eq!(
        app.recent_task(prompt.metadata.id).unwrap().metadata.status,
        TaskStatus::WaitingForDependencies
    );
    let other_key = app.active_task_key_for_task_id(other.metadata.id).unwrap();
    assert_admission_pending(&app.active_tasks[&other_key]);
    assert_eq!(
        read_tui_launch_manifest(&prompt.task_dir)
            .unwrap()
            .answer_order,
        Some(1)
    );
    set_recent_task_status(&mut dependency, TaskStatus::Completed);
    app.refresh_tasks();
    app.try_start_queued_tasks(&tx);
    assert_eq!(app.active_tasks.len(), 1);
    assert_admission_pending(&app.active_tasks[&other_key]);
    assert_eq!(
        app.recent_task(prompt.metadata.id).unwrap().metadata.status,
        TaskStatus::Queued
    );
}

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
async fn scheduler_ordinary_recovery_clears_stale_answer_priority() {
    for status in [TaskStatus::Blocked, TaskStatus::Stopped, TaskStatus::Failed] {
        let (_temp, root) = temp_root();
        let mut run = implementation_prompt(&root);
        set_recent_task_status(&mut run, status);
        answered_manifest(&run, 1);
        let ordinary = queued_recent_task(&root, "older", OffsetDateTime::UNIX_EPOCH);
        write_resume_manifest(&ordinary);
        let (mut app, tx, _) = test_app_with_channels(root);
        app.max_active_tasks = 1;
        app.launch_resume_task(run.metadata.id, &tx).unwrap();
        assert_eq!(
            read_tui_launch_manifest(&run.task_dir)
                .unwrap()
                .answer_order,
            None
        );
        let key = app
            .active_task_key_for_task_id(ordinary.metadata.id)
            .unwrap();
        assert_admission_pending(&app.active_tasks[&key]);
    }
}

#[tokio::test(start_paused = true)]
async fn scheduler_implement_approval_at_103_seconds_keeps_the_slot() {
    let (_temp, root) = temp_root();
    let prompt = implementation_prompt(&root);
    let other = queued_recent_task(&root, "other", OffsetDateTime::UNIX_EPOCH);
    write_resume_manifest(&other);
    let (mut app, tx, log) = test_app_with_channels(root);
    app.max_active_tasks = 1;
    let old = waiting_worker(&mut app, &prompt);
    let press = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &log)
            .unwrap();
    };
    advance(Duration::from_secs(2)).await;
    app.try_start_queued_tasks(&tx);
    assert_eq!(app.active_task_slot_count(), 1);
    assert_eq!(app.active_tasks.len(), 1);
    press(&mut app, KeyCode::Esc);
    assert!(app.pending_user_question_dialog().is_none());
    advance(Duration::from_secs(101)).await;
    app.resume_task_or_reopen_user_input(prompt.metadata.id, &tx)
        .unwrap();
    press(&mut app, KeyCode::Char('c'));
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let key = app.active_task_key_for_task_id(prompt.metadata.id).unwrap();
    assert_ne!(key, old);
    assert_admission_pending(&app.active_tasks[&key]);
    assert_eq!(
        read_tui_launch_manifest(&prompt.task_dir)
            .unwrap()
            .answer_order,
        Some(1)
    );
    report_wait(&mut app, old, &prompt);
    app.try_start_queued_tasks(&tx);
    assert_eq!(app.active_tasks.len(), 1);
    assert_admission_pending(&app.active_tasks[&key]);
}

#[tokio::test(start_paused = true)]
async fn scheduler_wait_deadlines_are_independent_and_duplicate_finishes_do_not_extend_them() {
    let (_temp, root) = temp_root();
    let first = implementation_prompt(&root);
    let second = implementation_prompt(&root);
    let other = queued_recent_task(&root, "other", OffsetDateTime::UNIX_EPOCH);
    write_resume_manifest(&other);
    let (mut app, tx, _) = test_app_with_channels(root);
    app.max_active_tasks = 2;
    let key = waiting_worker(&mut app, &first);
    advance(Duration::from_secs(20)).await;
    waiting_worker(&mut app, &second);
    advance(Duration::from_secs(99)).await;
    report_wait(&mut app, key, &first);
    app.refresh_tasks();
    app.try_start_queued_tasks(&tx);
    assert_eq!(app.active_task_slot_count(), 2);
    assert!(app.active_task_key_for_task_id(other.metadata.id).is_none());
    advance(Duration::from_secs(1)).await;
    assert_eq!(app.active_task_slot_count(), 1);
    app.try_start_queued_tasks(&tx);
    let next = app.active_task_key_for_task_id(other.metadata.id).unwrap();
    assert_admission_pending(&app.active_tasks[&next]);
    assert!(!app.active_tasks[&key].slot_reserved());
    assert_eq!(app.active_task_slot_count(), 2);
}

#[tokio::test(start_paused = true)]
async fn scheduler_expired_prompt_does_not_become_a_new_serial_predecessor() {
    let (_temp, root) = temp_root();
    let mut prompt = implementation_prompt(&root);
    let serial = queued_recent_task_with_serial(&root, "serial", OffsetDateTime::UNIX_EPOCH, true);
    write_resume_manifest(&serial);
    let (mut app, tx, _) = test_app_with_channels(root);
    app.max_active_tasks = 1;
    waiting_worker(&mut app, &prompt);
    advance(Duration::from_secs(120)).await;
    app.try_start_queued_tasks(&tx);
    let key = app.active_task_key_for_task_id(serial.metadata.id).unwrap();
    assert_admission_pending(&app.active_tasks[&key]);
    let reason = app.answer_resume_reason(prompt.metadata.id);
    set_recent_task_status(&mut prompt, TaskStatus::Stopped);
    app.refresh_tasks();
    app.launch_resume_with_reason(prompt.metadata.id, reason, &tx)
        .unwrap();
    assert_eq!(app.active_tasks.len(), 1);
    assert_admission_pending(&app.active_tasks[&key]);
    assert_eq!(
        read_tui_launch_manifest(&prompt.task_dir)
            .unwrap()
            .answer_order,
        Some(1)
    );
}

#[tokio::test(start_paused = true)]
async fn scheduler_serial_answer_reuses_exclusive_slot_and_next_prompt_renews_it() {
    let (_temp, root) = temp_root();
    let mut prompt = implementation_prompt(&root);
    prompt.metadata.serial = true;
    write_json(task_metadata_path(&prompt.task_dir), &prompt.metadata).unwrap();
    let (mut app, tx, _) = test_app_with_channels(root);
    app.max_active_tasks = 1;
    let old = waiting_worker(&mut app, &prompt);
    advance(Duration::from_secs(180)).await;
    let reason = app.answer_resume_reason(prompt.metadata.id);
    set_recent_task_status(&mut prompt, TaskStatus::Stopped);
    app.refresh_tasks();
    app.launch_resume_with_reason(prompt.metadata.id, reason, &tx)
        .unwrap();
    let key = app.active_task_key_for_task_id(prompt.metadata.id).unwrap();
    assert_ne!(old, key);
    assert_admission_pending(&app.active_tasks[&key]);
    app.handle_task_event(
        key,
        TaskEvent::Started {
            task_id: prompt.metadata.id,
            task_dir: prompt.task_dir.clone(),
        },
    );
    set_recent_task_status(&mut prompt, TaskStatus::WaitingForUser);
    report_wait(&mut app, key, &prompt);
    report_wait(&mut app, old, &prompt);
    assert_eq!(app.active_tasks.len(), 1);
    assert!(app.has_running_serial_run());
    assert_eq!(app.active_tasks[&key].answer_order, None);
}

#[tokio::test(start_paused = true)]
async fn scheduler_serial_prompt_excludes_other_workers_until_restart() {
    let (_temp, root) = temp_root();
    let mut run = implementation_prompt(&root);
    run.metadata.serial = true;
    ArtifactStore::open(&root, run.metadata.id)
        .unwrap()
        .replace_metadata(&run.metadata)
        .unwrap();
    let other = queued_recent_task(&root, "other", OffsetDateTime::UNIX_EPOCH);
    write_resume_manifest(&other);
    let (mut app, tx, _) = test_app_with_channels(root.clone());
    app.max_active_tasks = 2;
    waiting_worker(&mut app, &run);
    advance(Duration::from_secs(300)).await;
    app.try_start_queued_tasks(&tx);
    assert!(app.has_running_serial_run());
    assert!(
        app.active_tasks
            .values()
            .all(|a| a.live_answer_sender.is_none())
    );
    drop(app);
    let (mut restarted, tx, _) = test_app_with_channels(root);
    restarted.restore_queued_tasks(&tx);
    assert!(!restarted.has_running_serial_run());
    assert_admission_pending(
        &restarted.active_tasks[&restarted
            .active_task_key_for_task_id(other.metadata.id)
            .unwrap()],
    );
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

#[tokio::test(start_paused = true)]
async fn scheduler_answer_order_displaces_unstarted_serial_and_survives_restart() {
    let (_temp, root) = temp_root();
    let ordinary =
        queued_recent_task_with_serial(&root, "serial", OffsetDateTime::UNIX_EPOCH, true);
    write_resume_manifest(&ordinary);
    let earlier = implementation_prompt(&root);
    let mut later = implementation_prompt(&root);
    later.metadata.created_at += time::Duration::seconds(1);
    write_json(task_metadata_path(&later.task_dir), &later.metadata).unwrap();
    let (mut app, tx, _) = test_app_with_channels(root.clone());
    app.max_active_tasks = 1;
    insert_scheduler_task(&mut app, &ordinary, ActiveTaskPhase::Queued);
    for (index, task) in [&later, &earlier].into_iter().enumerate() {
        let reason = app.answer_resume_reason(task.metadata.id);
        let mut saved = task.clone();
        set_recent_task_status(&mut saved, TaskStatus::Stopped);
        app.refresh_tasks();
        app.launch_resume_with_reason(task.metadata.id, reason, &tx)
            .unwrap();
        assert_eq!(
            read_tui_launch_manifest(&task.task_dir)
                .unwrap()
                .answer_order,
            Some(index as u64 + 1)
        );
    }
    assert_eq!(app.active_tasks.len(), 1);
    let first = app.active_task_key_for_task_id(later.metadata.id).unwrap();
    assert_admission_pending(&app.active_tasks[&first]);
    drop(app);
    let (mut app, tx, _) = test_app_with_channels(root);
    app.max_active_tasks = 1;
    app.restore_queued_tasks(&tx);
    assert_eq!(app.allocate_answer_order().unwrap(), 3);
    let first = app.active_task_key_for_task_id(later.metadata.id).unwrap();
    assert_admission_pending(&app.active_tasks[&first]);
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Deferred {
        task_key: first,
        reason: "checkout busy".into(),
    }));
    app.dashboard_task_projections
        .get_mut(&later.metadata.id)
        .unwrap()
        .git_wait = Some("checkout busy".into());
    app.try_start_queued_tasks(&tx);
    let next = app
        .active_task_key_for_task_id(earlier.metadata.id)
        .unwrap();
    assert_admission_pending(&app.active_tasks[&next]);
    assert_eq!(
        read_tui_launch_manifest(&later.task_dir)
            .unwrap()
            .answer_order,
        Some(1)
    );
}

#[tokio::test(start_paused = true)]
async fn scheduler_failed_answer_launch_write_does_not_queue_or_duplicate() {
    let (_temp, root) = temp_root();
    let mut run = implementation_prompt(&root);
    let (mut app, tx, _) = test_app_with_channels(root);
    let key = waiting_worker(&mut app, &run);
    let reason = app.answer_resume_reason(run.metadata.id);
    set_recent_task_status(&mut run, TaskStatus::Stopped);
    app.refresh_tasks();
    let target = tui_launch_manifest_path(&run.task_dir);
    let _fault = set_before_persist_fault_hook(move |path| {
        if path == target.as_std_path() {
            anyhow::bail!("cannot write launch");
        }
        Ok(())
    });
    assert!(
        app.launch_resume_with_reason(run.metadata.id, reason, &tx)
            .is_err()
    );
    assert_eq!(
        read_tui_launch_manifest(&run.task_dir)
            .unwrap()
            .answer_order,
        None
    );
    app.try_start_queued_tasks(&tx);
    report_wait(&mut app, key, &run);
    app.try_start_queued_tasks(&tx);
    assert!(app.active_tasks.is_empty());
    assert_eq!(
        app.recent_task(run.metadata.id).unwrap().metadata.status,
        TaskStatus::Stopped
    );
}
