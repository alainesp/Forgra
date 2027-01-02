use super::*;

#[test]
fn plan_approval_dialog_anchors_and_keeps_controls_visible() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "anchored plan",
        "plan",
        "Continue?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let mut app = test_app(root);
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

    let height = 32;
    let buffer = render_to_buffer(&mut app, 260, height);
    let card = main_hit(
        &app,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == run.metadata.id),
    );
    let body = app.layout.approval_body_hit.as_ref().unwrap();

    if body.dialog_area.y == card.area.bottom() + 2 {
        assert_dashboard_connector_below(&buffer, card.area, "↑│");
    } else {
        // The anchored placement may sit beside the card when that keeps
        // the dialog closer to the terminal center; it must still butt
        // against the card with the two-cell connector gap.
        assert_eq!(body.dialog_area.x, card.area.right() + 2);
        assert!(body.dialog_area.y <= card.area.bottom());
        assert!(card.area.y <= body.dialog_area.bottom());
        let mid_y = card.area.y + card.area.height / 2;
        let connector_y = mid_y.clamp(body.dialog_area.y, body.dialog_area.bottom() - 1);
        assert_eq!(buffer[(card.area.right(), connector_y)].symbol(), "←");
    }
    assert!(body.dialog_area.x.saturating_add(body.dialog_area.width) <= 260);
    assert!(body.dialog_area.y.saturating_add(body.dialog_area.height) <= height);
    for button in &app.layout.approval_button_hits {
        assert!(point_in_rect(
            button.area.x,
            button.area.y,
            body.dialog_area
        ));
    }
}

#[test]
fn plan_approval_shows_classification_disabled_with_fallback_forecast() {
    use crate::artifacts::{ModelSelection, SelectionOrigin};
    use crate::workflows::types::HarnessRole;

    let (_temp, root) = temp_root();
    let mut run = waiting_question_task_with_id(
        &root,
        None,
        "plan_implement_review",
        "approval",
        "Continue?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let selection = |step: &str, role: HarnessRole| ModelSelection {
        step: step.to_owned(),
        role: Some(role),
        plan: Some(1),
        difficulty: None,
        manual: false,
        harness: HarnessKind::Codex,
        model: Some("gpt-6.3-astra".to_owned()),
        effort: Some("high".to_owned()),
        provider_origin: SelectionOrigin::Profile,
        model_origin: SelectionOrigin::Profile,
        effort_origin: SelectionOrigin::Profile,
        fallback: None,
        rework: None,
        disabled: false,
    };
    let store = ArtifactStore::open(&root, run.metadata.id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    let mut options = crate::task_options::TaskOptions::default();
    options.plan_classification_enabled = false;
    metadata.runtime_options = Some(options);
    let execution = metadata
        .step_executions
        .iter_mut()
        .find(|execution| execution.step_id == "plan")
        .expect("plan execution");
    execution.difficulty = None;
    execution.forecast = vec![
        selection("implement", HarnessRole::ImplementXHigh),
        selection("review", HarnessRole::ReviewXHigh),
    ];
    store.replace_metadata(&metadata).unwrap();
    run.metadata = metadata;

    let mut app = test_app(root);
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let buffer = render_to_buffer(&mut app, 200, 48);
    assert!(app.pending_user_question_dialog().is_some());
    assert!(
        app.user_question_state
            .as_ref()
            .expect("question state")
            .plan_reading
            .expanded
    );
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Plan classification disabled."), "{text}");
    assert!(text.contains("9–10 fallback"), "{text}");
}

#[test]
fn plan_approval_dialog_mouse_wheel_scrolls_only_over_body() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "approval",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    fs::write(step_artifact_path(&run, "plan"), numbered_plan_lines(80)).unwrap();

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    render_to_text(&mut app, 100, 18);
    let body = app
        .layout
        .approval_body_hit
        .as_ref()
        .expect("approval body hit")
        .body_area;
    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, body.x, body.y));
    render_to_text(&mut app, 100, 18);
    let scrolled = approval_body_scroll(&app);
    assert!(scrolled > 0);

    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, 0, 0));
    render_to_text(&mut app, 100, 18);
    assert_eq!(approval_body_scroll(&app), scrolled);
}

fn scored_assessment(difficulty: u8, reason: &str) -> crate::artifacts::PlanClassification {
    let (arch, impl_c, defect, verify, tier) = match difficulty {
        8 => (3, 2, 1, 1, crate::artifacts::Difficulty::High),
        5 => (1, 1, 1, 1, crate::artifacts::Difficulty::Medium),
        other => panic!("unsupported test difficulty {other}"),
    };
    let classification =
        crate::artifacts::PlanClassification::Scored(crate::artifacts::Assessment {
            breakdown: None,
            difficulty,
            raw_difficulty: difficulty,
            tier,
            architectural_interactions: arch,
            implementation_complexity: impl_c,
            defect_risk: defect,
            verification_difficulty: verify,
            material_risks: Vec::new(),
            reason: reason.to_owned(),
        });
    assert_eq!(classification.tier(), Some(tier));
    classification
}

