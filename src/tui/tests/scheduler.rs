use super::*;

#[test]
fn scheduler_limit_risk_defers_early_reading_until_first_dashboard_publication() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let cached = cached_codex_limit_snapshot(now, None);
    save_usage_limit_estimate_snapshot(&root, &cached).unwrap();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let generation = app.task_dashboard_projection.begin_refresh().unwrap();
    publish_usage_limits(
        &mut app,
        vec![codex_available_limit_entry(98.0, 0.0, None, None)],
    );
    assert_eq!(app.usage_limit_estimate_snapshot.as_ref(), Some(&cached));
    assert_eq!(load_usage_limit_estimate_snapshot(&root).0, Some(cached));
    let observed_at = app.pending_limit_observations[&LimitWindowKind::FiveHour]
        .reading
        .observed_at;
    let snapshot = TaskDashboardSnapshot {
        tasks: vec![completed_priced_limit_history_task(&root, "wf", now, 4)],
        ..Default::default()
    };
    app.handle_projection_message(
        TuiProjectionMessage::TaskDashboard {
            generation,
            result: Ok(Box::new(snapshot)),
        },
        None,
    );
    let fresh = app.current_limit_estimates([], observed_at);
    assert_eq!(fresh[0].windows[0].cached_estimated_at, None);
    assert_eq!(fresh[0].windows[0].remaining_usd, 1.0);
    assert_eq!(
        load_usage_limit_estimate_snapshot(&root).0,
        app.usage_limit_estimate_snapshot
    );
    app.refresh_tasks();
    assert_eq!(app.current_limit_estimates([], observed_at), fresh);
}

#[test]
fn scheduler_limit_risk_early_zero_supersedes_the_cached_window_immediately() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let cached = cached_codex_limit_snapshot(now, None);
    save_usage_limit_estimate_snapshot(&root, &cached).unwrap();
    let mut app = TuiApp::new(root.clone()).unwrap();
    publish_usage_limits(
        &mut app,
        vec![codex_available_limit_entry(0.0, 50.0, None, None)],
    );
    assert!(app.current_limit_estimates([], now).is_empty());
    assert!(
        !load_usage_limit_estimate_snapshot(&root)
            .0
            .unwrap()
            .has_valid_window(now)
    );
}

#[test]
fn scheduler_limit_risk_counts_question_calls_in_the_current_attempt() {
    let (_temp, root) = temp_root();
    let now = time::macros::datetime!(2026-12-15 12:00 UTC);
    let history = (0..5)
        .map(|_| completed_priced_limit_history_task(&root, "wf", now, 10))
        .collect::<Vec<_>>();
    let mut task = completed_priced_limit_history_task(&root, "wf", now, 10).metadata;
    let call = |index, status, tokens_read| {
        let mut audit = dashboard_harness_invocation_audit(
            "plan",
            index,
            status,
            "gpt-5.3-codex",
            StepUsageMetrics {
                tokens_read,
                ..Default::default()
            },
        );
        audit.attempt = 2;
        audit
    };
    let mut failed = call(1, HarnessInvocationStatus::Failed, 6_000_000);
    failed.attempt = 1;
    failed.completed_at = Some(now - time::Duration::hours(6));
    let mut question = call(2, HarnessInvocationStatus::WaitingForUser, 3_000_000);
    question.completed_at = Some(now - time::Duration::minutes(5));
    let running = call(3, HarnessInvocationStatus::Running, 1_000_000);
    task.status = TaskStatus::Running;
    let step = &mut task.steps[0];
    step.status = StepStatus::Running;
    step.completed_at = None;
    step.attempts = 2;
    step.latest_harness_invocation = Some((&running).into());
    record_test_step_executions(&mut task);
    task.updated_at = now;
    let store = ArtifactStore::create(&root, &task).unwrap();
    let first = crate::artifacts::task_execution_file_path(
        store.root(),
        &task.step_executions[0].execution_dir,
        "harness-invocations.json",
    );
    write_json(first, &[failed]).unwrap();
    store
        .write_harness_invocations("plan", &[question, running])
        .unwrap();
    let mut input = TaskCostForecastInput::new(
        task,
        TaskOptions::default(),
        Default::default(),
        HarnessCatalog::with_static_fallbacks(),
    );
    input.load_prior_calls(&store);
    let (_, limits) = measured_limits(
        &[input.limit_task()],
        &[],
        &[codex_available_limit_entry(90.0, 90.0, None, None)],
        now,
    );
    // The failed 6M are outside the five-hour window but still count this week.
    assert_eq!(limits[0].windows[0].full_limit_usd, 700.0 / 90.0);
    assert_eq!(limits[0].windows[1].full_limit_usd, 1750.0 / 90.0);
    let tasks = limit_task_metadata(&history, []);
    let risk = assess_limit_risk(&tasks, &limits, &[], &input, now).unwrap();
    assert_eq!(risk.candidate_upper_usd, 10.5);
    assert_eq!(risk.window, LimitWindowKind::FiveHour);
}

