use super::*;

#[test]
fn interactive_proposal_history_uses_classifier_model_and_tokens_without_io() {
    use crate::tui::task_cost::{AttemptUsage, TokenCount, UsageTokens};
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let plan = &mut run.metadata.step_executions[0];
    plan.interactive_import = true;
    let mut classifier = recorded_request();
    classifier.selection.step = crate::harness_adapters::PLAN_DIFFICULTY_INVOCATION.into();
    plan.requests.push(classifier);
    let usage = AttemptUsage::from_cost(
        None,
        UsageTokens {
            input: TokenCount::recorded(42),
            output: TokenCount::recorded(8),
            cached: TokenCount::recorded(0),
        },
    );
    let usage = BTreeMap::from([(plan.sequence, usage)]);
    let _guard = crate::tui::guarded_fs::forbid_io();
    for _ in 0..2 {
        let rows = model_execution::history_with_usage(&run.metadata, false, &usage);
        let cells = &rows[0].settings[0];
        assert!(cells.model.contains("Astra"));
        assert_eq!(cells.confirmed, "Yes");
        assert_eq!(cells.tokens_in, "42");
        assert_eq!(cells.tokens_out, "8");
        assert_eq!(cells.cached, "0");
    }

    // Adding an auxiliary labeling request keeps Classification as the primary
    // row on an imported Plan while still counting Labeling in selection details.
    let mut labeler = recorded_request();
    labeler.index = 2;
    labeler.selection.step = crate::harness_adapters::PLAN_LABELING_INVOCATION.into();
    labeler.selection.role = Some(HarnessRole::Labeling);
    labeler.selection.model = Some("gpt-5.3-luna".into());
    labeler.evidence.as_mut().unwrap().model = Some("gpt-5.3-luna".into());
    run.metadata.step_executions[0]
        .requests
        .push(labeler.clone());
    let rows = model_execution::history_with_usage(&run.metadata, false, &usage);
    assert_eq!(rows[0].settings.len(), 1);
    assert!(rows[0].settings[0].model.contains("Astra"));
    let details =
        model_execution::selection_details(&run.metadata, &run.metadata.step_executions[0]);
    assert!(details.contains("Labeling: 1"), "{details}");

    // When classification is disabled, Labeling is the sole workflow request
    // and provides the imported Plan row.
    run.metadata.step_executions[0].requests = vec![labeler];
    let rows = model_execution::history_with_usage(&run.metadata, false, &usage);
    assert_eq!(rows[0].settings.len(), 1);
    assert!(rows[0].settings[0].model.contains("Luna"));
}

