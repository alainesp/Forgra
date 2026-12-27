use super::*;
use crate::acp::live_usage::LiveUsageStore;
use crate::artifacts::{ArtifactStore, StepStatus, StepUserAnswerKind, TaskStatus, read_json};
use crate::task_runner::{
    StepHarnessOverride, TaskControl, TaskEvent, TaskOptions, TaskRunner, answer_user_step,
};
use crate::user_questions::{QueuedUserQuestion, user_question_answer_payload};
use crate::workflows::types::{StepAutomationMode, WorkflowGraph, WorkflowInput};

const INTERVIEW: &str = include_str!("../../../tests/fixtures/antigravity-plan-interview.md");
const DRAFT: &str =
    "<forgra_plan>\n# Draft\n\nWhich file should I use for the preview settings?\n</forgra_plan>";
const FINAL: &str =
    "<forgra_plan>\n# Preview\n\nExpand the summary. Read preview.toml.\n</forgra_plan>";
const CLASSIFICATION: &str = r#"{"difficulty":2,"architectural_interactions":0,"implementation_complexity":1,"defect_risk":0,"verification_difficulty":0,"material_risks":[],"subtasks":[],"no_split_reason":"Local edit.","reason":"The change is local. Verify the updated preview."}"#;
const EXIT: &str = "[exit mid-prompt]";

fn prepare(
    target: &Utf8Path,
    replies: &[&str],
    automatic: bool,
) -> Result<(HarnessCliShim, TaskRunner, ArtifactStore)> {
    crate::harness_config::update_role_profile(target, HarnessRole::Classification, |profile| {
        profile.harness = HarnessKind::Antigravity;
    })?;
    let shim = HarnessCliShim::new(ShimMode::AcpQuestions);
    fs::write(
        shim.record_path.with_extension("script"),
        replies
            .iter()
            .map(|&s| json!((s != EXIT).then_some(s)).to_string())
            .collect::<Vec<_>>()
            .join("\n"),
    )?;
    let runner = TaskRunner::new(
        crate::workflows::built_in_registry()?,
        HarnessAdapterMap::real(),
    );
    let mut options = TaskOptions::with_step_harness_overrides([(
        "plan".into(),
        StepHarnessOverride {
            harness: Some(HarnessKind::Antigravity),
            approval_policy: Some(ApprovalPolicy::FullAccess),
            ..Default::default()
        },
    )]);
    if automatic {
        options = options
            .with_step_automation_overrides([("plan".into(), StepAutomationMode::Automatic)]);
    }
    let task = runner.prepare_start_with_options(
        "plan_implement_review",
        WorkflowInput {
            user_prompt: "Plan the preview changes".into(),
            target: target.to_owned(),
            input: None,
            image_attachments: vec![],
        },
        1,
        options,
    )?;
    let store = ArtifactStore::open(target, task.task_id)?;
    let mut metadata = store.read_metadata()?;
    let mut steps = metadata.graph.as_ref().unwrap().steps().to_vec();
    steps[0].retries.process_retries = 2;
    steps[0].retries.structured_repair_retries = 2;
    metadata.set_test_graph(
        WorkflowGraph::builder()
            .steps(steps)
            .final_step("git")
            .build()?,
    );
    store.replace_metadata(&metadata)?;
    Ok((shim, runner, store))
}

fn requests(shim: &HarnessCliShim, method: &str) -> Vec<Value> {
    fs::read_to_string(shim.record_path.with_extension("requests"))
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str::<Value>(s).unwrap())
        .filter(|v| v["method"] == method)
        .collect()
}

fn pending(store: &ArtifactStore) -> Result<QueuedUserQuestion> {
    let metadata = store.read_metadata()?;
    assert_eq!(metadata.status, TaskStatus::WaitingForUser);
    assert_eq!(
        metadata.step("plan").unwrap().status,
        StepStatus::WaitingForUser
    );
    assert_eq!(
        metadata.step("implement").unwrap().status,
        StepStatus::Pending
    );
    assert_eq!(metadata.step("implement").unwrap().attempts, 0);
    assert!(
        !store
            .latest_execution("plan")?
            .root()
            .join("plan.md")
            .exists()
    );
    read_json(store.question_path("plan"))
}