fn forecast_selection(
    step: &str,
    role: Option<HarnessRole>,
    manual: bool,
    disabled: bool,
) -> crate::artifacts::ModelSelection {
    use crate::artifacts::{ModelSelection, SelectionOrigin};
    ModelSelection {
        step: step.to_owned(),
        role,
        plan: Some(1),
        difficulty: None,
        manual,
        harness: HarnessKind::Codex,
        model: (!disabled).then(|| "gpt-5.3-codex".to_owned()),
        effort: (!disabled).then(|| "high".to_owned()),
        provider_origin: if manual {
            SelectionOrigin::TaskApproval
        } else {
            SelectionOrigin::Profile
        },
        model_origin: if manual {
            SelectionOrigin::TaskApproval
        } else {
            SelectionOrigin::Profile
        },
        effort_origin: if manual {
            SelectionOrigin::TaskApproval
        } else {
            SelectionOrigin::Profile
        },
        fallback: None,
        rework: None,
        disabled,
    }
}

struct RefactorPlanFixtureSpec<'a> {
    minimum: crate::harness_config::RefactorMinimum,
    difficulty: Option<crate::artifacts::PlanClassification>,
    classification_enabled: bool,
    committed_manual_refactor: bool,
    include_refactor_in_plan_forecast: bool,
    plan_markdown: &'a str,
}

fn plan_refactor_fixture(
    root: &Utf8Path,
    spec: RefactorPlanFixtureSpec<'_>,
) -> (
    RecentTask,
    TuiApp,
    mpsc::UnboundedSender<TuiMessage>,
    mpsc::UnboundedSender<crate::task_runner::TaskEvent>,
) {
    let mut run = waiting_question_task_with_id(
        root,
        None,
        crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID,
        "plan",
        "Continue?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    fs::write(step_artifact_path(&run, "plan"), spec.plan_markdown).unwrap();

    let store = ArtifactStore::open(root, run.metadata.id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.set_test_graph(task_title_test_graph(root));
    let mut options = metadata.runtime_options.take().unwrap_or_default();
    options.plan_classification_enabled = spec.classification_enabled;
    options.refactor_minimum = spec.minimum;
    if spec.committed_manual_refactor {
        options = options.with_step_harness_override(
            "refactor".to_owned(),
            crate::task_options::StepHarnessOverride {
                role_selection: Some(crate::task_options::RoleSelection::Manual),
                harness: Some(HarnessKind::Codex),
                model: Some("gpt-5.3-codex".to_owned()),
                effort: Some("medium".to_owned()),
                ..Default::default()
            },
        );
    }
    metadata.runtime_options = Some(options);

    let execution = metadata
        .step_executions
        .iter_mut()
        .find(|execution| execution.step_id == "plan")
        .expect("plan execution");
    execution.difficulty = spec.difficulty;
    let mut forecast = vec![forecast_selection(
        "implement",
        Some(HarnessRole::ImplementHigh),
        false,
        false,
    )];
    if spec.include_refactor_in_plan_forecast {
        forecast.push(forecast_selection(
            "refactor",
            Some(HarnessRole::Refactor),
            spec.committed_manual_refactor,
            false,
        ));
    }
    forecast.push(forecast_selection(
        "review",
        Some(HarnessRole::ReviewHigh),
        false,
        false,
    ));
    execution.forecast = forecast;
    store.replace_metadata(&metadata).unwrap();
    run.metadata = metadata;

    let (mut app, tx, logs) = test_app_with_channels(root.to_path_buf());
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    project_fixture_tasks(&mut app);
    (run, app, tx, logs)
}

fn click_at(app: &mut TuiApp, x: u16, y: u16) {
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
    app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), x, y));
}

fn buffer_lines(buffer: &Buffer) -> Vec<String> {
    (0..buffer.area.height)
        .map(|y| buffer_row_text(buffer, y, 0, buffer.area.width))
        .collect()
}

fn find_in_buffer(buffer: &Buffer, needle: &str) -> Option<(u16, u16)> {
    for y in 0..buffer.area.height {
        let mut line = String::new();
        let mut cols = Vec::new();
        for x in 0..buffer.area.width {
            let symbol = buffer[(x, y)].symbol();
            let start = line.len();
            line.push_str(symbol);
            cols.push((start, x));
        }
        if let Some(byte_index) = line.find(needle)
            && let Some(&(_, col)) = cols.iter().find(|&&(start, _)| start == byte_index)
        {
            return Some((col, y));
        }
    }
    None
}