#[test]
fn history_attempt_settings_evidence_and_markdown() {
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    run.metadata.status = TaskStatus::Running;
    let exec = &mut run.metadata.step_executions[0];
    exec.completed_at = None;
    let mut request = recorded_request();
    request.evidence.as_mut().unwrap().model = None;
    exec.requests.push(request.clone());
    request.index = 2;
    exec.requests.push(request.clone());
    request.index = 3;
    request.evidence.as_mut().unwrap().model_id = request.selection.model.clone();
    exec.requests.push(request.clone());
    request.index = 4;
    request.evidence.as_mut().unwrap().model_id = Some("gpt-5".into());
    request.evidence.as_mut().unwrap().effort = None;
    request.evidence.as_mut().unwrap().managed = true;
    exec.requests.push(request.clone());
    request.index = 5;
    request.evidence = None;
    request.selection.fallback = Some("a|b\n<c>".into());
    request.status = crate::artifacts::HarnessInvocationStatus::Running;
    exec.requests.push(request);
    let rows = model_execution::history(&run.metadata, false);
    let settings = &rows[0].settings;
    assert_eq!(settings.len(), 4);
    assert_eq!(settings[0].provider, "Codex");
    assert_eq!(settings[0].model, "Astra 6.3");
    assert_eq!(settings[0].effort, "High → Medium");
    assert_eq!(settings[0].confirmed, "No");
    assert_eq!(settings[1].provider, "Codex");
    assert_eq!(settings[1].model, "Astra 6.3");
    assert_eq!(settings[1].effort, "High → Medium");
    assert_eq!(settings[1].confirmed, "Yes");
    assert_eq!(settings[2].provider, "Codex");
    assert_eq!(settings[2].model, "Astra 6.3 → 5");
    assert_eq!(settings[2].effort, "Managed");
    assert_eq!(settings[2].confirmed, "Yes");
    assert_eq!(settings[3].provider, "Codex");
    assert_eq!(settings[3].model, "Astra 6.3");
    assert_eq!(settings[3].effort, "High (req)");
    assert_eq!(settings[3].confirmed, "Pending");
    let md = model_execution::history_markdown(&run.metadata);
    assert_eq!(md.lines().count(), 3);
    let lines = md.lines().collect::<Vec<_>>();
    assert_eq!(
        lines[0],
        "| Step | Status | Cost | In | Out | Cached | Provider | Model | Effort | Confirmed | Notes |"
    );
    assert_eq!(
        lines[1],
        "| --- | --- | ---: | ---: | ---: | ---: | --- | --- | --- | --- | --- |"
    );
    assert!(md.contains("| Codex<br>Codex<br>Codex<br>Codex |"), "{md}");
    assert!(
        md.contains("| gpt-6.3-astra<br>gpt-6.3-astra<br>gpt-6.3-astra → gpt-5<br>gpt-6.3-astra |"),
        "{md}"
    );
    assert!(
        md.contains("| High → Medium<br>High → Medium<br>Managed<br>High (req) |"),
        "{md}"
    );
    assert!(md.contains("No<br>Yes<br>Yes<br>Pending"));
    assert!(md.contains("<br>Fallback"));
    assert!(!md.contains("&lt;c&gt;"));
    assert!(!md.contains("thread-model") && !md.contains("openai"));
}

fn transcript_header_request(effort: &str) -> crate::artifacts::ModelRequest {
    let mut request = recorded_request();
    request.evidence = Some(crate::artifacts::SelectionEvidence {
        provider: Some(HarnessKind::Codex),
        model: Some("GPT 6.3 Astra".into()),
        model_id: Some("gpt-6.3-astra".into()),
        effort: Some(effort.into()),
        ..Default::default()
    });
    request
}

#[test]
fn transcript_header_candidates_step_down_from_full_label() {
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    run.metadata.step_executions[0]
        .requests
        .push(transcript_header_request("high"));
    let exec = &run.metadata.step_executions[0];
    assert_eq!(
        model_execution::transcript_header_candidates(&run.metadata, exec, IconMode::Unicode),
        vec!["Codex / Astra 6.3 / High", "Astra 6.3 / High", "Astra 6.3"]
    );
    assert_eq!(
        model_execution::transcript_header_candidates(&run.metadata, exec, IconMode::Ascii),
        vec!["Codex / Astra 6.3 / High", "Astra 6.3 / High", "Astra 6.3"]
    );
}

#[test]
fn transcript_header_candidates_omit_requested_and_unconfirmed_suffixes() {
    for running in [true, false] {
        let (_temp, root) = temp_root();
        let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
        run.metadata.status = if running {
            TaskStatus::Running
        } else {
            TaskStatus::Completed
        };
        let mut request = transcript_header_request("high");
        request.status = if running {
            crate::artifacts::HarnessInvocationStatus::Running
        } else {
            crate::artifacts::HarnessInvocationStatus::Completed
        };
        request.evidence = Some(crate::artifacts::SelectionEvidence {
            provider: Some(HarnessKind::Codex),
            ..Default::default()
        });
        if running {
            run.metadata.step_executions[0].completed_at = None;
        }
        let label = model_execution::request_label(&request, Some(running), IconMode::Unicode);
        assert!(
            label.contains(if running {
                "· Requested"
            } else {
                "· Unconfirmed"
            }),
            "{label}"
        );
        run.metadata.step_executions[0].requests.push(request);
        let candidates = model_execution::transcript_header_candidates(
            &run.metadata,
            &run.metadata.step_executions[0],
            IconMode::Unicode,
        );
        assert_eq!(
            candidates,
            vec!["Codex / Astra 6.3 / High", "Astra 6.3 / High", "Astra 6.3"]
        );
        for candidate in candidates {
            assert!(!candidate.contains("Requested"), "{candidate}");
            assert!(!candidate.contains("Unconfirmed"), "{candidate}");
        }
    }
}

