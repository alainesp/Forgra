use super::*;
use crate::artifacts::RequestUsageRecord;
use crate::harness_catalog::{antigravity::OBSERVED_MODELS, parse_antigravity_models};
use crate::tui::task_cost::{PricingPeriod, estimate_interactive_turn_cost};

const NEON: &str = "Gemini Neon";
const ARGON: &str = "Gemini Argon";
const LEGACY_NEON: &str = "Gemini 4 Neon";

#[tokio::test]
async fn dashboard_live_acp_cost_tracks_held_workflow_across_detach_and_final_reply() {
    let (_temp, root) = crate::test_support::temp_git_repo();
    let mut app = test_app(root.clone());
    let _shim = crate::harness_adapters::streaming_acp_shim();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (projection_tx, mut projections) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.launch_start_run(
        "ask".into(),
        WorkflowInput {
            target: root.clone(),
            user_prompt: "Ask about the plan".into(),
            input: None,
            image_attachments: vec![],
        },
        None,
        TaskOptions::with_step_harness_overrides([(
            "ask".into(),
            StepHarnessOverride {
                harness: Some(HarnessKind::Antigravity),
                ..Default::default()
            },
        )]),
        &tx,
        &logs,
    );
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let (&key, active) = app.active_tasks.first_key_value().unwrap();
    let id = active.task_id.unwrap();
    let store = ArtifactStore::open(&root, id).unwrap();
    let mut prices = Vec::new();
    tokio::time::timeout(Duration::from_secs(90), async {
        // The fake provider waits for a reply both immediately after submission
        // and after a 32,000-character chunk without a newline or usage event.
        while app.active_tasks.contains_key(&key) {
            let message = rx.recv().await.unwrap();
            if !matches!(
                message,
                TuiMessage::Task(TuiTaskMessage::Event {
                    event: TaskEvent::Harness(
                        crate::harness_adapters::HarnessStreamEvent::UserQuestion { .. }
                    ),
                    ..
                })
            ) {
                app.handle_tui_message(message);
                continue;
            }
            // Sample before dispatching the question, which would otherwise
            // synchronously reload the invocation audit and mask a missed tick.
            app.refresh_active_task_dashboard(&projection_tx);
            let cost = &app.live_step_costs[&id]["ask"];
            let text = cost.text().unwrap();
            prices.push(cost.amount().unwrap());
            assert!(text.starts_with('≈'), "{text}");
            if prices.len() == 1 {
                app.open_active_task_tab();
                app.close_active_pane();
                assert!(app.active_tasks[&key].detached);
                show_dashboard_for_modal(&mut app);
            }
            let frame = render_to_text(&mut app, 160, 34);
            assert!(frame.matches(&text).count() >= 2, "{frame}");
            // Hold publication across another tick as on a slow filesystem.
            let generation = app.task_dashboard_projection.requested_generation();
            app.refresh_active_task_dashboard(&projection_tx);
            app.handle_tui_message(projections.recv().await.unwrap());
            assert_eq!(
                app.task_dashboard_projection.published_generation(),
                generation
            );
            assert_eq!(app.live_step_costs[&id]["ask"].text().unwrap(), text);
            app.handle_tui_message(message);
            app.refresh_chart_cache();
            let active = app.active_tasks.get_mut(&key).unwrap();
            let question = active.pending_live_question.take().unwrap();
            let sender = active.live_answer_sender.clone().unwrap();
            assert_eq!(
                app.charts
                    .cached_aggregation()
                    .unwrap()
                    .totals
                    .known_cost_usd,
                0.0
            );
            let now = OffsetDateTime::now_utc();
            let observation = LimitWindowObservation {
                kind: LimitWindowKind::FiveHour,
                used_percent: 10.0,
                resets_at_epoch_secs: None,
                observed_at: now,
            };
            assert_eq!(
                observation.spend(
                    &limit_task_metadata(&app.recent_tasks, []),
                    &app.interactive_sessions,
                    HarnessKind::Antigravity,
                    now,
                    PricingPeriod::Verified,
                ),
                0.0
            );
            let audit = store.read_harness_invocations("ask").unwrap();
            assert!(audit[0].request_usage.is_empty());
            assert!(audit[0].usage.is_empty());
            let mut answer =
                crate::user_questions::user_question_answer_payload(0, &question.options[0], None);
            answer["acpRequest"] =
                json!(crate::acp::question_request_token(&question.question).unwrap());
            sender
                .send(HarnessLiveAnswer {
                    selected_index: 0,
                    selected_indices: Vec::new(),
                    answer,
                    notes: None,
                })
                .unwrap();
        }
    })
    .await
    .unwrap();
    assert_eq!(prices.len(), 2, "{:?}", app.error_message);
    assert!((prices[1] - prices[0] - 0.06).abs() < 1e-9, "{prices:?}");
    assert!(app.live_acp_usage.snapshots().is_empty());
    assert!(app.live_step_costs.is_empty());
    let metadata = store.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::Completed);
    let step = metadata.step("ask").unwrap();
    assert_eq!(step.usage.context_window_compactions, 1);
    let transcript = fs::read_to_string(store.step_transcript_path("ask")).unwrap();
    let events = crate::artifacts::decode_transcript_events(&transcript)
        .unwrap()
        .unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|event| event.body() == "Context compacted\n")
            .count(),
        1
    );
    assert_eq!(step.usage.tokens_read, 0);
    assert_eq!(step.usage.tokens_written, 0);
    assert!(crate::tui::task_cost::estimate_step_cost_text(step).is_none());
    app.completion_result_dialogs.clear();
    let frame = render_to_text(&mut app, 160, 34);
    assert!(frame.contains("$--") && !frame.contains('≈'), "{frame}");
}