#[tokio::test]
async fn acp_live_plan_interview_keeps_one_worker_and_resets_clarification_after_answers()
-> Result<()> {
    let (_temp, target) = crate::test_support::temp_git_repo();
    let (shim, runner, store) = prepare(
        &target,
        &[
            "Unmarked analysis",
            INTERVIEW,
            DRAFT,
            "",
            FINAL,
            CLASSIFICATION,
        ],
        false,
    )?;
    let (events, mut dialogs) = mpsc::unbounded_channel();
    let (answers, receiver) = mpsc::unbounded_channel();
    let live = LiveUsageStore::default();
    let control = TaskControl {
        live_acp_usage: Some(live.clone()),
        event_sender: Some(events),
        live_answer_receiver: Some(Arc::new(tokio::sync::Mutex::new(receiver))),
        ..Default::default()
    };
    let run = runner.resume_controlled(&target, store.task_id(), control);
    let interview = async {
        let mut tokens = vec![];
        let mut boundaries = vec![];
        use crate::agent_progress::Update;
        while let Some(event) = dialogs.recv().await {
            if let TaskEvent::Harness(HarnessStreamEvent::Progress {
                update: update @ (Update::Reset | Update::AnswerContinuation),
                ..
            }) = &event
            {
                boundaries.push(update.clone());
            }
            let TaskEvent::Harness(HarnessStreamEvent::UserQuestion { batch, .. }) = event else {
                continue;
            };
            let q = batch.first;
            let saved = pending(&store)?;
            assert_eq!(saved.question, q.question);
            assert_eq!(saved.explain, q.explain);
            let origin = q.explain.as_ref().and_then(|e| e.origin.as_ref()).unwrap();
            assert_ne!(origin.0, target);
            assert!(origin.0.is_dir());
            let snapshots = live.snapshots();
            let (key, snapshot) = snapshots.first_key_value().unwrap();
            assert_eq!(key.task, store.task_id());
            assert_eq!(key.step, "plan");
            assert_eq!(
                key.execution,
                store
                    .read_metadata()?
                    .latest_step_execution("plan")
                    .unwrap()
                    .sequence
            );
            let sent = requests(&shim, "session/prompt");
            assert_eq!(snapshot.prompts.len(), sent.len());
            for request in sent {
                let segments = &snapshot.prompts[&request["id"].as_u64().unwrap()];
                assert_eq!(
                    segments[0].input_chars,
                    request["params"]["prompt"][0]["text"]
                        .as_str()
                        .unwrap()
                        .chars()
                        .count() as u64
                );
                assert_eq!(segments[0].input_tokens, Some(7));
            }
            assert_eq!(store.step_user_answers("plan")?.len(), tokens.len());
            let token = crate::acp::question_request_token(&q.question)
                .unwrap()
                .to_owned();
            let (index, notes) = match tokens.len() {
                0 => {
                    assert!(q.question.starts_with("Which sections should"));
                    assert!(q.question.contains(INTERVIEW.trim()));
                    assert_eq!(q.options.len(), 4);
                    assert_eq!(q.options[1].label, "Summary only");
                    assert!(q.options[1].recommended);
                    assert_eq!(q.options[3].label, "Other");
                    (1, None)
                }
                1 => {
                    assert!(q.question.starts_with("Which file should I use"));
                    assert_eq!(q.options.len(), 1);
                    (0, Some("preview.toml".to_owned()))
                }
                _ => panic!("unexpected extra question"),
            };
            let mut payload =
                user_question_answer_payload(index, &q.options[index], notes.as_deref());
            for id in tokens.last().into_iter().chain([&token]) {
                payload["acpRequest"] = json!(id);
                answers
                    .send(HarnessLiveAnswer {
                        selected_index: index,
                        selected_indices: Vec::new(),
                        answer: payload.clone(),
                        notes: notes.clone(),
                    })
                    .unwrap();
            }
            tokens.push(token);
        }
        assert_eq!(
            boundaries,
            [
                Update::Reset,
                Update::Reset,
                Update::AnswerContinuation,
                Update::AnswerContinuation,
                Update::Reset,
                Update::Reset, // Isolated classification session.
            ]
        );
        Ok::<_, anyhow::Error>(tokens)
    };
    let (outcome, tokens) = tokio::time::timeout(Duration::from_secs(90), async {
        tokio::join!(run, interview)
    })
    .await?;
    let tokens = tokens?;
    assert!(live.snapshots().is_empty());
    assert_eq!(outcome?.status, TaskStatus::WaitingForUser);
    assert_eq!(tokens.len(), 2);
    let answers = store.step_user_answers("plan")?;
    assert_eq!(answers.len(), 2);
    for (answer, token) in answers.iter().zip(tokens) {
        assert_eq!(answer.kind, StepUserAnswerKind::Clarification);
        assert_eq!(answer.answer["acpRequest"], token);
    }
    let dir = store.latest_execution("plan")?.root();
    assert!(dir.join("question-0001.json").exists() && dir.join("question-0002.json").exists());
    assert_eq!(
        store.read_markdown_artifact("plan")?.trim(),
        "# Preview\n\nExpand the summary. Read preview.toml."
    );
    assert_eq!(requests(&shim, "session/new").len(), 2);
    assert_eq!(shim.records().len(), 2);
    let meta = store.read_metadata()?;
    let plan = meta.latest_step_execution("plan").unwrap();
    assert_eq!(plan.requests.len(), 2);
    assert_eq!(plan.requests[1].selection.step, PLAN_DIFFICULTY_INVOCATION);
    assert_eq!(
        plan.requests[1].selection.role,
        Some(HarnessRole::Classification)
    );
    assert_eq!(plan.forecast[0].role, Some(HarnessRole::ImplementLow));
    let evidence = plan.requests[0].evidence.as_ref().unwrap();
    assert_eq!(evidence.provider, Some(HarnessKind::Antigravity));
    assert_eq!(evidence.model.as_deref(), Some("Gemini Neon"));
    assert_eq!(evidence.effort.as_deref(), Some("XHigh"));
    let prompts = requests(&shim, "session/prompt");
    assert_eq!(prompts.len(), 6);
    assert!(prompts[0].to_string().contains("<forgra_plan>"));
    assert!(prompts[2].to_string().contains("Summary only"));
    assert!(prompts[3].to_string().contains("preview.toml"));
    assert_eq!(
        store
            .read_metadata()?
            .step("plan")
            .unwrap()
            .usage
            .tokens_read,
        42
    );
    let transcript = fs::read_to_string(dir.join("transcript.md"))?;
    for fragment in [
        "Unmarked analysis",
        "Question 1 of 5",
        "preview.toml",
        "Plan clarification",
    ] {
        assert!(transcript.contains(fragment), "{fragment}");
    }
    Ok(())
}