#[test]
fn transcript_header_candidates_preserve_provider_managed_effort() {
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let mut request = transcript_header_request("high");
    request.evidence = Some(crate::artifacts::SelectionEvidence {
        provider: Some(HarnessKind::Codex),
        model: Some("GPT 6.3 Astra".into()),
        model_id: Some("gpt-6.3-astra".into()),
        effort: None,
        managed: true,
        ..Default::default()
    });
    run.metadata.step_executions[0].requests.push(request);
    let exec = &run.metadata.step_executions[0];
    let candidates =
        model_execution::transcript_header_candidates(&run.metadata, exec, IconMode::Unicode);
    assert_eq!(
        candidates,
        vec![
            "Codex / Astra 6.3 / Provider managed",
            "Astra 6.3 / Provider managed",
            "Astra 6.3"
        ]
    );
}

#[test]
fn transcript_header_candidates_keep_mismatched_provider_and_effort() {
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let mut provider_mismatch = transcript_header_request("high");
    provider_mismatch.evidence.as_mut().unwrap().provider = Some(HarnessKind::Antigravity);
    run.metadata.step_executions[0].requests = vec![provider_mismatch];
    let exec = &run.metadata.step_executions[0];
    let candidates =
        model_execution::transcript_header_candidates(&run.metadata, exec, IconMode::Unicode);
    assert_eq!(candidates, vec!["AGY ⚠ / Astra 6.3 / High"]);
    let candidates =
        model_execution::transcript_header_candidates(&run.metadata, exec, IconMode::Ascii);
    assert_eq!(candidates, vec!["AGY ! / Astra 6.3 / High"]);

    let mut effort_mismatch = transcript_header_request("high");
    effort_mismatch.evidence.as_mut().unwrap().effort = Some("medium".into());
    run.metadata.step_executions[0].requests = vec![effort_mismatch];
    let exec = &run.metadata.step_executions[0];
    let candidates =
        model_execution::transcript_header_candidates(&run.metadata, exec, IconMode::Unicode);
    assert_eq!(
        candidates,
        vec!["Codex / Astra 6.3 / Medium ⚠", "Astra 6.3 / Medium ⚠"]
    );
    let candidates =
        model_execution::transcript_header_candidates(&run.metadata, exec, IconMode::Ascii);
    assert_eq!(
        candidates,
        vec!["Codex / Astra 6.3 / Medium !", "Astra 6.3 / Medium !"]
    );
}

#[test]
fn opencode_go_models_shorten_in_summaries_and_history_while_markdown_keeps_full_ids() {
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let mut request = recorded_request();
    request.selection.harness = HarnessKind::OpenCode;
    request.selection.model = Some("opencode-go/gpt-6-luna".into());
    request.selection.effort = Some("high".into());
    request.evidence = Some(crate::artifacts::SelectionEvidence {
        provider: Some(HarnessKind::OpenCode),
        model: Some("opencode-go/gpt-6-luna".into()),
        model_id: Some("opencode-go/gpt-6-luna".into()),
        effort: Some("high".into()),
        ..Default::default()
    });
    assert_eq!(
        model_execution::compact(&request, false, IconMode::Unicode),
        "OpenCode / gpt-6-luna / High"
    );
    run.metadata.step_executions[0].requests.push(request);
    let rows = model_execution::history(&run.metadata, false);
    assert_eq!(rows[0].settings[0].provider, "OpenCode");
    assert_eq!(rows[0].settings[0].model, "gpt-6-luna");
    assert_eq!(rows[0].settings[0].effort, "High");
    let full = model_execution::history(&run.metadata, true);
    assert_eq!(full[0].settings[0].provider, "OpenCode");
    assert_eq!(full[0].settings[0].model, "opencode-go/gpt-6-luna");
    assert_eq!(full[0].settings[0].effort, "High");
    let md = model_execution::history_markdown(&run.metadata);
    assert!(md.contains("opencode-go/gpt-6-luna"), "{md}");
}