#[test]
fn dashboard_live_acp_replaces_only_matching_git_invocations_and_sums_children() {
    use crate::acp::live_usage::{InvocationKey, LiveSegment};
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (parent, mut first, mut second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Running,
        TaskStatus::Running,
    );
    let live = app.live_acp_usage.clone();
    let register = |task: &RecentTask, step: &str, invocation, input_chars| {
        let key = InvocationKey {
            task: task.metadata.id,
            step: step.into(),
            execution: task.metadata.latest_step_execution(step).unwrap().sequence,
            invocation,
        };
        let entry = live.register(key.clone(), None);
        entry.handle.lock().prompts.insert(
            1,
            vec![LiveSegment {
                model: Some(NEON.into()),
                input_chars,
                ..Default::default()
            }],
        );
        (key, entry)
    };
    let audit = |index, status, tokens_read| {
        let mut audit = dashboard_harness_invocation_audit(
            "git_commit_message",
            index,
            status,
            NEON,
            StepUsageMetrics {
                tokens_read,
                ..Default::default()
            },
        );
        audit.harness = HarnessKind::Antigravity;
        audit.actual = None;
        audit
    };
    for (task, step, audits) in [
        (&mut first, "done", vec![]),
        (
            &mut second,
            "current",
            vec![
                audit(1, HarnessInvocationStatus::Failed, 40_000),
                audit(2, HarnessInvocationStatus::Running, 20_000),
                audit(3, HarnessInvocationStatus::Running, 10_000),
            ],
        ),
    ] {
        task.metadata.steps[0].harness = None;
        record_test_step_executions(&mut task.metadata);
        let store = ArtifactStore::open(&root, task.metadata.id).unwrap();
        store.replace_metadata(&task.metadata).unwrap();
        store.write_prompt(step, "commit message").unwrap();
        if !audits.is_empty() {
            store.write_harness_invocations(step, &audits).unwrap();
        }
    }
    // StepStarted has published the first execution, but the first child's
    // invocation audit is still absent from the dashboard projection.
    app.refresh_tasks();
    ArtifactStore::open(&root, first.metadata.id)
        .unwrap()
        .write_harness_invocations("done", &[audit(1, HarnessInvocationStatus::Running, 0)])
        .unwrap();
    let (_, _first) = register(&first, "done", 1, 160_000);
    let (key, current) = register(&second, "current", 2, 320_000);
    let (_, _old) = register(&second, "current", 1, 4_000_000);
    app.refresh_live_costs();
    // The first child costs $0.12. The second includes a failed $0.12,
    // a replacement $0.24 and an independent reported $0.03.
    let frame = render_to_text(&mut app, 160, 32);
    assert!(frame.contains("≈$0.51"), "{frame}");
    app.refresh_tasks();
    let frame = render_to_text(&mut app, 160, 32);
    assert!(frame.contains("≈$0.51"), "{frame}");
    assert_eq!(
        app.live_step_costs[&key.task]["current"].text().unwrap(),
        "≈$0.39"
    );
    let selection = TaskCardSelection::Recent(parent.metadata.id);
    let rows = app
        .dashboard_subtask_details(selection, OffsetDateTime::now_utc())
        .unwrap()
        .rows;
    assert_eq!(rows[0].cost, "≈$0.12");
    assert_eq!(rows[1].cost, "≈$0.39");
    let stale = app.live_acp_usage.register(
        InvocationKey {
            execution: key.execution + 1,
            ..key.clone()
        },
        None,
    );
    stale.handle.lock().prompts = current.handle.lock().prompts.clone();
    let retry = app.live_acp_usage.register(key.clone(), None);
    retry.handle.lock().prompts = current.handle.lock().prompts.clone();
    retry.handle.lock().prompts.get_mut(&1).unwrap()[0].input_chars = 160_000;
    current.handle.lock().prompts.clear();
    drop(current);
    app.refresh_live_costs();
    let frame = render_to_text(&mut app, 160, 32);
    assert!(frame.contains("≈$0.39"), "{frame}");
    let rows = app
        .dashboard_subtask_details(selection, OffsetDateTime::now_utc())
        .unwrap()
        .rows;
    assert_eq!(rows[1].cost, "≈$0.27");
    let details = render_first_step_folder(&mut app, key.task);
    assert!(details.contains("Attempt cost: ≈$0.27"), "{details}");
    assert!(!details.contains("one token per four"), "{details}");
    drop(retry);
    app.refresh_live_costs();
    assert!(!app.live_step_costs.contains_key(&key.task));
    assert!((app.dashboard_task_projections[&key.task].cost.known_usd - 0.21).abs() < 1e-9);
}