#[tokio::test]
async fn acp_plan_restart_uses_saved_session_and_rejects_stale_other() -> Result<()> {
    let (_temp, target) = crate::test_support::temp_git_repo();
    let (shim, runner, store) =
        prepare(&target, &[INTERVIEW, DRAFT, FINAL, CLASSIFICATION], false)?;
    let id = store.task_id();
    let (events, mut dialogs) = mpsc::unbounded_channel();
    let (_answers, receiver) = mpsc::unbounded_channel();
    let live = LiveUsageStore::default();
    let control = TaskControl {
        live_acp_usage: Some(live.clone()),
        event_sender: Some(events),
        live_answer_receiver: Some(Arc::new(tokio::sync::Mutex::new(receiver))),
        ..Default::default()
    };
    // Drop the owning worker while the first live dialog is open. No graceful pause.
    tokio::select! {
        result = runner.resume_controlled(&target, id, control) => panic!("worker exited: {result:?}"),
        _ = tokio::time::sleep(Duration::from_secs(90)) => panic!("no live dialog"),
        _ = async {
            while let Some(event) = dialogs.recv().await {
                if let TaskEvent::Harness(HarnessStreamEvent::UserQuestion { .. }) = event {
                    assert_eq!(live.snapshots().len(), 1);
                    return;
                }
            }
            panic!("missing dialog")
        } => {}
    }
    assert!(live.snapshots().is_empty());
    let q = pending(&store)?;
    let token = crate::acp::question_request_token(&q.question).unwrap();
    let other = crate::acp::encode_dialog_selection(
        json!({"index":4, "notes":"Custom preview", "acpRequest":token}),
    );
    answer_user_step(&target, id, "plan", other.clone())?;
    runner
        .resume_controlled(
            &target,
            id,
            TaskControl {
                live_acp_usage: Some(live.clone()),
                ..Default::default()
            },
        )
        .await?;
    assert!(live.snapshots().is_empty());
    let next = pending(&store)?;
    assert_ne!(q.question, next.question);
    assert!(answer_user_step(&target, id, "plan", other).is_err());
    assert!(answer_user_step(&target, id, "plan", json!(" ")).is_err());
    assert_eq!(store.step_user_answers("plan")?.len(), 1);
    answer_user_step(&target, id, "plan", json!("preview.toml"))?;
    let restarted = TaskRunner::new(
        crate::workflows::built_in_registry()?,
        HarnessAdapterMap::real(),
    );
    restarted.resume(&target, id).await?;
    let opens = requests(&shim, "session/resume");
    assert_eq!(opens.len(), 2);
    assert!(
        opens
            .iter()
            .all(|r| r["params"]["sessionId"] == "interview")
    );
    let prompts = requests(&shim, "session/prompt");
    assert_eq!(prompts.len(), 4);
    assert!(prompts[1].to_string().contains("Custom preview"));
    assert!(prompts[2].to_string().contains("preview.toml"));
    assert_eq!(
        fs::read_to_string(store.prompt_path("plan"))?,
        prompts[2]["params"]["prompt"][0]["text"]
    );
    assert_eq!(
        store.read_markdown_artifact("plan")?.trim(),
        "# Preview\n\nExpand the summary. Read preview.toml."
    );
    Ok(())
}