#[test]
fn opencode_go_label_collisions_keep_requested_confirmed_history_accurate() {
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let mut request = recorded_request();
    request.selection.harness = HarnessKind::OpenCode;
    request.selection.model = Some("glm-5.4".into());
    request.selection.effort = Some("high".into());
    request.evidence = Some(crate::artifacts::SelectionEvidence {
        provider: Some(HarnessKind::OpenCode),
        model: Some("opencode-go/glm-5.4".into()),
        model_id: Some("opencode-go/glm-5.4".into()),
        effort: Some("high".into()),
        ..Default::default()
    });
    assert_eq!(
        model_execution::compact(&request, false, IconMode::Unicode),
        "OpenCode / opencode-go/glm-5.4 ⚠ / High"
    );
    run.metadata.step_executions[0].requests.push(request);
    let rows = model_execution::history(&run.metadata, false);
    assert_eq!(rows[0].settings[0].provider, "OpenCode");
    assert_eq!(rows[0].settings[0].model, "glm-5.4 → opencode-go/glm-5.4");
    assert_eq!(rows[0].settings[0].effort, "High");
    let md = model_execution::history_markdown(&run.metadata);
    assert!(
        md.contains("| OpenCode | glm-5.4 → opencode-go/glm-5.4 | High |"),
        "{md}"
    );
}

#[test]
fn history_token_cells_cover_normal_zero_incomplete_and_unavailable_attempts() {
    use crate::tui::task_cost::{AttemptUsage, TokenCount, UsageTokens};
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let now = OffsetDateTime::now_utc();
    let mut sequences = vec![run.metadata.step_executions[0].sequence];
    for attempt in 2..=4 {
        sequences.push(
            run.metadata
                .record_step_execution_start("plan", attempt, now),
        );
    }
    for (index, sequence) in sequences.iter().copied().enumerate() {
        let execution = run
            .metadata
            .step_executions
            .iter_mut()
            .find(|execution| execution.sequence == sequence)
            .unwrap();
        let mut request = recorded_request();
        request.owner = sequence;
        request.selection.step = "plan".into();
        request.selection.role = Some(HarnessRole::WorkflowPlan);
        if index == 0 {
            let evidence = request.evidence.as_mut().unwrap();
            evidence.provider = Some(HarnessKind::Antigravity);
            evidence.model = None;
            evidence.effort = Some("medium".into());
        }
        execution.requests.push(request);
        execution.outcome = Some(StepStatus::Completed);
    }
    let mut usage = BTreeMap::new();
    usage.insert(
        sequences[0],
        AttemptUsage::from_cost(
            None,
            UsageTokens {
                input: TokenCount::recorded(1_200_000),
                output: TokenCount::recorded(25_120),
                cached: TokenCount::recorded(60),
            },
        ),
    );
    usage.insert(
        sequences[1],
        AttemptUsage::from_cost(
            None,
            UsageTokens {
                input: TokenCount::recorded(0),
                output: TokenCount::recorded(0),
                cached: TokenCount::recorded(0),
            },
        ),
    );
    usage.insert(
        sequences[2],
        AttemptUsage::from_cost(
            None,
            UsageTokens {
                input: TokenCount {
                    value: Some(1_000_000),
                    incomplete: true,
                    estimated: false,
                },
                output: TokenCount {
                    value: Some(500),
                    incomplete: true,
                    estimated: false,
                },
                cached: TokenCount::default(),
            },
        ),
    );
    usage.insert(
        sequences[3],
        AttemptUsage {
            unavailable: true,
            ..Default::default()
        },
    );
    let rows = model_execution::history_with_usage(&run.metadata, false, &usage);
    assert_eq!(rows[0].settings[0].tokens_in, "1.2M");
    assert_eq!(rows[0].settings[0].tokens_out, "25.1k");
    assert_eq!(rows[0].settings[0].cached, "60");
    assert_eq!(rows[0].settings[0].provider, "Codex → AGY");
    assert!(
        rows[0].settings[0]
            .model
            .to_ascii_lowercase()
            .contains("astra")
    );
    assert_eq!(rows[0].settings[0].effort, "High → Medium");
    assert_eq!(rows[1].settings[0].tokens_in, "0");
    assert_eq!(rows[1].settings[0].tokens_out, "0");
    assert_eq!(rows[1].settings[0].cached, "0");
    assert_eq!(rows[2].settings[0].tokens_in, "1.0M+");
    assert_eq!(rows[2].settings[0].tokens_out, "500+");
    assert_eq!(rows[2].settings[0].cached, "—");
    assert_eq!(rows[3].settings[0].tokens_in, "—");
    assert_eq!(rows[3].settings[0].tokens_out, "—");
    assert_eq!(rows[3].settings[0].cached, "—");
    assert_eq!(rows[3].settings[0].cost, "—");
    assert_eq!(rows.len(), 4);
    let history =
        model_execution::StepHistory::capture_with_usage(&run.metadata, "plan", &usage).unwrap();
    assert!(
        history.markdown.contains("| 1.2M | 25.1k | 60 |"),
        "{}",
        history.markdown
    );
    assert!(
        history.markdown.contains("| 1.0M+ | 500+ | — |"),
        "{}",
        history.markdown
    );
    assert!(
        history.markdown.contains("| — | — | — |"),
        "{}",
        history.markdown
    );
}