fn open_question_chat(app: &mut TuiApp, root: &Utf8Path) -> u64 {
    clear_startup_tab(app);
    let mut tab = codex_session_stub("Antigravity chat");
    tab.harness = InteractiveHarness::Antigravity;
    tab.cwd = root.to_owned();
    tab.state_dir = root.to_owned();
    tab.markdown_log_path = root.join("chat.md");
    tab.jsonl_log_path = root.join("chat.jsonl");
    app.push_tab(MainTabKind::CodexSession(Box::new(tab)))
}

fn show_chat_question(
    app: &mut TuiApp,
    tab_id: u64,
    mut q: HarnessUserQuestion,
) -> (String, mpsc::UnboundedReceiver<HarnessLiveAnswer>) {
    let token = crate::acp::tag_question_request(&mut q.question);
    let (sender, receiver) = mpsc::unbounded_channel();
    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: q.restored_indices,
            explain: None,
            question: q.question,
            options: q.options,
            kind: q.kind,
            answer_sender: sender,
        },
    );
    (token, receiver)
}

#[test]
fn acp_plan_decision_scrolls_and_keeps_custom_input_visible_across_questions() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let (sender, mut answers) = mpsc::unbounded_channel();
    let active = app.active_tasks.get_mut(&task_key).unwrap();
    active.task_id = Some(uuid::Uuid::new_v4());
    active.live_answer_sender = Some(sender);
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
    };
    for other_index in [2, 0] {
        let mut question = format!(
            "Which preview?\n\n{}End of analysis",
            "Detailed context\n".repeat(26)
        );
        let token = crate::acp::tag_question_request(&mut question);
        let options = ["Short", "Long", "Other"][2 - other_index..]
            .iter()
            .map(|label| UserQuestionOption {
                label: (*label).into(),
                ..Default::default()
            })
            .collect();
        app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
            task_key,
            event: crate::task_runner::TaskEvent::Harness(
                crate::harness_adapters::HarnessStreamEvent::UserQuestion {
                    step_id: "plan".into(),
                    batch: HarnessUserQuestion {
                        explain: None,
                        question,
                        options,
                        kind: HarnessQuestionKind::AcpQuestion {
                            other_index: Some(other_index),
                            multi: false,
                        },
                        restored_indices: Vec::new(),
                    }
                    .into(),
                },
            ),
        }));
        show_dashboard_for_modal(&mut app);
        let text = render_to_text(&mut app, 80, 20);
        assert!(
            text.contains("Which preview?") && text.contains("PgUp/PgDn"),
            "{text}"
        );
        assert!(!text.contains(&token));
        for _ in 0..5 {
            key(&mut app, KeyCode::PageDown);
        }
        assert!(render_to_text(&mut app, 80, 20).contains("End of analysis"));
        if other_index > 0 {
            key(&mut app, KeyCode::Char('3'));
            assert!(render_to_text(&mut app, 80, 20).contains("Your answer"));
        } else {
            let text = render_to_text(&mut app, 80, 20);
            assert!(
                text.contains("Type an answer and press Enter to submit."),
                "{text}"
            );
            assert!(!text.contains("Your answer"), "{text}");
        }
        key(&mut app, KeyCode::Enter);
        assert!(answers.try_recv().is_err());
        app.handle_user_question_paste("custom");
        key(&mut app, KeyCode::Enter);
        let answer = answers.try_recv().unwrap();
        assert_eq!(answer.answer["acpRequest"], token);
        assert_eq!(answer.notes.as_deref(), Some("custom"));
    }
}