fn line_containing<'a>(lines: &'a [String], needle: &str) -> &'a str {
    lines
        .iter()
        .find(|line| line.contains(needle))
        .map(String::as_str)
        .unwrap_or_else(|| {
            panic!(
                "expected line containing {needle:?} in:\n{}",
                lines.join("\n")
            )
        })
}

fn assert_cell_modifiers(
    buffer: &Buffer,
    y: u16,
    x: u16,
    len: u16,
    underlined: bool,
    reversed: bool,
    context: &str,
) {
    for col in x..x + len {
        let mods = buffer[(col, y)].modifier;
        assert_eq!(
            mods.contains(Modifier::UNDERLINED),
            underlined,
            "{context}: cell ({col}, {y}) symbol {:?} underlined mismatch",
            buffer[(col, y)].symbol()
        );
        assert_eq!(
            mods.contains(Modifier::REVERSED),
            reversed,
            "{context}: cell ({col}, {y}) symbol {:?} reversed mismatch",
            buffer[(col, y)].symbol()
        );
    }
}

#[test]
fn plan_approval_removes_top_refactor_prose_and_renders_clean_reason_lines() {
    use crate::harness_config::RefactorMinimum;

    // 1. Scored classification renders `Difficulty: 8/10` on its own line with no top Refactor prose.
    {
        let (_temp, root) = temp_root();
        let (_run, mut app, _tx, _logs) = plan_refactor_fixture(
            &root,
            RefactorPlanFixtureSpec {
                minimum: RefactorMinimum::High,
                difficulty: Some(scored_assessment(
                    8,
                    "Touches multiple modules. Requires careful verification.",
                )),
                classification_enabled: true,
                committed_manual_refactor: false,
                include_refactor_in_plan_forecast: true,
                plan_markdown: "## Plan\n- Step 1",
            },
        );
        let _guard = crate::tui::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, 220, 48);
        let text = buffer_to_text(&buffer);
        let lines = buffer_lines(&buffer);

        assert!(!text.contains("F cycles Auto / Force / Skip"), "{text}");
        assert!(!text.contains("Refactor [Auto]"), "{text}");
        assert!(!text.contains("Refactor [Force]"), "{text}");
        assert!(!text.contains("Refactor [Skip]"), "{text}");
        assert!(
            !text.contains("Step: Refactor"),
            "expected horizontal table:\n{text}"
        );
        let rating_line = line_containing(&lines, "Difficulty: 8/10");
        assert!(!rating_line.contains("Refactor"), "{rating_line}");
        assert!(text.contains("Refactor [F: Auto]"), "{text}");
    }

    // 2. Classification disabled renders `Plan classification disabled.` cleanly alongside forecast.
    {
        let (_temp, root) = temp_root();
        let (_run, mut app, _tx, _logs) = plan_refactor_fixture(
            &root,
            RefactorPlanFixtureSpec {
                minimum: RefactorMinimum::High,
                difficulty: None,
                classification_enabled: false,
                committed_manual_refactor: false,
                include_refactor_in_plan_forecast: true,
                plan_markdown: "## Plan\n- Step 1",
            },
        );
        let _guard = crate::tui::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, 220, 48);
        let text = buffer_to_text(&buffer);
        let lines = buffer_lines(&buffer);

        assert!(!text.contains("F cycles Auto / Force / Skip"), "{text}");
        let reason_line = line_containing(&lines, "Plan classification disabled.");
        assert!(!reason_line.contains("Refactor"), "{reason_line}");
        let refactor_line = line_containing(&lines, "Refactor [F: Auto]");
        assert!(refactor_line.contains("7+"), "{refactor_line}");
    }

    // 3. Omitted classification with Refactor configured renders `No difficulty rating required.` cleanly.
    {
        let (_temp, root) = temp_root();
        let (_run, mut app, _tx, _logs) = plan_refactor_fixture(
            &root,
            RefactorPlanFixtureSpec {
                minimum: RefactorMinimum::High,
                difficulty: None,
                classification_enabled: true,
                committed_manual_refactor: false,
                include_refactor_in_plan_forecast: false,
                plan_markdown: "## Plan\n- Step 1",
            },
        );
        let _guard = crate::tui::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, 220, 48);
        let text = buffer_to_text(&buffer);
        let lines = buffer_lines(&buffer);

        assert!(!text.contains("F cycles Auto / Force / Skip"), "{text}");
        let reason_line = line_containing(&lines, "No difficulty rating required.");
        assert!(!reason_line.contains("Refactor"), "{reason_line}");
        let refactor_line = line_containing(&lines, "Refactor [F: Auto]");
        assert!(refactor_line.contains("7+"), "{refactor_line}");
    }
}