#[test]
fn history_changes_use_evidence_without_labelled_groups_on_final_setting() {
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let meta = &mut run.metadata;
    meta.step_executions[0].requests.push(recorded_request());
    let owner = meta.record_step_execution_start("plan", 2, OffsetDateTime::now_utc());
    let mut request = recorded_request();
    request.owner = owner;
    meta.step_executions[1].requests.push(request.clone());
    request.index = 2;
    request.selection.effort = Some("low".into());
    let evidence = request.evidence.as_mut().unwrap();
    evidence.model_id = Some("gpt-5".into());
    evidence.effort = None;
    meta.step_executions[1].requests.push(request.clone());
    let rows = model_execution::history(meta, false);
    assert!(rows[1].settings[0].notes.is_empty());
    assert_eq!(rows[1].settings[1].notes, "model, effort ↓");
    request.evidence.as_mut().unwrap().effort = Some("high".into());
    meta.step_executions[1].requests[1] = request;
    assert_eq!(
        model_execution::history(meta, true)[1].settings[1].notes,
        "model, effort ↑"
    );
}

#[test]
fn history_change_notes_cover_tokens_order_merging_and_unchanged_settings() {
    let note =
        |prev: &crate::artifacts::ModelRequest, next: &crate::artifacts::ModelRequest| -> String {
            let (_temp, root) = temp_root();
            let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
            let meta = &mut run.metadata;
            let mut prev = prev.clone();
            prev.owner = meta.step_executions[0].sequence;
            meta.step_executions[0].requests.push(prev);
            let owner = meta.record_step_execution_start("plan", 2, OffsetDateTime::now_utc());
            let mut next = next.clone();
            next.owner = owner;
            meta.step_executions[1].requests.push(next);
            let rows = model_execution::history(meta, false);
            rows[1].settings.last().unwrap().notes.clone()
        };
    let base = recorded_request();
    let mut same = base.clone();
    same.index = 2;
    assert_eq!(note(&base, &same), "");

    let mut provider = base.clone();
    provider.index = 2;
    provider.evidence.as_mut().unwrap().provider = Some(HarnessKind::Antigravity);
    assert_eq!(note(&base, &provider), "provider");

    let mut model = base.clone();
    model.index = 2;
    model.evidence.as_mut().unwrap().model_id = Some("gpt-5".into());
    assert_eq!(note(&base, &model), "model");

    let mut raised = base.clone();
    raised.index = 2;
    raised.selection.effort = Some("xhigh".into());
    raised.evidence.as_mut().unwrap().effort = Some("xhigh".into());
    let mut base_high = base.clone();
    base_high.evidence.as_mut().unwrap().effort = Some("high".into());
    assert_eq!(note(&base_high, &raised), "effort ↑");

    let mut lowered = base_high.clone();
    lowered.index = 2;
    lowered.selection.effort = Some("low".into());
    lowered.evidence.as_mut().unwrap().effort = Some("low".into());
    assert_eq!(note(&base_high, &lowered), "effort ↓");

    let mut directionless = base_high.clone();
    directionless.index = 2;
    directionless.selection.effort = Some("custom".into());
    directionless.evidence.as_mut().unwrap().effort = Some("custom".into());
    assert_eq!(note(&base_high, &directionless), "effort");

    let mut mixed = base.clone();
    mixed.index = 2;
    mixed.selection.model = Some("gpt-5".into());
    mixed.selection.effort = Some("low".into());
    let evidence = mixed.evidence.as_mut().unwrap();
    evidence.provider = Some(HarnessKind::Antigravity);
    evidence.model = None;
    evidence.model_id = None;
    evidence.effort = None;
    assert_eq!(note(&base, &mixed), "provider, model, effort ↓");

    assert_eq!(
        model_execution::ascii("model, effort ↑", IconMode::Ascii),
        "model, effort up"
    );
    assert_eq!(
        model_execution::ascii("provider, model, effort ↓", IconMode::Ascii),
        "provider, model, effort down"
    );
}