#[tokio::test]
async fn acp_question_shows_each_recorded_label_in_full_before_selection() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let tab_id = open_question_chat(&mut app, &root);
    let request = serde_json::from_str(
        include_str!("../../../tests/fixtures/antigravity-plan-questions.jsonl")
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    let dialog = crate::acp::AcpDialog::new(&request, &HarnessOptions::default(), false, &root)
        .unwrap()
        .unwrap();
    let choices = request["params"]["requestedSchema"]["properties"]["q1"]["oneOf"]
        .as_array()
        .unwrap();
    let result = dialog
        .interact(|q| {
            let (_, mut receiver) = show_chat_question(&mut app, tab_id, q);
            for width in [80, 135] {
                let buffer = render_to_buffer(&mut app, width, 32);
                for (i, choice) in choices.iter().enumerate() {
                    let hit = &app.layout.user_question_option_hits[i];
                    assert_eq!(hit.option_index, i);
                    assert!(hit.area.height > 1);
                    let rendered = buffer_area_text(&buffer, hit.area);
                    let label = rendered.split_whitespace().collect::<Vec<_>>().join(" ");
                    assert!(
                        label.ends_with(choice["title"].as_str().unwrap()),
                        "{label}"
                    );
                }
            }
            let row = app.layout.user_question_option_hits[1].area;
            app.handle_mouse_event_with_channels(
                mouse(
                    MouseEventKind::Down(MouseButton::Left),
                    row.x,
                    row.bottom() - 1,
                ),
                &app_tx,
                &log_tx,
            )
            .unwrap();
            assert!(receiver.try_recv().is_err());
            let deadline = app
                .pending_user_question_submission_deadline()
                .expect("delayed ACP question answer");
            let held = render_to_text(&mut app, 100, 24);
            assert!(held.contains("> 2."), "{held}");
            app.service_pending_user_question_submission(deadline, &app_tx, &log_tx)
                .unwrap();
            std::future::ready(Ok(receiver.try_recv().unwrap()))
        })
        .await
        .unwrap();
    assert!(matches!(result, crate::acp::DialogAnswer::Reply(reply)
        if reply == json!({"action":"accept","content":{"q1":"2"}})));
}

#[tokio::test]
async fn acp_question_batch_keeps_blank_other_in_the_same_dialog() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let tab_id = open_question_chat(&mut app, &root);
    let dialog = crate::acp::AcpDialog::new(
        &json!({"id": 1, "method":"elicitation/create", "params":{"requestedSchema":{
            "type":"object", "properties":{
                "q1":{"title":"Which preset?", "type":"integer","enum":[27],"enumNames":["Other"]},
                "q1_other":{"title":"Other","type":"string"},
                "q2":{"title":"Which name?", "type":"string","enum":["default"]},
                "q2_other":{"title":"Other","type":"string"}
            }
        }}}),
        &HarnessOptions::default(),
        false,
        &root,
    )
    .unwrap()
    .unwrap();
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
    };
    let mut prompts = Vec::new();
    let result = dialog
        .interact(|q| {
            prompts.push(q.question.clone());
            let (token, mut receiver) = show_chat_question(&mut app, tab_id, q);
            let rendered = render_to_text(&mut app, 100, 24);
            assert!(rendered.contains(prompts.last().unwrap()));
            assert!(!rendered.contains(&token));
            key(&mut app, KeyCode::Char('2'));
            key(&mut app, KeyCode::Char(' '));
            key(&mut app, KeyCode::Enter);
            assert!(receiver.try_recv().is_err());
            assert_eq!(
                app.pending_user_question_dialog()
                    .unwrap()
                    .acp_request_token(),
                Some(token.as_str())
            );
            assert!(render_to_text(&mut app, 100, 24).contains("Your answer"));
            match prompts.len() {
                1 => key(&mut app, KeyCode::Up), // Switch back to the provider's listed “Other”.
                2 => app.handle_user_question_paste("new name"),
                _ => panic!("unexpected follow-up dialog"),
            }
            key(&mut app, KeyCode::Enter);
            std::future::ready(Ok(receiver.try_recv().unwrap()))
        })
        .await
        .unwrap();
    assert_eq!(prompts, ["Which preset?", "Which name?"]);
    assert!(matches!(result, crate::acp::DialogAnswer::Reply(reply)
        if reply == json!({"action":"accept","content":{"q1":27,"q2_other":"new name"}})));
}

#[derive(Clone, Copy, Debug)]
enum Picker {
    Role,
    Step,
    Composer,
}

impl Picker {
    fn choose(self, app: &mut TuiApp, model: bool, index: usize) {
        self.commit(app, model, "", Some(index));
    }

    fn commit(self, app: &mut TuiApp, model: bool, value: &str, selected: Option<usize>) {
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        if matches!(self, Self::Role) {
            app.settings.popover = Some(if model {
                SettingsPopover::Model {
                    value: value.into(),
                    selected_entry: selected,
                }
            } else {
                SettingsPopover::Effort {
                    value: value.into(),
                    selected_entry: selected,
                }
            });
            app.handle_settings_popover_key(enter);
            return;
        }
        app.composer.popover = Some(match (self, model) {
            (Self::Step, true) => ComposerPopover::WorkflowModel {
                step_id: "ask".into(),
                value: value.into(),
                selected_entry: selected,
            },
            (Self::Step, false) => ComposerPopover::WorkflowEffort {
                step_id: "ask".into(),
                value: value.into(),
                selected_entry: selected,
            },
            (_, true) => ComposerPopover::Model {
                value: value.into(),
                open_effort_after_selection: false,
                selected_preset: selected,
            },
            (_, false) => ComposerPopover::Effort {
                value: value.into(),
                selected_entry: selected,
            },
        });
        app.handle_composer_popover_key(enter);
    }