mod planning {
    use super::*;
    use crate::harness_adapters::{HarnessAdapter, HarnessRequest, HarnessResponse};
    use StepAutomationMode::{Automatic, Manual};
    use std::collections::HashMap;
    use tokio::sync::oneshot;
    use uuid::Uuid;

    const FLOW: &str = "plan_implement_review";
    const CALLS: [&str; 4] = ["plan", "plan_difficulty", "replan", "implement"];

    struct Arrival {
        root: Utf8PathBuf,
        step: String,
        release: oneshot::Sender<()>,
    }

    struct PlanningAdapter(mpsc::UnboundedSender<Arrival>);

    #[async_trait::async_trait]
    impl HarnessAdapter for PlanningAdapter {
        async fn execute(&self, request: HarnessRequest) -> anyhow::Result<HarnessResponse> {
            let root = request.execution.workspace.catalog_root.clone().unwrap();
            let step = request.step_id.clone();
            let revision = markdown(&root, "replan");
            let action = match step.as_str() {
                "plan" => FakeAction::text(markdown(&root, "plan")),
                "plan_difficulty" => {
                    FakeAction::json(json!({"difficulty":7,"architectural_interactions":2,
                    "implementation_complexity":2,"defect_risk":1,"verification_difficulty":1,
                    "material_risks":[],"reason":"Edit a file. Verify it."}))
                }
                "replan" => FakeAction::text(revision),
                "implement" => {
                    anyhow::ensure!(
                        request.prompt.contains(&revision),
                        "missing revision in Implement"
                    );
                    FakeAction::json(
                        json!({"changed_files":[],"summary":"Already done","validation_summary":"Checked","patch_artifact":null,"file_line_stats":null}),
                    )
                }
                _ => anyhow::bail!("unexpected {step}"),
            };
            let (release, wait) = oneshot::channel();
            self.0
                .send(Arrival {
                    root,
                    step: step.clone(),
                    release,
                })
                .map_err(|_| anyhow::anyhow!("fixture closed"))?;
            wait.await?;
            FakeHarnessAdapter::with_actions([(step, vec![action])])
                .execute(request)
                .await
        }
    }

    fn markdown(root: &Utf8Path, step: &str) -> String {
        let version = if step == "plan" {
            "Original"
        } else {
            "Revised"
        };
        format!("{version} proposal {}", root.file_name().unwrap())
    }

    struct Run {
        _temp: TestTempDir,
        root: Utf8PathBuf,
        id: Uuid,
        store: ArtifactStore,
        saved: Option<TaskOptions>,
    }

    struct Workspace {
        app: TuiApp,
        tx: mpsc::UnboundedSender<TuiMessage>,
        rx: mpsc::UnboundedReceiver<TuiMessage>,
        logs: mpsc::UnboundedSender<TaskEvent>,
        arrivals: mpsc::UnboundedReceiver<Arrival>,
        calls: HashMap<Utf8PathBuf, Vec<String>>,
        // Dropping the senders also unblocks adapters if an assertion fails.
        paused: HashMap<Utf8PathBuf, oneshot::Sender<()>>,
    }