#[test]
fn numbered_rework_uses_execution_order_artifact_folder_names() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.record_step_execution_start("plan", 1, now);
    metadata.record_step_execution_start("implement", 1, now);
    metadata.record_step_execution_start("review", 1, now);
    metadata.record_step_execution_start("rework-1", 1, now);
    metadata.record_step_execution_start("rework-1", 2, now);
    metadata.record_step_execution_start("rework-2", 1, now);
    for (id, execution) in [("rework-1", 3), ("rework-2", 5)] {
        let mut rework = StepTaskMetadata::pending(&workflow_render_test_graph().steps()[0]);
        rework.id = id.into();
        rework.retry_state.rework = Some(crate::artifacts::ReworkOrigin {
            execution,
            trigger: crate::artifacts::ReworkTrigger::Review,
        });
        metadata.steps.push(rework);
    }
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    for execution in &metadata.step_executions {
        let dir = store.root().join(&execution.execution_dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("prompt.md"), "prompt").unwrap();
    }
    assert_eq!(
        metadata
            .step_executions
            .iter()
            .map(|execution| execution.execution_dir.as_str())
            .collect::<Vec<_>>(),
        [
            "01-plan",
            "02-implement",
            "03-review",
            "04-rework-1",
            "05-rework-1",
            "06-rework-2",
        ]
    );
    let run = RecentTask {
        metadata,
        task_dir: store.root().to_owned(),
    };
    assert_eq!(run.metadata.active_implementation(), "rework-2");
    assert_eq!(
        task_output_folder_labels(&task_output_entries(&run, &BTreeSet::new())),
        [
            "Execution history",
            "01-plan",
            "02-implement",
            "03-review",
            "04-rework",
            "05-rework",
            "06-rework",
        ]
    );
}

#[test]
fn numbered_rework_keeps_conflict_resolution_in_its_own_artifact_folder() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.record_step_execution_start("rework-1", 1, now);
    metadata.record_artifact_execution_start(
        "rework-1_conflict_resolution",
        1,
        Some(HarnessRole::ConflictResolution),
        Some("rework-1-conflict-resolution".into()),
        Vec::new(),
        now,
    );
    metadata.record_step_execution_start("rework-1", 2, now);
    metadata.record_step_execution_start("rework-2", 1, now);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    for execution in &metadata.step_executions {
        let dir = store.root().join(&execution.execution_dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("prompt.md"), "prompt").unwrap();
    }
    let run = RecentTask {
        metadata,
        task_dir: store.root().to_owned(),
    };
    assert_eq!(
        task_output_folder_labels(&task_output_entries(&run, &BTreeSet::new())),
        [
            "Execution history",
            "01-rework",
            "02-rework-1-conflict-resolution",
            "03-rework",
            "04-rework",
        ]
    );
}