    fn options(self, app: &TuiApp) -> HarnessOptions {
        match self {
            Self::Role => app
                .effective_role_profile(app.selected_settings_role())
                .harness_options(),
            Self::Step => {
                let graph = app.workflow_graph_for_id("ask").unwrap();
                let step = graph.step("ask").unwrap();
                let configured = app
                    .workflow_preview_profiles("ask")
                    .launch_profile(step)
                    .harness_options();
                let (_, launched) = crate::task_runner::resolved_step_harness_options(
                    step,
                    step.harness_role,
                    &app.workflow_options("ask"),
                    &app.forgra_config,
                    &app.model_catalog,
                );
                assert_eq!(configured, launched);
                launched
            }
            Self::Composer => app.interactive_harness_options(
                InteractiveHarness::Antigravity,
                InteractivePreset::Default,
            ),
        }
    }
}

#[test]
fn antigravity_model_switches_across_role_step_and_composer_pickers() {
    for picker in [Picker::Role, Picker::Step, Picker::Composer] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root);
        app.model_catalog.harnesses.insert(
            HarnessKind::Antigravity,
            parse_antigravity_models(OBSERVED_MODELS).unwrap(),
        );
        match picker {
            Picker::Role => {
                let role = app.selected_settings_role();
                let mut profile = app.effective_role_profile(role);
                profile.harness = HarnessKind::Antigravity;
                profile.model = None;
                profile.effort = None;
                app.set_role_profile(role, profile);
            }
            Picker::Step => {
                app.composer.workflow_id = "ask".into();
                app.update_workflow_node_override("ask", "ask", |o| {
                    o.harness = Some(HarnessKind::Antigravity)
                });
            }
            Picker::Composer => {
                app.composer.mode = ComposerMode::Interactive;
                app.composer.interactive_harness = InteractiveHarness::Antigravity;
            }
        }
        for (model, index, expected_name, expected_effort) in [
            (true, 1, NEON, None),
            (false, 1, NEON, Some("Low")),
            (true, 2, "Gemini Carbon", Some("Low")),
            (true, 5, ARGON, Some("Low")),
            (true, 1, NEON, Some("Low")),
            (false, 4, NEON, Some("XHigh")),
            (true, 5, ARGON, Some("High")),
            (true, 7, "Orchestrator (Argon)", None),
        ] {
            picker.choose(&mut app, model, index);
            let options = picker.options(&app);
            assert_eq!(options.model.as_deref(), Some(expected_name), "{picker:?}");
            assert_eq!(options.effort.as_deref(), expected_effort, "{picker:?}");
        }
        picker.choose(&mut app, true, 1);
        picker.choose(&mut app, false, 1);
        picker.commit(&mut app, true, "gemini-4-argon", None);
        let options = picker.options(&app);
        assert_eq!(options.model.as_deref(), Some(ARGON), "{picker:?}");
        assert_eq!(options.effort.as_deref(), Some("Low"), "{picker:?}");
    }
}

#[test]
fn antigravity_reopens_legacy_role_step_and_composer_selections() {
    let (_temp, root) = temp_root();
    let saved = "gemini-4-neon-xhigh\tGemini 4 Neon";
    let profile = json!({"harness":"agy", "model":saved});
    write_forgra_config(
        &root,
        &json!({"roles":{"git":"git"}, "harness_profiles":{"git":profile}}).to_string(),
    );
    write_tui_config(&root, &json!({
        "composer":{"mode":"interactive","interactive_harness":"agy","targets":{"agy":{"model":saved}}},
        "workflow_overrides":{"ask":{"ask":{"harness":"agy","model":saved,"effort":"Low"}}}
    }).to_string());
    let mut app = test_app(root);
    app.settings.selection = SettingsSelection::Role(0);
    for (picker, effort) in [
        (Picker::Role, "XHigh"),
        (Picker::Step, "Low"),
        (Picker::Composer, "XHigh"),
    ] {
        let options = picker.options(&app);
        assert_eq!(options.model.as_deref(), Some(NEON), "{picker:?}");
        assert_eq!(options.effort.as_deref(), Some(effort), "{picker:?}");
    }
    app.composer.mode = ComposerMode::Workflow;
    app.composer.workflow_id = "ask".into();
    app.model_catalog.harnesses.insert(
        HarnessKind::Antigravity,
        parse_antigravity_models("Other model (High)").unwrap(),
    );
    render_to_text(&mut app, 260, 30);
    let hit = composer_workflow_field_hit(&app, "ask", ComposerWorkflowField::Model);
    app.handle_composer_mouse_down(hit.area.x, hit.area.y);
    assert!(matches!(
        &app.composer.popover,
        Some(ComposerPopover::WorkflowModel { value, selected_entry: Some(_), .. }) if value == LEGACY_NEON
    ));
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let saved = app.workflow_node_override("ask", "ask").unwrap();
    assert_eq!(saved.model.as_deref(), Some(LEGACY_NEON));
    assert_eq!(saved.effort.as_deref(), Some("Low"));
}

