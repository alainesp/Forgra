use super::*;

#[test]
fn disabled_review_forecast_shows_only_step_and_disabled_label() {
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "## My plan");
    run.metadata.step_executions[0].difficulty = Some(classification(Difficulty::High));
    let mut disabled = recorded_request().selection;
    disabled.disabled = true;
    disabled.step = "review".into();
    disabled.role = None;
    disabled.model = None;
    disabled.effort = None;
    disabled.manual = false;
    run.metadata.step_executions[0].forecast.push(disabled);
    let forecast = model_execution::Forecast::new(Some(&run.metadata.step_executions[0]));
    assert_eq!(
        forecast.rows(),
        &[[
            "Review — Disabled".to_owned(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
        ]]
    );
}

#[test]
fn difficulty_price_includes_both_requests_across_revisions() {
    let audits = ["plan", "plan_difficulty", "plan", "plan_difficulty"]
        .into_iter()
        .enumerate()
        .map(|(i, id)| {
            let mut audit = dashboard_harness_invocation_audit(
                id,
                i as u32 + 1,
                HarnessInvocationStatus::Completed,
                "gpt-5.3-codex",
                StepUsageMetrics {
                    tokens_read: 1_000_000,
                    ..Default::default()
                },
            );
            audit.attempt = (i / 2 + 1) as u32;
            audit.role =
                (id == "plan").then_some(crate::workflows::types::HarnessRole::WorkflowPlan);
            audit
        })
        .collect::<Vec<_>>();
    let cost = crate::tui::task_cost::estimate_harness_invocations_cost_result(
        &audits,
        crate::tui::PricingPeriod::at(OffsetDateTime::now_utc()),
    )
    .unwrap();
    assert_eq!(cost.amount_usd, 7.0);
}