#[tokio::test]
async fn acp_plan_process_retry_preserves_spent_clarification_even_on_explicit_retry() -> Result<()>
{
    let (_temp, target) = crate::test_support::temp_git_repo();
    let (shim, runner, store) = prepare(
        &target,
        &[
            "Unclear",
            EXIT,
            "Still unclear",
            "Empty draft",
            EXIT,
            "Still no plan",
        ],
        true,
    )?;
    let id = store.task_id();
    for run in 1..=2 {
        let outcome = if run == 1 {
            runner.resume(&target, id).await?
        } else {
            runner.retry_step(&target, id, "plan").await?
        };
        assert_eq!(outcome.status, TaskStatus::Stopped);
        let metadata = store.read_metadata()?;
        let plan = metadata.step("plan").unwrap();
        assert_eq!(plan.status, StepStatus::Failed);
        assert!(plan.error.as_ref().unwrap().contains("Retry the Plan"));
        assert_eq!(metadata.step("implement").unwrap().attempts, 0);
        assert!(
            !store
                .latest_execution("plan")?
                .root()
                .join("plan.md")
                .exists()
        );
        assert!(store.failure_retries_for_step("plan")?.is_empty());
        let prompts = requests(&shim, "session/prompt");
        assert_eq!(prompts.len(), run * 3);
        assert_eq!(
            prompts
                .iter()
                .filter(|p| p.to_string().contains("previous reply was unclear"))
                .count(),
            run
        );
        assert_eq!(requests(&shim, "session/new").len(), run);
        assert_eq!(requests(&shim, "session/resume").len(), run);
    }
    Ok(())
}

#[tokio::test]
async fn acp_plan_process_retry_never_resends_consumed_answer() -> Result<()> {
    let (_temp, target) = crate::test_support::temp_git_repo();
    let (shim, runner, store) = prepare(
        &target,
        &[
            "Unclear",
            INTERVIEW,
            "New draft",
            EXIT,
            FINAL,
            CLASSIFICATION,
        ],
        false,
    )?;
    let id = store.task_id();
    runner.resume(&target, id).await?;
    pending(&store)?;
    answer_user_step(&target, id, "plan", json!("Custom preview"))?;
    runner.resume(&target, id).await?;
    let prompts = requests(&shim, "session/prompt");
    assert_eq!(prompts.len(), 6);
    assert!(prompts[2].to_string().contains("Custom preview"));
    assert!(
        prompts[3]
            .to_string()
            .contains("previous reply was unclear")
    );
    assert!(!prompts[4].to_string().contains("Custom preview"));
    assert_eq!(requests(&shim, "session/resume").len(), 2);
    assert_eq!(store.step_user_answers("plan")?.len(), 1);
    assert_eq!(
        store.read_markdown_artifact("plan")?.trim(),
        "# Preview\n\nExpand the summary. Read preview.toml."
    );
    Ok(())
}

#[tokio::test]
async fn acp_plan_resolves_marked_open_questions_before_saving_only_the_updated_plan() -> Result<()>
{
    let (_temp, target) = crate::test_support::temp_git_repo();
    let draft = "<forgra_plan>\n# Draft\n\n## Open questions\nShould the default be light or dark?\n</forgra_plan>";
    let choices = "<forgra_plan>\nWhy change the default?\n\nWhich format would you prefer, JSON\nor JSON Lines?\n\n1. JSON\n2. JSON Lines\n\nRecommendation: JSON Lines\n</forgra_plan>";
    let body = "# Preview\n\n## Should we keep the existing API?\n\nYes. Preserve the existing interface.\n\nUse dark mode and JSON Lines. Display \"Welcome. Please choose a preset.\"";
    let updated = format!("<forgra_plan>\n{body}\n</forgra_plan>");
    let (shim, runner, store) =
        prepare(&target, &[draft, choices, &updated, CLASSIFICATION], false)?;
    let id = store.task_id();
    runner.resume(&target, id).await?;
    assert!(
        pending(&store)?
            .question
            .starts_with("Should the default be light or dark?")
    );
    answer_user_step(&target, id, "plan", json!("dark"))?;
    runner.resume(&target, id).await?;
    let question = pending(&store)?;
    assert!(
        question
            .question
            .starts_with("Which format would you prefer, JSON or JSON Lines?")
    );
    assert_eq!(question.options.len(), 3);
    assert!(!question.options[0].recommended && question.options[1].recommended);
    answer_user_step(&target, id, "plan", json!({"index": 2}))?;
    runner.resume(&target, id).await?;
    let prompts = requests(&shim, "session/prompt");
    assert_eq!(prompts.len(), 4);
    assert!(prompts[2].to_string().contains("JSON Lines"));
    assert_eq!(store.read_markdown_artifact("plan")?.trim(), body);
    Ok(())
}