fn check_effort_picker(app: &mut TuiApp, efforts: &[&str], selected: Option<usize>) {
    app.composer.focus = ComposerFocus::Effort;
    app.handle_composer_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &mpsc::unbounded_channel().0,
        &mpsc::unbounded_channel().0,
    )
    .unwrap();
    assert!(
        matches!(&app.composer.popover, Some(ComposerPopover::Effort { selected_entry, .. }) if *selected_entry == selected)
    );
    let text = render_to_text(app, 140, 32);
    let hits = app
        .layout
        .popover_hits
        .iter()
        .filter(|hit| matches!(hit.kind, PopoverHitKind::ComposerEffortEntry(_)));
    assert_eq!(hits.count(), efforts.len());
    for effort in efforts {
        assert!(text.contains(effort), "missing {effort}");
    }
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
}

#[test]
fn antigravity_composer_offers_efforts_for_the_preset_role_model() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        &json!({
            "roles": {"plan":"agy"}, "harness_profiles": {"agy":{"harness":"agy","model":NEON}}
        })
        .to_string(),
    );
    let mut app = test_app(root);
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Antigravity;
    app.composer.interactive_preset = InteractivePreset::Plan;
    // A cache from before Neon was advertised can still be present at startup.
    app.model_catalog.harnesses.insert(
        HarnessKind::Antigravity,
        parse_antigravity_models("Other model (High)").unwrap(),
    );
    check_effort_picker(
        &mut app,
        &["Automatic", "Low", "Medium", "High", "XHigh"],
        Some(0),
    );
    Picker::Composer.choose(&mut app, false, 4);
    let options =
        app.interactive_harness_options(InteractiveHarness::Antigravity, InteractivePreset::Plan);
    assert_eq!(options.model.as_deref(), Some(NEON));
    assert_eq!(options.effort.as_deref(), Some("XHigh"));
}

fn antigravity_model_chat(root: Utf8PathBuf) -> CodexSessionTab {
    let mut chat = codex_session_stub("AGY");
    chat.harness = InteractiveHarness::Antigravity;
    chat.acp_settings = Some(crate::acp::Session {
        provider: Some(HarnessKind::Antigravity),
        completed_compaction_ids: Default::default(),
        last_session_usd: None,
        opencode_context: None,
        cwd: root,
        session_id: "s".into(),
        config: json!([
            {"id":"model", "currentValue":"gemini-4-neon", "options":[
                {"name":NEON, "value":"gemini-4-neon"}, {"name":ARGON,"value":"gemini-4-argon"},
                {"name":"Orchestrator (Neon)", "value":"gemini-pro-orchestrator-neon"}]},
            {"id":"thought_level","currentValue":"xhigh","options":[{"name":"Low","value":"low"},
                {"name":"Medium","value":"medium"},{"name":"High","value":"high"},{"name":"Extra","value":"xhigh"}]}
        ]),
        commands: Default::default(),
        images: None,
        copilot: None,
        writable_agent: None,
    });
    chat
}