    impl Workspace {
        fn new(root: Utf8PathBuf) -> Self {
            write_forgra_config(&root, r#"{"replan":{"minimum_difficulty":"high"}}"#);
            let mut app = test_app(root);
            app.forgra_config.replan.minimum_difficulty =
                crate::harness_config::RefactorMinimum::High;
            let (tx, rx) = mpsc::unbounded_channel();
            let (sender, arrivals) = mpsc::unbounded_channel();
            let mut adapters = HarnessAdapterMap::new();
            adapters.insert(HarnessKind::Codex, Arc::new(PlanningAdapter(sender)));
            app.scheduler_adapters = Some(adapters);
            app.max_active_tasks = 4;
            Self {
                app,
                tx,
                rx,
                logs: mpsc::unbounded_channel().0,
                arrivals,
                calls: HashMap::new(),
                paused: HashMap::new(),
            }
        }

        fn launch(&mut self, mode: TaskAutomationMode) -> Run {
            let (temp, root) = temp_git_root();
            crate::harness_config::update_replan_minimum(
                &root,
                crate::harness_config::RefactorMinimum::High,
            )
            .unwrap();
            let label = format!("case-{}", self.calls.len());
            let modes = self.app.live_automation.borrow()[FLOW].clone();
            let options = TaskOptions::default()
                .with_labels([label.clone()])
                .with_automation(mode)
                .with_step_automation_overrides(
                    ["plan", "replan"].map(|id| (id.to_owned(), modes[id])),
                );
            self.app.launch_start_run(
                FLOW.into(),
                WorkflowInput {
                    user_prompt: label.clone(),
                    target: root.clone(),
                    input: None,
                    image_attachments: vec![],
                },
                None,
                options,
                &self.tx,
                &self.logs,
            );
            assert!(
                self.app.error_message.is_none(),
                "{:?}",
                self.app.error_message
            );
            let active = self
                .app
                .active_tasks
                .values()
                .find(|a| a.prompt.as_ref() == Some(&label))
                .unwrap();
            let id = active.task_id.unwrap();
            let store = ArtifactStore::find_from(&self.app.state_dir, id).unwrap();
            let saved = store.read_metadata().unwrap().runtime_options;
            let options = saved.as_ref().unwrap();
            assert_eq!(options.labels(), [label]);
            assert_eq!(options.automation(), mode);
            for step in ["plan", "replan"] {
                assert_eq!(options.step_automation_override(step), Some(modes[step]));
            }
            self.calls.insert(root.clone(), vec![]);
            Run {
                _temp: temp,
                root,
                id,
                store,
                saved,
            }
        }

        fn click(&mut self, id: &str) {
            let mut expected = self.app.live_automation.borrow().clone();
            let modes = expected.get_mut(FLOW).unwrap();
            modes.insert(
                id.into(),
                if modes[id] == Manual {
                    Automatic
                } else {
                    Manual
                },
            );
            click_live_icon(&mut self.app, id);
            let graph = self.app.workflow_graph_for_id(FLOW).unwrap();
            for step in ["plan", "replan"] {
                assert_eq!(
                    self.app
                        .effective_workflow_step_automation(FLOW, graph.step(step).unwrap()),
                    modes[step]
                );
                let value = workflow_step_automation_override(&self.app, FLOW, step);
                assert_eq!(
                    value,
                    (step == "replan" || modes[step] == Automatic).then_some(modes[step])
                );
            }
            assert_eq!(*self.app.live_automation.borrow(), expected);
        }

        fn draft(&mut self) {
            self.app.composer.prompt = "unfinished draft".into();
            self.app.composer.cursor = self.app.composer.prompt.len();
            self.app.focus_pane = FocusPane::Composer;
        }

        async fn advance(&mut self, runs: &[&Run], pause: Option<&str>) {
            let mut pending = runs
                .iter()
                .map(|r| (r.id, &r.root))
                .collect::<HashMap<_, _>>();
            let result = tokio::time::timeout(std::time::Duration::from_secs(45), async {
                while !pending.is_empty() {
                    tokio::select! {
                        Some(arrival) = self.arrivals.recv() => {
                            let calls = self.calls.get_mut(&arrival.root).unwrap();
                            assert_eq!(arrival.step, CALLS[calls.len()]);
                            calls.push(arrival.step.clone());
                            if Some(arrival.step.as_str()) == pause {
                                let id = runs.iter().find(|r| r.root == arrival.root).unwrap().id;
                                assert!(pending.remove(&id).is_some());
                                assert!(self.paused.insert(arrival.root, arrival.release).is_none());
                            } else {
                                assert!(matches!(arrival.step.as_str(), "plan" | "implement"),
                                    "unexpected {}", arrival.step);
                                arrival.release.send(()).unwrap();
                            }
                        }
                        Some(message) = self.rx.recv() => {
                            if let TuiMessage::Task(TuiTaskMessage::Finished { result, .. }) = &message {
                                let outcome = result.as_ref().unwrap();
                                assert!(pause.is_none(), "early finish {outcome:?}, calls {:?}", self.calls);
                                assert!(pending.remove(&outcome.task_id).is_some());
                            }
                            self.app.handle_tui_message_with_sender(message, &self.tx);
                        }
                    }
                }
            }).await;
            assert!(
                result.is_ok(),
                "waiting {pause:?} for {pending:?}, calls {:?}, error {:?}",
                self.calls,
                self.app.error_message
            );
            while let Ok(message) = self.rx.try_recv() {
                self.app.handle_tui_message_with_sender(message, &self.tx);
            }
            self.app.refresh_tasks();
            if let Some(step) = pause {
                assert!(self.app.live_automation.receiver_count() >= self.paused.len());
                for run in runs {
                    self.frame(
                        run,
                        TaskStatus::Running,
                        if step == "plan_difficulty" {
                            "plan"
                        } else {
                            "replan"
                        },
                    );
                }
            }
        }

        fn release(&mut self, run: &Run) {
            self.paused.remove(&run.root).unwrap().send(()).unwrap();
        }

        fn frame(
            &mut self,
            run: &Run,
            status: TaskStatus,
            step: &str,
        ) -> (TaskCardSelection, String) {
            reset_projection_load_counts();
            let _guard = crate::tui::guarded_fs::forbid_io();
            let app = &mut self.app;
            for width in [200, 200, 158] {
                render_to_text(app, width, 54);
            }
            let buffer = render_to_buffer(app, 200, 54);
            let text = buffer_to_text(&buffer);
            let metadata = &app
                .recent_tasks
                .iter()
                .find(|t| t.metadata.id == run.id)
                .unwrap()
                .metadata;
            assert_eq!(metadata.status, status);
            assert_eq!(metadata.runtime_options, run.saved);
            let selection = app
                .active_task_key_for_task_id(run.id)
                .map_or(TaskCardSelection::Recent(run.id), TaskCardSelection::Active);
            let card = app
                .dashboard_cards()
                .into_iter()
                .find(|c| c.selection == selection)
                .unwrap();
            if status == TaskStatus::Running {
                assert!(matches!(selection, TaskCardSelection::Active(_)));
                assert!(metadata.steps.iter().all(|s| s.pending_question.is_none()));
            }
            let waiting = status == TaskStatus::WaitingForUser;
            let visible = app.visible_dashboard_user_question_dialog_owner() == Some(selection);
            assert_eq!(
                card.status,
                match status {
                    TaskStatus::Running => "RUNNING",
                    TaskStatus::WaitingForUser => "WAITING-FOR-USER",
                    _ => "COMPLETED",
                }
            );
            if !visible {
                let tokens = app
                    .layout
                    .main_content_hits
                    .iter()
                    .filter(|hit| {
                        matches!(
                            hit.kind,
                            MainContentHitKind::DashboardStepOutput { selection: owner, .. }
                                if owner == selection
                        )
                    })
                    .map(|hit| buffer_area_text(&buffer, hit.area))
                    .collect::<Vec<_>>();
                assert_eq!(
                    tokens.iter().any(|s| s.ends_with(" replan")),
                    step != "plan",
                    "{tokens:?}"
                );
                if waiting {
                    assert!(
                        tokens
                            .iter()
                            .any(|s| s.starts_with('?') && s.ends_with(step)),
                        "{tokens:?}"
                    );
                }
            }
            if waiting {
                assert_eq!(
                    metadata.step(step).unwrap().status,
                    StepStatus::WaitingForUser
                );
            }
            assert_eq!(
                dashboard_action_hit_exists(app, selection, DashboardCardAction::Resume),
                waiting && !visible
            );
            assert_eq!(projection_load_count(), 0);
            assert_eq!(dashboard_audit_load_count(), 0);
            (selection, text)
        }

        fn checkpoint(&mut self, run: &Run, step: &str) -> serde_json::Value {
            self.frame(run, TaskStatus::WaitingForUser, step);
            assert_eq!(self.app.live_automation.receiver_count(), 0);
            assert!(
                self.app
                    .active_tasks
                    .values()
                    .filter(|a| a.task_id == Some(run.id))
                    .all(|a| a.worker_exited)
            );
            let m = run.store.read_metadata().unwrap();
            assert_eq!(m.id, run.id);
            assert_eq!(m.runtime_options, run.saved);
            assert_eq!(m.status, TaskStatus::WaitingForUser);
            let s = m.step(step).unwrap();
            assert_eq!(s.status, StepStatus::WaitingForUser);
            assert_eq!(
                m.steps
                    .iter()
                    .filter(|s| s.pending_question.is_some())
                    .count(),
                1
            );
            let q = crate::user_questions::read_queued_user_question(&run.store, step).unwrap();
            assert_eq!(q.task_id, run.id);
            assert_eq!(q.step_id, step);
            assert_eq!(
                q.presentation,
                UserQuestionPresentation::PlanApproval {
                    plan_step: step.into()
                }
            );
            let path = s.pending_question.as_ref().unwrap();
            let artifact = s.artifact.as_ref().unwrap();
            let execution = m.latest_step_execution(step).unwrap();
            if step == "plan" {
                assert!(m.step("replan").is_none());
            } else {
                assert_eq!(m.step("plan").unwrap().status, StepStatus::Completed);
            }
            let prefix = format!("{}/", execution.execution_dir);
            assert!(path.starts_with(&prefix) && artifact.starts_with(&prefix));
            let body = run.store.read_markdown_artifact(step).unwrap();
            assert_eq!(body, markdown(&run.root, step));
            let count = if step == "plan" { 2 } else { 3 };
            assert_eq!(self.calls[&run.root], CALLS[..count]);
            assert_eq!(m.step_executions.len(), count - 1);
            assert!(self.arrivals.is_empty());
            json!([
                m.id,
                step,
                q.presentation,
                execution.sequence,
                path,
                fs::read(run.store.root().join(path)).unwrap(),
                artifact,
                body,
                m.step_executions
            ])
        }

        fn enter(&mut self) {
            self.app
                .handle_key(
                    KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                    &self.tx,
                    &self.logs,
                )
                .unwrap();
        }

        fn approve(&mut self, run: &Run, step: &str, changes: &[&str], restart: bool) {
            let snapshot = self.checkpoint(run, step);
            let notice = self.app.modal_dialog_notice().unwrap().label();
            assert_eq!(
                self.app.visible_dashboard_user_question_dialog_owner(),
                None
            );
            if self.calls.len() == 1 || step == "replan" {
                assert_eq!(notice, "Approval waiting");
            } else {
                assert_eq!(notice, "3 dialogs waiting");
            }
            for id in changes {
                self.click(id);
                assert_eq!(self.checkpoint(run, step), snapshot);
                self.app.refresh_tasks();
                assert_eq!(self.checkpoint(run, step), snapshot);
            }
            if restart {
                let modes = self.app.live_automation.borrow().clone();
                drop(self.app.workspace_owner.take());
                let mut app = test_app(self.app.base_dir.clone());
                app.scheduler_adapters = self.app.scheduler_adapters.clone();
                self.app = app;
                self.draft();
                assert_eq!(*self.app.live_automation.borrow(), modes);
                assert_eq!(self.checkpoint(run, step), snapshot);
            }
            let (owner, _) = self.frame(run, TaskStatus::WaitingForUser, step);
            // Keep this card in the viewport when the click helper resizes to 120x40.
            self.app.selected_task_card = Some(owner);
            click_dashboard_resume(&mut self.app, owner, &self.tx, &self.logs);
            let (_, text) = self.frame(run, TaskStatus::WaitingForUser, step);
            assert!(text.contains(&markdown(&run.root, step)), "{text}");
            let (title, action) = if step == "plan" {
                ("┌Plan", "Continue to Replan")
            } else {
                ("┌Replan─", "Continue")
            };
            assert!(
                text.contains(title) && text.contains(&format!("[ {action} ]")),
                "{text}"
            );
            assert_eq!(self.checkpoint(run, step), snapshot);
            for other in self.app.recent_tasks.iter().filter(|t| {
                t.metadata.id != run.id && t.metadata.status == TaskStatus::WaitingForUser
            }) {
                let id = other.metadata.id;
                let selection = self
                    .app
                    .active_task_key_for_task_id(id)
                    .map_or(TaskCardSelection::Recent(id), TaskCardSelection::Active);
                assert!(dashboard_action_hit_exists(
                    &self.app,
                    selection,
                    DashboardCardAction::Resume
                ));
            }
            let m = run.store.read_metadata().unwrap();
            let s = m.step(step).unwrap();
            if restart {
                let artifact = run.store.root().join(s.artifact.as_ref().unwrap());
                let bytes = fs::read(&artifact).unwrap();
                fs::write(&artifact, "stale").unwrap();
                reset_projection_load_counts();
                self.enter();
                assert!(
                    self.app
                        .status_message
                        .as_deref()
                        .unwrap()
                        .contains("question changed")
                );
                assert!(projection_load_count() > 0);
                assert_eq!(self.app.live_automation.receiver_count(), 0);
                assert!(self.arrivals.is_empty());
                let rejected = run.store.read_metadata().unwrap();
                assert_eq!(rejected.status, TaskStatus::WaitingForUser);
                assert_eq!(rejected.step_executions, m.step_executions);
                assert_eq!(
                    rejected.step(step).unwrap().pending_question,
                    s.pending_question
                );
                fs::write(artifact, bytes).unwrap();
                self.app.refresh_tasks();
                assert_eq!(self.checkpoint(run, step), snapshot);
            }
            let history = run.store.root().join(s.pending_question.as_ref().unwrap());
            let bytes = fs::read(&history).unwrap();
            self.enter();
            assert_eq!(fs::read(history).unwrap(), bytes);
            assert!(
                run.store
                    .read_metadata()
                    .unwrap()
                    .step(step)
                    .unwrap()
                    .pending_question
                    .is_none()
            );
            assert_eq!(self.app.live_automation.receiver_count(), 1);
            assert_eq!(
                self.app
                    .active_tasks
                    .values()
                    .filter(|a| a.task_id == Some(run.id) && !a.worker_exited)
                    .count(),
                1
            );
            self.draft();
        }

        fn finish(&mut self, run: &Run, explicit: bool, revised: bool, automatic: bool) {
            assert_eq!(self.app.live_automation.receiver_count(), 0);
            let status = if automatic {
                TaskStatus::Completed
            } else {
                TaskStatus::WaitingForUser
            };
            self.frame(run, status, "implement");
            let m = run.store.read_metadata().unwrap();
            assert_eq!(m.status, status);
            assert_eq!(m.runtime_options, run.saved);
            assert_eq!(
                m.step("implement").unwrap().pending_question.is_some(),
                !automatic
            );
            assert_eq!(self.calls[&run.root], CALLS);
            assert_eq!(
                m.step_executions
                    .iter()
                    .map(|e| e.step_id.as_str())
                    .collect::<Vec<_>>(),
                ["plan", "replan", "implement"]
            );
            for (execution, expected) in m
                .step_executions
                .iter()
                .zip([explicit, revised, !automatic])
            {
                let dir = run.store.root().join(&execution.execution_dir);
                assert_eq!(
                    dir.join("question-0001.json").exists(),
                    expected,
                    "{}",
                    execution.step_id
                );
                assert!(!dir.join("question-0002.json").exists());
            }
            let retry = &m.step("replan").unwrap().retry_state;
            assert_eq!(retry.original_plan, Some(m.step_executions[0].sequence));
            assert_eq!(retry.original_plan_approved, explicit);
            for id in ["plan", "replan"] {
                assert!(m.step(id).unwrap().pending_question.is_none());
                assert_eq!(m.step(id).unwrap().status, StepStatus::Completed);
            }
            assert_eq!(m.effective_artifact_id("plan"), "replan");
            assert_eq!(
                run.store
                    .read_markdown_artifact(m.effective_artifact_id("plan"))
                    .unwrap(),
                markdown(&run.root, "replan")
            );
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Case {
        AutoPlan,
        FailedSave,
        Restart,
        ForceManual,
        ForceAuto,
    }

    async fn exercise(case: Case) {
        use Case::*;
        let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("default");
        let (_temp, root) = temp_root();
        let mut w = Workspace::new(root.clone());
        if matches!(case, ForceAuto) {
            w.click("plan");
        }
        if matches!(case, ForceAuto) {
            w.click("replan");
        }
        let mode = match case {
            ForceManual => TaskAutomationMode::Manual,
            ForceAuto => TaskAutomationMode::Automatic,
            _ => TaskAutomationMode::Default,
        };
        let run = w.launch(mode);
        w.draft();
        w.advance(&[&run], Some("plan_difficulty")).await;
        if matches!(case, AutoPlan | ForceManual | ForceAuto) {
            w.click("plan");
            w.frame(&run, TaskStatus::Running, "plan");
        }
        if matches!(case, ForceManual | ForceAuto) {
            w.click("replan");
            w.frame(&run, TaskStatus::Running, "plan");
        }
        w.release(&run);
        let explicit = matches!(case, FailedSave | Restart | ForceManual);
        if explicit {
            w.advance(&[&run], None).await;
            let changes: &[&str] = if case == Restart {
                &["plan", "replan"]
            } else {
                &[]
            };
            w.approve(&run, "plan", changes, case == Restart);
        }
        w.advance(&[&run], Some("replan")).await;
        let saved = run.store.read_metadata().unwrap();
        let retry = &saved.step("replan").unwrap().retry_state;
        assert_eq!(
            retry.original_plan,
            Some(saved.latest_step_execution("plan").unwrap().sequence)
        );
        assert_eq!(retry.original_plan_approved, explicit);
        if case == FailedSave {
            let path = tui_config_path(&root);
            crate::tui::config::save_tui_workflow_overrides_config(
                &root,
                &w.app.workflow_overrides,
            )
            .unwrap();
            let before = fs::read(&path).unwrap();
            let target = path.clone();
            let _fault = set_before_persist_fault_hook(move |candidate| {
                if candidate == target.as_std_path() {
                    anyhow::bail!("injected Replan save failure");
                }
                Ok(())
            });
            w.click("replan");
            assert!(
                w.app
                    .config_warning
                    .as_deref()
                    .unwrap()
                    .contains("injected Replan save failure")
            );
            assert_eq!(fs::read(path).unwrap(), before);
        }
        w.frame(&run, TaskStatus::Running, "replan");
        w.release(&run);
        w.advance(&[&run], None).await;
        let revised = matches!(case, AutoPlan | ForceManual);
        if revised {
            let changes: &[&str] = if case == AutoPlan {
                &["replan", "plan"]
            } else {
                &[]
            };
            w.approve(&run, "replan", changes, false);
            w.advance(&[&run], None).await;
        }
        w.finish(&run, explicit, revised, case == ForceAuto);
        if matches!(case, ForceManual | ForceAuto) {
            let expected = if case == ForceManual {
                Automatic
            } else {
                Manual
            };
            for id in ["plan", "replan"] {
                assert_eq!(w.app.live_automation.borrow()[FLOW][id], expected);
            }
        }
    }

    #[tokio::test]
    async fn live_automation_planning_failed_save() {
        exercise(Case::FailedSave).await;
    }

    #[tokio::test]
    async fn live_automation_planning_task_automatic() {
        exercise(Case::ForceAuto).await;
    }
}

#[test]
fn register_queued_task_reattaches_open_task_tabs_without_stealing_focus() {
    let (_temp, root) = temp_root();
    let first = queued_recent_task(&root, "first_workflow", OffsetDateTime::UNIX_EPOCH);
    write_resume_manifest(&first);
    let second = queued_recent_task(
        &root,
        "second_workflow",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
    );
    write_resume_manifest(&second);
    let (mut app, tx, _) = test_app_with_channels(root);
    app.set_display_unavailable(true);
    app.next_pane_id = 2;

    let dashboard_tab = app.push_tab(MainTabKind::Core(MainView::Dashboard));
    let mut background_output = TaskOutputViewState::saved_default();
    background_output.selected = 2;
    background_output.content_scroll = 5;
    background_output.focus = TaskOutputFocus::List;
    background_output
        .expanded_folders
        .insert("exec:1".to_owned());
    let background_tab = app.push_tab(MainTabKind::Task(TaskTab {
        task_id: first.metadata.id,
        output: background_output,
    }));
    let mut foreground_output = TaskOutputViewState::saved_default();
    foreground_output.selected = 4;
    foreground_output.content_scroll = 9;
    foreground_output.focus = TaskOutputFocus::List;
    foreground_output
        .expanded_folders
        .insert("exec:2".to_owned());
    let foreground_tab = app.push_tab(MainTabKind::Task(TaskTab {
        task_id: first.metadata.id,
        output: foreground_output,
    }));
    let mut second_output = TaskOutputViewState::saved_default();
    second_output.selected = 6;
    second_output.content_scroll = 11;
    second_output.expanded_folders.insert("exec:3".to_owned());
    let second_tab = app.push_tab(MainTabKind::Task(TaskTab {
        task_id: second.metadata.id,
        output: second_output,
    }));

    app.set_active_pane_tab(Some(foreground_tab));
    let new_pane_id = app.next_pane_id;
    app.next_pane_id += 1;
    let split = app
        .pane_tree
        .split_pane(
            1,
            PaneAxis::Horizontal,
            new_pane_id,
            PaneSplitSource::MoveActiveTab,
        )
        .expect("split pane");
    assert_eq!(split.tab_id, foreground_tab);
    assert!(
        app.pane_tree
            .set_active_tab_for_pane(1, Some(dashboard_tab))
    );
    app.active_pane_id = 1;
    app.focus_pane = FocusPane::Main;
    app.sync_active_tab_index_from_pane();
    assert_eq!(app.active_pane_tab_id(), Some(dashboard_tab));

    app.restore_queued_tasks(&tx);

    assert_eq!(app.active_pane_id, 1);
    assert_eq!(app.active_pane_tab_id(), Some(dashboard_tab));
    let first_key = app
        .active_task_key_for_task_id(first.metadata.id)
        .expect("first active task");
    let second_key = app
        .active_task_key_for_task_id(second.metadata.id)
        .expect("second active task");
    assert_eq!(app.active_tasks[&first_key].tab_id, Some(foreground_tab));
    assert_eq!(app.active_tasks[&second_key].tab_id, Some(second_tab));

    assert!(matches!(
        &app.tab_by_id(background_tab).unwrap().kind,
        MainTabKind::Task(view) if view.task_id == first.metadata.id && view.output.selected == 2
    ));
    let MainTabKind::ActiveTask(active) = &app.tab_by_id(foreground_tab).unwrap().kind else {
        panic!("preferred active task tab becomes ActiveTask");
    };
    assert_eq!(active.task_key, Some(first_key));
    assert_eq!(active.task_id, Some(first.metadata.id));
    assert_eq!(active.output.selected, 4);
    assert_eq!(active.output.content_scroll, 9);
    assert_eq!(active.output.focus, TaskOutputFocus::List);
    assert!(active.output.expanded_folders.contains("exec:2"));

    let MainTabKind::ActiveTask(active) = &app.tab_by_id(second_tab).unwrap().kind else {
        panic!("background fallback task tab becomes ActiveTask");
    };
    assert_eq!(active.task_key, Some(second_key));
    assert_eq!(active.task_id, Some(second.metadata.id));
    assert_eq!(active.output.selected, 6);
    assert_eq!(active.output.content_scroll, 11);
    assert!(active.output.expanded_folders.contains("exec:3"));
}

#[tokio::test]
async fn resume_started_immediately_preserves_checking_status() {
    use crate::tui::scheduler::ResumeReason;

    let (_temp, root) = temp_root();
    let mut run = queued_recent_task(&root, "test_workflow", OffsetDateTime::UNIX_EPOCH);
    set_recent_task_status(&mut run, TaskStatus::Stopped);
    let task_id = run.metadata.id;
    let (mut app, tx, _) = test_app_with_channels(root);
    app.launch_resume_with_reason(task_id, ResumeReason::Recovery, &tx)
        .unwrap();
    assert_eq!(app.status_message, Some(format!("checking task {task_id}")));
    let key = app
        .active_task_key_for_task_id(task_id)
        .expect("resumed task hydrated");
    assert!(app.active_tasks[&key].has_worker());
}

#[tokio::test]
async fn resume_kept_queued_by_dependencies_sets_queued_resume_status() {
    use crate::tui::scheduler::ResumeReason;

    let (_temp, root) = temp_root();
    let mut blocker = queued_recent_task(&root, "blocker", OffsetDateTime::UNIX_EPOCH);
    let mut resumed = queued_recent_task(
        &root,
        "resumed",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
    );
    resumed.metadata.depends_on = vec![blocker.metadata.id];
    set_recent_task_status(&mut resumed, TaskStatus::Stopped);
    let resumed_id = resumed.metadata.id;
    let (mut app, tx, _) = test_app_with_channels(root);
    set_recent_task_status(&mut blocker, TaskStatus::Running);

    app.launch_resume_with_reason(resumed_id, ResumeReason::Recovery, &tx)
        .unwrap();
    assert_eq!(
        app.status_message,
        Some(format!("queued resume {resumed_id}"))
    );
    let resumed_key = app
        .active_task_key_for_task_id(resumed_id)
        .expect("resumed task hydrated");
    assert!(!app.active_tasks[&resumed_key].has_worker());
    assert!(
        app.active_tasks[&resumed_key]
            .pending_limit_risk_confirmation
            .is_none()
    );
}

#[tokio::test]
async fn resuming_paused_plan_group_requests_immediate_refresh() {
    use crate::artifacts::{GroupPhase, PlanGroup, TaskSubtasks};
    use crate::tui::scheduler::ResumeReason;

    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new(
        crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID,
        root.clone(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Stopped;
    metadata.subtasks = Some(TaskSubtasks {
        workflow: Some(PlanGroup {
            sequence: 1,
            attempt: 1,
            question: None,
            markdown_digest: "digest".to_owned(),
            review_override: None,
            assessment_digest: "assessment".to_owned(),
            outcomes: Vec::new(),
            generation: 1,
            prepared: 0,
            phase: GroupPhase::Executing,
            pause: Some("paused".to_owned()),
            answer_order: None,
            serial_predecessors: Vec::new(),
            results: Vec::new(),
            superseded: Vec::new(),
            retry_input: None,
            integration: None,
            instructions: String::new(),
        }),
        parallel: false,
        children: Vec::new(),
    });
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let task_id = metadata.id;
    let (mut app, tx, _) = test_app_with_channels(root);
    app.runtime_tx = Some(tx.clone());
    assert!(!app.task_dashboard_projection.is_loading());

    app.launch_resume_with_reason(task_id, ResumeReason::Recovery, &tx)
        .unwrap();

    assert_eq!(app.status_message, Some(format!("resuming task {task_id}")));
    let saved = store.read_metadata().unwrap();
    assert_eq!(saved.status, TaskStatus::WaitingForDependencies);
    assert!(saved.plan_group().unwrap().pause.is_none());
    assert!(
        app.task_dashboard_projection.is_loading(),
        "workflow projection refresh starts immediately"
    );
}