#[tokio::test]
async fn acp_automatic_plan_stops_after_one_clarification_and_explicit_retry_requires_input()
-> Result<()> {
    let (_temp, target) = crate::test_support::temp_git_repo();
    let (shim, runner, store) =
        prepare(&target, &["", "<forgra_plan>unfinished", INTERVIEW], true)?;
    let id = store.task_id();
    assert_eq!(
        runner.resume(&target, id).await?.status,
        TaskStatus::Stopped
    );
    let metadata = store.read_metadata()?;
    let plan = metadata.step("plan").unwrap();
    assert_eq!(plan.status, StepStatus::Failed);
    assert!(plan.error.as_ref().unwrap().contains("Retry the Plan"));
    assert!(plan.worktree.as_ref().unwrap().exists());
    assert_eq!(
        metadata.step("implement").unwrap().status,
        StepStatus::Pending
    );
    assert_eq!(plan.attempts, 1);
    assert!(store.failure_retries_for_step("plan")?.is_empty());
    let dir = store.latest_execution("plan")?.root();
    assert!(!dir.join("plan.md").exists());
    assert!(fs::read_to_string(dir.join("transcript.md"))?.contains("unfinished"));
    assert_eq!(requests(&shim, "session/prompt").len(), 2);
    assert_eq!(
        runner.retry_step(&target, id, "plan").await?.status,
        TaskStatus::WaitingForUser
    );
    assert!(
        pending(&store)?
            .question
            .starts_with("Which sections should")
    );
    assert!(shim.records().iter().all(|r| {
        r.args
            .contains(&"--dangerously-skip-permissions".to_owned())
    }));
    assert_eq!(requests(&shim, "session/new").len(), 2);
    assert_eq!(requests(&shim, "session/prompt").len(), 3);
    Ok(())
}

#[tokio::test]
async fn acp_plan_cancel_while_waiting_does_not_submit_or_restart() -> Result<()> {
    let (_temp, target) = crate::test_support::temp_git_repo();
    let (shim, runner, store) = prepare(&target, &[INTERVIEW], true)?;
    let (events, mut dialogs) = mpsc::unbounded_channel();
    let (_answers, receiver) = mpsc::unbounded_channel();
    let cancel = CancellationToken::new();
    let live = LiveUsageStore::default();
    let control = TaskControl {
        steering: None,
        live_acp_usage: Some(live.clone()),
        tui_owned: true,
        live_automation: None,
        cancellation_token: cancel.clone(),
        event_sender: Some(events),
        live_answer_receiver: Some(Arc::new(tokio::sync::Mutex::new(receiver))),
    };
    let run = runner.resume_controlled(&target, store.task_id(), control);
    let (outcome, ()) = tokio::time::timeout(Duration::from_secs(90), async {
        tokio::join!(run, async {
            while let Some(event) = dialogs.recv().await {
                if let TaskEvent::Harness(HarnessStreamEvent::UserQuestion { .. }) = event {
                    pending(&store).unwrap();
                    assert_eq!(live.snapshots().len(), 1);
                    cancel.cancel();
                    break;
                }
            }
        })
    })
    .await?;
    assert_eq!(outcome?.status, TaskStatus::Stopped);
    assert!(live.snapshots().is_empty());
    assert_eq!(requests(&shim, "session/cancel").len(), 1);
    assert_eq!(requests(&shim, "session/prompt").len(), 1);
    assert!(store.step_user_answers("plan")?.is_empty());
    assert_eq!(
        store.read_metadata()?.step("implement").unwrap().status,
        StepStatus::Pending
    );
    Ok(())
}