#[test]
fn chat_model_antigravity_clicks_use_pending_model_and_leave_turns_alone() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    let mut chat = antigravity_model_chat(root.clone());
    chat.acp_settings.as_mut().unwrap().commands = json!([{"name":"model"}, {"name":"effort"}]);
    chat.acp_settings_live = true;
    let mut turn = codex_launch_options("existing");
    turn.harness_options.model = Some(NEON.into());
    chat.active_options = Some(turn.clone());
    chat.queued_turns.push_back(turn);
    app.push_tab(MainTabKind::CodexSession(Box::new(chat)));
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Antigravity;
    app.composer.focus = ComposerFocus::Prompt;
    app.focus_pane = FocusPane::Composer;
    let click = |app: &mut TuiApp, kind: fn(&PopoverHitKind) -> bool| {
        render_to_text(app, 160, 42);
        let hit = popover_hit(app, kind);
        app.handle_mouse_event_with_channels(
            mouse(
                MouseEventKind::Down(MouseButton::Left),
                hit.area.x,
                hit.area.y,
            ),
            &tx,
            &logs,
        )
        .unwrap();
    };
    app.composer.set_prompt("/model".into());
    app.refresh_slash_completion(false);
    assert_eq!(app.composer_slash_command_matches().len(), 1);
    click(&mut app, |k| {
        matches!(k, PopoverHitKind::ComposerSlashCommand(0))
    });
    click(&mut app, |k| {
        matches!(k, PopoverHitKind::ComposerModelPreset(2))
    });
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::Effort {
            selected_entry: Some(3),
            ..
        })
    ));
    click(&mut app, |k| {
        matches!(k, PopoverHitKind::ComposerEffortEntry(2))
    });
    app.cached_skill_names = vec!["effort".into()];
    app.composer.set_prompt("/effort".into());
    app.refresh_slash_completion(false);
    assert_eq!(app.composer_slash_command_matches().len(), 1);
    click(&mut app, |k| {
        matches!(k, PopoverHitKind::ComposerSlashCommand(0))
    });
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::Effort {
            selected_entry: Some(2),
            ..
        })
    ));
    click(&mut app, |k| {
        matches!(k, PopoverHitKind::ComposerEffortEntry(2))
    });
    let mut reopened = test_app(root);
    reopened.open_chat_draft(InteractiveHarness::Antigravity, InteractivePreset::Plan, 0);
    let target = reopened.composer.active_target_config();
    assert_eq!(target.model.as_deref(), Some(ARGON));
    assert_eq!(target.effort.as_deref(), Some("Medium"));
    app.composer.set_prompt("/model".into());
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.handle_key(enter, &tx, &logs).unwrap();
    app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    app.handle_key(enter, &tx, &logs).unwrap();
    assert!(app.composer.popover.is_none());
    assert_eq!(app.composer.active_target_config().effort, None);
    app.composer.set_prompt("/effort".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::Effort {
            selected_entry: Some(0),
            ..
        })
    ));
    assert!(app.composer.prompt_history.is_empty());
    let chat = app.focused_chat().unwrap();
    assert_eq!(chat.queued_turns.len(), 1);
    for turn in [&chat.queued_turns[0], chat.active_options.as_ref().unwrap()] {
        assert_eq!(turn.harness_options.model.as_deref(), Some(NEON));
        assert_eq!(turn.harness_options.effort, None);
    }
}

#[test]
fn antigravity_open_chat_switches_using_the_pending_models_efforts() {
    let (_temp, root) = temp_root();
    write_tui_config(&root, &json!({
        "composer":{"mode":"interactive","interactive_harness":"agy","targets":{"agy":{"effort":"low"}}}
    }).to_string());
    let mut app = test_app(root.clone());
    // The cache predates discovery of Argon. ACP only lists the current model's levels.
    app.model_catalog.harnesses.insert(
        HarnessKind::Antigravity,
        parse_antigravity_models("Other model (High)").unwrap(),
    );
    let chat = antigravity_model_chat(root);
    app.push_tab(MainTabKind::CodexSession(Box::new(chat)));
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Antigravity;
    app.fresh_catalogs.push(HarnessKind::Antigravity);
    let mut report = onboarding_harness_report(true, true);
    let capability = report
        .harnesses
        .iter_mut()
        .find(|h| h.name == "antigravity")
        .unwrap();
    capability.available = false;
    app.doctor_report = Some(report);
    app.agy_limits
        .finish(Err(format!("trust required {}", "detail".repeat(20))), 0);
    app.sync_provider_readiness();
    let cached = app.composer_model_entries();
    assert!(
        cached
            .iter()
            .any(|e| e.label.contains("cached, trust") && e.label.ends_with("Neon"))
    );
    app.fresh_catalogs.clear();
    app.focused_acp_session_mut().unwrap().acp_settings_live = true;
    assert!(
        app.composer_model_entries()
            .iter()
            .any(|e| e.label.starts_with("(trust)") && e.label.ends_with("Argon"))
    );
    assert!(render_to_text(&mut app, 160, 30).contains("Neon / XHigh"));
    check_effort_picker(
        &mut app,
        &["Automatic", "Low", "Medium", "High", "XHigh"],
        Some(4),
    );
    Picker::Composer.choose(&mut app, true, 2);
    let options = &app.focused_acp_session().unwrap().acp_edits;
    assert_eq!(options.model.as_deref(), Some(ARGON));
    assert_eq!(options.effort.as_deref(), Some("High"));
    check_effort_picker(&mut app, &["Automatic", "Low", "Medium", "High"], Some(3));
    Picker::Composer.choose(&mut app, false, 2);
    assert_eq!(
        app.focused_acp_session()
            .unwrap()
            .acp_edits
            .effort
            .as_deref(),
        Some("Medium")
    );
    Picker::Composer.choose(&mut app, true, 3);
    assert_eq!(app.focused_acp_session().unwrap().acp_edits.effort, None);
}