#[test]
fn plan_approval_refactor_row_states_and_manual_reset_coexistence() {
    use crate::harness_config::RefactorMinimum;

    // 1. Auto (will run), committed manual override keeps threshold/Forced in Profile,
    //    and in-dialog edit shows `Manual [Reset]` coexisting with `[F: Auto]` / `[F: Force]`.
    {
        let (_temp, root) = temp_root();
        let (_run, mut app, tx, logs) = plan_refactor_fixture(
            &root,
            RefactorPlanFixtureSpec {
                minimum: RefactorMinimum::High,
                difficulty: Some(scored_assessment(
                    8,
                    "Complex plan across modules. Requires staged validation.",
                )),
                classification_enabled: true,
                committed_manual_refactor: true,
                include_refactor_in_plan_forecast: true,
                plan_markdown: "## Plan\n- Step 1",
            },
        );
        let _guard = crate::tui::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, 220, 48);
        let lines = buffer_lines(&buffer);
        let refactor_line = line_containing(&lines, "Refactor [F: Auto]");
        assert!(refactor_line.contains("Codex"), "{refactor_line}");
        assert!(refactor_line.contains("Medium"), "{refactor_line}");
        assert!(refactor_line.contains("7+"), "{refactor_line}");
        assert!(!refactor_line.contains("Manual"), "{refactor_line}");
        assert!(buffer_to_text(&buffer).contains("Original forecast"));

        // Press F -> Force keeps committed manual cells and displays `Forced` (not `Manual [Reset]`).
        app.handle_key(
            KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        let buffer = render_to_buffer(&mut app, 220, 48);
        let lines = buffer_lines(&buffer);
        let refactor_line = line_containing(&lines, "Refactor [F: Force]");
        assert!(refactor_line.contains("Codex"), "{refactor_line}");
        assert!(refactor_line.contains("Forced"), "{refactor_line}");
        assert!(!refactor_line.contains("Manual [Reset]"), "{refactor_line}");

        // Cycle back to Auto (Force -> Skip -> Auto).
        app.handle_key(
            KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        app.handle_key(
            KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        render_to_buffer(&mut app, 220, 48);

        // Edit Refactor's Effort cell in-dialog so `editor.changes` gets a `"refactor"` entry.
        let refactor_row = app
            .user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .editor
            .choices
            .as_ref()
            .unwrap()
            .original
            .iter()
            .position(|s| s.step == "refactor")
            .expect("refactor row");
        let effort_rect = app
            .user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .editor
            .hits
            .iter()
            .find(|(_, control)| *control == (refactor_row, 3))
            .expect("refactor effort hit")
            .0;
        click_at(&mut app, effort_rect.x, effort_rect.y);
        render_to_buffer(&mut app, 220, 48);
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();

        let buffer = render_to_buffer(&mut app, 220, 48);
        let text = buffer_to_text(&buffer);
        let lines = buffer_lines(&buffer);
        assert!(text.contains("Selected models"), "{text}");
        let refactor_line = line_containing(&lines, "Refactor [F: Auto]");
        assert!(refactor_line.contains("Manual [Reset]"), "{refactor_line}");

        // Toggling Auto -> Force preserves the draft edit and keeps `[F: Force]` + `Manual [Reset]`.
        app.handle_key(
            KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        let buffer = render_to_buffer(&mut app, 220, 48);
        let lines = buffer_lines(&buffer);
        let refactor_line = line_containing(&lines, "Refactor [F: Force]");
        assert!(refactor_line.contains("Manual [Reset]"), "{refactor_line}");
        assert!(
            app.user_question_state
                .as_ref()
                .unwrap()
                .plan_reading
                .editor
                .changes
                .iter()
                .any(|c| c.selection.step == "refactor")
        );
    }

    // 2. Auto (will skip, 5/10 with 7+), Force, Skip, and back to Auto.
    {
        let (_temp, root) = temp_root();
        let (_run, mut app, tx, logs) = plan_refactor_fixture(
            &root,
            RefactorPlanFixtureSpec {
                minimum: RefactorMinimum::High,
                difficulty: Some(scored_assessment(
                    5,
                    "Moderate scope. Straightforward unit verification.",
                )),
                classification_enabled: true,
                committed_manual_refactor: false,
                include_refactor_in_plan_forecast: false,
                plan_markdown: "## Plan\n- Step 1",
            },
        );
        let _guard = crate::tui::guarded_fs::forbid_io();

        // Auto (will skip): blank Provider/Model/Effort and `Skipped (7+)`.
        let buffer = render_to_buffer(&mut app, 220, 48);
        let lines = buffer_lines(&buffer);
        let refactor_line = line_containing(&lines, "Refactor [F: Auto]");
        assert!(refactor_line.contains("Skipped (7+)"), "{refactor_line}");
        assert!(!refactor_line.contains("Codex"), "{refactor_line}");

        // Force: active Provider/Model/Effort and `Forced`.
        app.handle_key(
            KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        let buffer = render_to_buffer(&mut app, 220, 48);
        let lines = buffer_lines(&buffer);
        let refactor_line = line_containing(&lines, "Refactor [F: Force]");
        assert!(refactor_line.contains("Forced"), "{refactor_line}");
        assert!(
            refactor_line.contains("Codex")
                || refactor_line.contains("AGY")
                || refactor_line.contains("Claude Code")
                || refactor_line.contains("OpenCode")
                || refactor_line.contains("Copilot")
                || refactor_line.contains("Muse"),
            "{refactor_line}"
        );

        // Skip: blank Provider/Model/Effort and `Skipped` (without threshold).
        app.handle_key(
            KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        let buffer = render_to_buffer(&mut app, 220, 48);
        let lines = buffer_lines(&buffer);
        let refactor_line = line_containing(&lines, "Refactor [F: Skip]");
        assert!(refactor_line.contains("Skipped"), "{refactor_line}");
        assert!(!refactor_line.contains("Skipped (7+)"), "{refactor_line}");
        assert!(!refactor_line.contains("Codex"), "{refactor_line}");
    }

    // 3. Disabled (`RefactorMinimum::Disabled`): non-interactive `Refactor — Disabled`,
    //    does not mutate `choices.original` or persisted `plan.forecast`, ignores `F`.
    {
        let (_temp, root) = temp_root();
        let (run, mut app, tx, logs) = plan_refactor_fixture(
            &root,
            RefactorPlanFixtureSpec {
                minimum: RefactorMinimum::Disabled,
                difficulty: Some(scored_assessment(
                    8,
                    "Complex plan across modules. Requires staged validation.",
                )),
                classification_enabled: true,
                committed_manual_refactor: false,
                include_refactor_in_plan_forecast: false,
                plan_markdown: "## Plan\n- Step 1",
            },
        );
        {
            let _guard = crate::tui::guarded_fs::forbid_io();
            let buffer = render_to_buffer(&mut app, 220, 48);
            let lines = buffer_lines(&buffer);
            let refactor_line = line_containing(&lines, "Refactor — Disabled");
            assert!(!refactor_line.contains("[F:"), "{refactor_line}");
            assert!(!refactor_line.contains("Codex"), "{refactor_line}");
            assert!(!refactor_line.contains("Skipped"), "{refactor_line}");

            let editor = &app
                .user_question_state
                .as_ref()
                .unwrap()
                .plan_reading
                .editor;
            let choices = editor.choices.as_ref().expect("choices");
            assert!(!choices.original.iter().any(|s| s.step == "refactor"));
            assert!(
                editor
                    .hits
                    .iter()
                    .all(|&(_, (row, _))| row < choices.original.len())
            );
            assert!(!editor.active(choices.original.len(), 0));

            app.handle_key(
                KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
                &tx,
                &logs,
            )
            .unwrap();
            let editor = &app
                .user_question_state
                .as_ref()
                .unwrap()
                .plan_reading
                .editor;
            assert_eq!(editor.refactor, None);
        }
        let persisted = ArtifactStore::open(&root, run.metadata.id)
            .unwrap()
            .read_metadata()
            .unwrap();
        let persisted_forecast = &persisted
            .latest_step_execution("plan")
            .expect("plan execution")
            .forecast;
        assert!(!persisted_forecast.iter().any(|s| s.step == "refactor"));
    }

    // 4. Read-only `Forecast::new` maps `Some(HarnessRole::Refactor)` to `"Refactor"`
    //    while preserving `Review — Disabled`.
    {
        let (_temp, root) = temp_root();
        let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "## Plan");
        let exec = &mut run.metadata.step_executions[0];
        exec.forecast = vec![
            forecast_selection("refactor", Some(HarnessRole::Refactor), false, false),
            forecast_selection("review", None, false, true),
        ];
        let forecast = crate::tui::model_execution::Forecast::new(Some(exec));
        assert_eq!(
            forecast.rows(),
            &[
                [
                    "Refactor".to_owned(),
                    "Codex".to_owned(),
                    "Codex 5.3".to_owned(),
                    "High".to_owned(),
                    "Refactor".to_owned(),
                ],
                [
                    "Review — Disabled".to_owned(),
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                ],
            ]
        );
    }
}

#[test]
fn plan_approval_refactor_mouse_keyboard_and_f_shortcut() {
    use crate::harness_config::RefactorMinimum;

    // 1. Mouse clicks on `[F: ...]` toggle while plain `"Refactor "` prefix does not;
    //    only `[F: ...]` gets UNDERLINED (and REVERSED when focused).
    {
        let (_temp, root) = temp_root();
        let (_run, mut app, _tx, _logs) = plan_refactor_fixture(
            &root,
            RefactorPlanFixtureSpec {
                minimum: RefactorMinimum::High,
                difficulty: Some(scored_assessment(
                    8,
                    "Complex plan across modules. Requires staged validation.",
                )),
                classification_enabled: true,
                committed_manual_refactor: false,
                include_refactor_in_plan_forecast: true,
                plan_markdown: "## Plan\n- Step 1",
            },
        );
        let _guard = crate::tui::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, 220, 48);
        let (start_x, row_y) =
            find_in_buffer(&buffer, "Refactor [F: Auto]").expect("Refactor [F: Auto]");
        assert_cell_modifiers(&buffer, row_y, start_x, 9, false, false, "unfocused prefix");
        assert_cell_modifiers(
            &buffer,
            row_y,
            start_x + 9,
            9,
            true,
            false,
            "unfocused badge",
        );

        // Clicking plain `"Refactor "` does not toggle Refactor.
        click_at(&mut app, start_x + 2, row_y);
        assert_eq!(
            app.user_question_state
                .as_ref()
                .unwrap()
                .plan_reading
                .editor
                .refactor,
            None
        );

        // Clicking `[F: Auto]` cycles Auto -> Force -> Skip -> Auto and highlights only the badge.
        click_at(&mut app, start_x + 9, row_y);
        assert_eq!(
            app.user_question_state
                .as_ref()
                .unwrap()
                .plan_reading
                .editor
                .refactor,
            Some(true)
        );
        let buffer = render_to_buffer(&mut app, 220, 48);
        let (start_x, row_y) =
            find_in_buffer(&buffer, "Refactor [F: Force]").expect("Refactor [F: Force]");
        assert_cell_modifiers(&buffer, row_y, start_x, 9, false, false, "focused prefix");
        assert_cell_modifiers(
            &buffer,
            row_y,
            start_x + 9,
            10,
            true,
            true,
            "focused Force badge",
        );

        click_at(&mut app, start_x + 12, row_y);
        assert_eq!(
            app.user_question_state
                .as_ref()
                .unwrap()
                .plan_reading
                .editor
                .refactor,
            Some(false)
        );
        let buffer = render_to_buffer(&mut app, 220, 48);
        let (start_x, row_y) =
            find_in_buffer(&buffer, "Refactor [F: Skip]").expect("Refactor [F: Skip]");
        assert_cell_modifiers(
            &buffer,
            row_y,
            start_x + 9,
            9,
            true,
            true,
            "focused Skip badge",
        );

        click_at(&mut app, start_x + 10, row_y);
        assert_eq!(
            app.user_question_state
                .as_ref()
                .unwrap()
                .plan_reading
                .editor
                .refactor,
            None
        );
    }

    // 2. Tab + Left/Right reaches `(refactor_row, 0)` even when skipped, Enter cycles directly
    //    without opening a picker, and cycling an edited Refactor into Skip clears draft changes
    //    while keeping focus on `(refactor_row, 0)`.
    {
        let (_temp, root) = temp_root();
        let (_run, mut app, tx, logs) = plan_refactor_fixture(
            &root,
            RefactorPlanFixtureSpec {
                minimum: RefactorMinimum::High,
                difficulty: Some(scored_assessment(
                    5,
                    "Moderate plan scope. Straightforward test updates.",
                )),
                classification_enabled: true,
                committed_manual_refactor: false,
                include_refactor_in_plan_forecast: false,
                plan_markdown: "## Plan\n- Step 1",
            },
        );
        let _guard = crate::tui::guarded_fs::forbid_io();
        render_to_buffer(&mut app, 220, 48);

        // Focus `Why this rating?`.
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
        assert!(
            app.user_question_state
                .as_ref()
                .unwrap()
                .plan_reading
                .focus_rating
        );

        // Move with Right until `[F: Auto]` (on skipped Refactor row) receives REVERSED focus.
        let mut reached = false;
        for _ in 0..16 {
            app.handle_key(
                KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
                &tx,
                &logs,
            )
            .unwrap();
            let buffer = render_to_buffer(&mut app, 220, 48);
            let (x, y) = find_in_buffer(&buffer, "[F: Auto]").expect("[F: Auto]");
            if buffer[(x, y)].modifier.contains(Modifier::REVERSED) {
                reached = true;
                break;
            }
        }
        assert!(
            reached,
            "Left/Right should focus [F: Auto] even when skipped"
        );

        // Pressing Enter cycles Auto -> Force directly without opening a picker.
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        assert_eq!(
            app.user_question_state
                .as_ref()
                .unwrap()
                .plan_reading
                .editor
                .refactor,
            Some(true)
        );
        let buffer = render_to_buffer(&mut app, 220, 48);
        assert!(find_in_buffer(&buffer, "Refactor [F: Force]").is_some());
        // Verify no picker is open by confirming Tab switches focus away and back cleanly.
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
        assert!(
            !app.user_question_state
                .as_ref()
                .unwrap()
                .plan_reading
                .focus_rating
        );
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
        assert!(
            app.user_question_state
                .as_ref()
                .unwrap()
                .plan_reading
                .focus_rating
        );

        // Edit Refactor's Effort cell while Forced, then return to `[F: Force]` and cycle into Skip.
        let refactor_row = app
            .user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .editor
            .choices
            .as_ref()
            .unwrap()
            .original
            .iter()
            .position(|s| s.step == "refactor")
            .expect("refactor row");
        let effort_rect = app
            .user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .editor
            .hits
            .iter()
            .find(|(_, control)| *control == (refactor_row, 3))
            .expect("refactor effort hit")
            .0;
        click_at(&mut app, effort_rect.x, effort_rect.y);
        render_to_buffer(&mut app, 220, 48);
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        assert!(
            app.user_question_state
                .as_ref()
                .unwrap()
                .plan_reading
                .editor
                .changes
                .iter()
                .any(|c| c.selection.step == "refactor")
        );

        // Press F to cycle Force -> Skip: clears draft refactor edits and keeps focus on `(refactor_row, 0)`.
        app.handle_key(
            KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        let editor = &app
            .user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .editor;
        assert_eq!(editor.refactor, Some(false));
        assert!(
            !editor
                .changes
                .iter()
                .any(|c| c.selection.step == "refactor")
        );

        let buffer = render_to_buffer(&mut app, 220, 48);
        let (x, y) = find_in_buffer(&buffer, "[F: Skip]").expect("[F: Skip]");
        assert_cell_modifiers(&buffer, y, x, 9, true, true, "focus retained on [F: Skip]");

        // Enter immediately cycles Skip -> Auto without re-navigating.
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        assert_eq!(
            app.user_question_state
                .as_ref()
                .unwrap()
                .plan_reading
                .editor
                .refactor,
            None
        );
    }

    // 3. Pressing `F` while `Why this rating?` is collapsed expands it without stealing
    //    `focus_rating`, scrolls the Refactor row into view on overflow, and manages selections.
    {
        let (_temp, root) = temp_root();
        let long_clause = "coordinating workflow state, markdown layout, interactive pickers, and keyboard navigation across multiple components";
        let long_reason = format!(
            "This change spans several subsystems {long_clause}, {long_clause}, {long_clause}. \
             Careful validation is needed while {long_clause}, {long_clause}, {long_clause}. \
             Regression coverage must exercise both horizontal and stacked layouts without performing disk reads."
        );
        let (_run, mut app, tx, logs) = plan_refactor_fixture(
            &root,
            RefactorPlanFixtureSpec {
                minimum: RefactorMinimum::High,
                difficulty: Some(scored_assessment(8, &long_reason)),
                classification_enabled: true,
                committed_manual_refactor: false,
                include_refactor_in_plan_forecast: true,
                plan_markdown: &numbered_plan_lines(30),
            },
        );
        let _guard = crate::tui::guarded_fs::forbid_io();

        // Confirm rating overflows at height 30 so Refactor starts below the initial viewport.
        let buffer = render_to_buffer(&mut app, 220, 30);
        let hit = app
            .user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .hit
            .as_ref()
            .expect("rating hit");
        assert!(hit.max_scroll > 0, "expected overflowing rating body");
        assert_eq!(hit.scroll, 0);
        assert!(
            find_in_buffer(&buffer, "Refactor [F: Auto]").is_none(),
            "Refactor row should initially sit below the scrolled viewport"
        );

        // Collapse rating with D while keeping focus on the Plan body.
        app.handle_key(
            KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        render_to_buffer(&mut app, 220, 30);
        assert!(
            !app.user_question_state
                .as_ref()
                .unwrap()
                .plan_reading
                .expanded
        );
        assert!(
            !app.user_question_state
                .as_ref()
                .unwrap()
                .plan_reading
                .focus_rating
        );

        // Select all in Plan body before pressing F from collapsed state -> selection cleared on expand.
        app.handle_key(
            KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL),
            &tx,
            &logs,
        )
        .unwrap();
        assert!(app.dialog_body_selection.is_some());

        app.handle_key(
            KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        assert!(app.dialog_body_selection.is_none());
        let reading = &app.user_question_state.as_ref().unwrap().plan_reading;
        assert!(reading.expanded);
        assert!(!reading.focus_rating);
        assert_eq!(reading.editor.refactor, Some(true));

        let buffer = render_to_buffer(&mut app, 220, 30);
        let hit = app
            .user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .hit
            .as_ref()
            .expect("rating hit");
        assert!(hit.scroll > 0, "F should reveal overflowing Refactor row");
        assert!(
            find_in_buffer(&buffer, "Refactor [F: Force]").is_some(),
            "Refactor row should be scrolled into view"
        );

        // While rating is already expanded and unfocused, pressing F preserves Plan-body selection.
        app.handle_key(
            KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL),
            &tx,
            &logs,
        )
        .unwrap();
        assert!(app.dialog_body_selection.is_some());
        app.handle_key(
            KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        assert!(
            app.dialog_body_selection.is_some(),
            "Plan-body selection should stay intact when rating is already expanded and unfocused"
        );

        // While rating is focused, pressing F clears the rating-body selection.
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
        app.handle_key(
            KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL),
            &tx,
            &logs,
        )
        .unwrap();
        assert!(app.dialog_body_selection.is_some());
        app.handle_key(
            KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        assert!(
            app.dialog_body_selection.is_none(),
            "Rating-body selection should clear when F mutates focused rating"
        );
    }
}

#[test]
fn plan_approval_refactor_stacked_narrow_table_click_targets() {
    use crate::harness_config::RefactorMinimum;

    let (_temp, root) = temp_root();
    let (_run, mut app, _tx, _logs) = plan_refactor_fixture(
        &root,
        RefactorPlanFixtureSpec {
            minimum: RefactorMinimum::High,
            difficulty: Some(scored_assessment(
                8,
                "Short rationale sentence. Second concise sentence.",
            )),
            classification_enabled: true,
            committed_manual_refactor: false,
            include_refactor_in_plan_forecast: true,
            plan_markdown: "## Plan\n- Step 1",
        },
    );
    let _guard = crate::tui::guarded_fs::forbid_io();

    // Narrow terminal width forces stacked forecast layout (`Step: Refactor [F: Auto]`).
    let width = 56;
    let height = 56;
    let mut buffer = render_to_buffer(&mut app, width, height);
    let rating_area = app
        .user_question_state
        .as_ref()
        .unwrap()
        .plan_reading
        .hit
        .as_ref()
        .expect("rating hit")
        .dialog_area;
    // Scroll the rating pane down via mouse wheel (without moving focus) until the stacked
    // Refactor row is visible in the viewport.
    for _ in 0..8 {
        if find_in_buffer(&buffer, "Step: Refactor [F: Auto]").is_some() {
            break;
        }
        app.handle_mouse_event(mouse(
            MouseEventKind::ScrollDown,
            rating_area.x + 1,
            rating_area.y + 1,
        ));
        buffer = render_to_buffer(&mut app, width, height);
    }
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Step: Refactor [F: Auto]"), "{text}");

    let (line_x, row_y) =
        find_in_buffer(&buffer, "Step: Refactor [F: Auto]").expect("stacked Refactor row");
    // `"Step: Refactor "` (15 chars) must not be underlined; `"[F: Auto]"` (9 chars) must be underlined.
    assert_cell_modifiers(&buffer, row_y, line_x, 15, false, false, "stacked prefix");
    assert_cell_modifiers(
        &buffer,
        row_y,
        line_x + 15,
        9,
        true,
        false,
        "stacked [F: Auto] badge",
    );

    // Clicking on `"Step: Refactor "` does not toggle Refactor.
    click_at(&mut app, line_x + 8, row_y);
    assert_eq!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .editor
            .refactor,
        None
    );

    // Clicking on `"[F: Auto]"` cycles Auto -> Force -> Skip -> Auto in stacked layout.
    click_at(&mut app, line_x + 15, row_y);
    assert_eq!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .editor
            .refactor,
        Some(true)
    );
    let buffer = render_to_buffer(&mut app, width, height);
    let (badge_x, row_y) = find_in_buffer(&buffer, "[F: Force]").expect("stacked [F: Force]");
    assert_cell_modifiers(
        &buffer,
        row_y,
        badge_x,
        10,
        true,
        true,
        "stacked focused [F: Force]",
    );

    click_at(&mut app, badge_x + 3, row_y);
    assert_eq!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .editor
            .refactor,
        Some(false)
    );
    let buffer = render_to_buffer(&mut app, width, height);
    let (badge_x, row_y) = find_in_buffer(&buffer, "[F: Skip]").expect("stacked [F: Skip]");

    click_at(&mut app, badge_x + 2, row_y);
    assert_eq!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .editor
            .refactor,
        None
    );
}