#[test]
fn saved_task_antigravity_aliases_are_not_rewritten_by_loading_and_selection() {
    let (_temp, root) = temp_root();
    let (id, _) = write_completed_ask_task(&root, "ask", "Original", "Answer");
    let store = ArtifactStore::open(&root, id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    let mut audit = dashboard_harness_invocation_audit(
        "ask",
        1,
        HarnessInvocationStatus::Completed,
        "Gemini 4 Neon (High)",
        StepUsageMetrics::default(),
    );
    audit.harness = HarnessKind::Antigravity;
    audit.requested_model = Some("Gemini 4 Neon".into());
    metadata.steps[0].harness = Some(HarnessKind::Antigravity);
    metadata.steps[0].latest_harness_invocation = Some(StepHarnessInvocationSummary::from(&audit));
    store.replace_metadata(&metadata).unwrap();
    let path = task_metadata_path(&task_root(&root, id));
    let before = fs::read(&path).unwrap();

    let mut app = test_app(root);
    app.refresh_tasks();
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Antigravity;
    Picker::Composer.choose(&mut app, true, 1);
    let options = app
        .interactive_harness_options(InteractiveHarness::Antigravity, InteractivePreset::Default);
    assert_eq!(options.model.as_deref(), Some(NEON));
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(String::from_utf8(before).unwrap().contains("Gemini 4 Neon"));
}

#[test]
fn acp_stop_persists_final_usage_before_releasing_the_turn() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let tab_id = open_question_chat(&mut app, &root);
    let dir = forgra_root(&root).join(crate::tui::codex_session::CODEX_SESSION_LOG_DIR);
    fs::create_dir_all(&dir).unwrap();
    let transcript = dir.join("chat.md");
    let notice = TranscriptEvent::context_compaction().with_item_id(Some("acp:one".into()));
    fs::write(&transcript, encoded_transcript(&notice)).unwrap();
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Antigravity,
        "Cost on cancellation".into(),
        root.clone(),
        Some(transcript),
        vec![dir.join("chat.jsonl")],
        vec![],
        tab_id,
    );
    record.acp = Some(true);
    let index = record.push_running_turn(None, None);
    let tab = app.codex_session_tab_mut_by_id(tab_id).unwrap();
    tab.session_id = record.id;
    tab.active_turn_index = Some(index);
    app.interactive_sessions = vec![record];
    app.stop_codex_session_turn(tab_id);
    app.close_tab_by_id(tab_id);
    assert!(app.pane_tree.pane_for_tab(tab_id).is_none());
    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UsageUpdated {
            persisted: None,
            usage: crate::artifacts::StepUsageMetrics {
                context_window_compactions: 1,
                ..Default::default()
            },
            request_usage: vec![RequestUsageRecord {
                provider: Some("antigravity".into()),
                model: Some("GPT-OSS 120B".into()),
                reported_turn_usd: serde_json::Number::from_f64(0.20),
                ..Default::default()
            }],
        },
    );
    app.handle_codex_session_event(tab_id, CodexSessionEvent::Stopped);
    assert!(
        app.codex_session_tab_mut_by_id(tab_id)
            .unwrap()
            .active_turn_generation
            .is_none()
    );
    let sessions = load_interactive_sessions(&root).unwrap();
    assert_eq!(sessions[0].status, InteractiveSessionStatus::Killed);
    assert_eq!(sessions[0].turns[0].usage.context_window_compactions, 1);
    app.reopen_acp_session(&sessions[0]).unwrap();
    let reopened = codex_session_tab_ref(&app, app.active_pane_tab_id().unwrap());
    assert!(reopened.semantic_transcript.contains(&notice));
    assert_eq!(
        estimate_interactive_turn_cost(
            &sessions[0],
            &sessions[0].turns[0],
            PricingPeriod::Verified
        )
        .unwrap()
        .text()
        .as_deref(),
        Some("$0.20")
    );
}

#[test]
fn interactive_acp_restores_selections_per_request() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let tab = open_question_chat(&mut app, &root);
    for multi in [true, false] {
        let restored = if multi { vec![0, 1] } else { vec![1] };
        let (_, _rx) = show_chat_question(
            &mut app,
            tab,
            HarnessUserQuestion {
                explain: None,
                question: "Select colors".into(),
                kind: HarnessQuestionKind::AcpOpenCodeQuestion {
                    other_index: None,
                    multi,
                },
                options: ["Red", "Green"]
                    .map(|label| UserQuestionOption {
                        label: label.into(),
                        ..Default::default()
                    })
                    .to_vec(),
                restored_indices: restored.clone(),
            },
        );
        assert_eq!(
            app.pending_user_question_dialog().unwrap().restored_indices,
            restored
        );
        let _ = render_to_text(&mut app, 100, 30);
        let state = app.user_question_state.as_ref().unwrap();
        if multi {
            assert_eq!(state.checked_options.len(), 2);
        } else {
            assert_eq!(state.selected_option, 1);
        }
    }
}
