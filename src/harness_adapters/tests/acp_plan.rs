use super::*;
use crate::acp::live_usage::LiveUsageStore;
use crate::artifacts::{ArtifactStore, StepStatus, StepUserAnswerKind, TaskStatus, read_json};
use crate::task_runner::{StepHarnessOverride, TaskControl, TaskEvent, TaskOptions, TaskRunner};
use crate::user_questions::{QueuedUserQuestion, user_question_answer_payload};
use crate::workflows::types::{
    GateResult, PermissionPosture, Step, StepAutomationMode, StepMode, Workflow, WorkflowGraph,
    WorkflowInput,
};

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
    // Labeling copies Classification only once on load; editing Classification
    // no longer mutates it, so configure its harness explicitly.
    crate::harness_config::update_role_profile(target, HarnessRole::Labeling, |profile| {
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
        &["Unmarked analysis", INTERVIEW, DRAFT, "", FINAL],
        false,
    )?;
    // Classification and labeling run concurrently in separate ACP sessions,
    // so route their replies by prompt contract rather than arrival order.
    fs::write(
        shim.record_path.with_extension("routes"),
        format!(
            "material_risks\t{}\nInclude only `labels`\t{}\n",
            json!(CLASSIFICATION),
            json!(r##"{"labels":["#FEATURE","unknown"]}"##),
        ),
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
        // Isolated classification and labeling sessions suppress Progress
        // events so Plan's live progress snapshot is preserved.
        assert_eq!(
            boundaries,
            [
                Update::Reset,
                Update::Reset,
                Update::AnswerContinuation,
                Update::AnswerContinuation,
                Update::Reset,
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
    assert_eq!(requests(&shim, "session/new").len(), 3);
    assert_eq!(
        shim.records()
            .iter()
            .filter(|record| !record.args.iter().any(|arg| arg == "usage"))
            .count(),
        3
    );
    let meta = store.read_metadata()?;
    let plan = meta.latest_step_execution("plan").unwrap();
    assert_eq!(plan.requests.len(), 3);
    assert_eq!(plan.requests[0].selection.step, "plan");
    let labeling_req = plan.requests[1..]
        .iter()
        .find(|r| r.selection.step == PLAN_LABELING_INVOCATION)
        .expect("labeling request");
    assert_eq!(labeling_req.selection.role, Some(HarnessRole::Labeling));
    assert_eq!(
        plan.labeling,
        Some(crate::artifacts::PlanLabeling::Labeled {
            labels: vec!["feature".into()],
        })
    );
    assert_eq!(meta.labels, vec!["feature"]);
    assert_eq!(
        meta.step("plan")
            .unwrap()
            .latest_harness_invocation
            .as_ref()
            .map(|inv| inv.step_id.as_str()),
        Some("plan"),
        "auxiliary labeling must not overwrite Plan's latest_harness_invocation"
    );
    let difficulty_req = plan.requests[1..]
        .iter()
        .find(|r| r.selection.step == PLAN_DIFFICULTY_INVOCATION)
        .expect("classification request");
    assert_eq!(
        difficulty_req.selection.role,
        Some(HarnessRole::Classification)
    );
    assert_eq!(plan.forecast[0].role, Some(HarnessRole::ImplementLow));
    let evidence = plan.requests[0].evidence.as_ref().unwrap();
    assert_eq!(evidence.provider, Some(HarnessKind::Antigravity));
    assert_eq!(evidence.model.as_deref(), Some("Gemini Neon"));
    assert_eq!(evidence.effort.as_deref(), Some("XHigh"));
    let prompts = requests(&shim, "session/prompt");
    assert_eq!(prompts.len(), 7);
    assert!(prompts[0].to_string().contains("<forgra_plan>"));
    let initial_prompt = prompts[0]["params"]["prompt"][0]["text"]
        .as_str()
        .expect("initial session/prompt text");
    assert!(
        initial_prompt.starts_with("Read-only planning step. Leave all workspace files unchanged."),
        "{initial_prompt}"
    );
    let interview_idx = initial_prompt.find("## Interview Instructions").unwrap();
    let contract_idx = initial_prompt.find("## Output Contract").unwrap();
    assert!(interview_idx < contract_idx, "{initial_prompt}");
    let contract = &initial_prompt[contract_idx..];
    assert!(contract.contains("<forgra_plan>"), "{initial_prompt}");
    assert!(contract.contains("</forgra_plan>"), "{initial_prompt}");
    assert_eq!(
        initial_prompt.matches("one question at a time").count(),
        1,
        "{initial_prompt}"
    );
    assert!(prompts[2].to_string().contains("Summary only"));
    assert!(prompts[3].to_string().contains("preview.toml"));
    assert_eq!(
        store
            .read_metadata()?
            .step("plan")
            .unwrap()
            .usage
            .tokens_read,
        49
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
        tracker_clients: None,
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

struct SingleAntigravityJsonWorkflow {
    step: Step,
}

impl Workflow for SingleAntigravityJsonWorkflow {
    fn id(&self) -> &'static str {
        "antigravity_json"
    }

    fn description(&self) -> &'static str {
        "single Antigravity JSON step"
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        WorkflowGraph::new(vec![self.step.clone()])
    }
}

fn prepare_antigravity_json(
    replies: &[&str],
    structured_repair_retries: u32,
) -> Result<(HarnessCliShim, TaskRunner)> {
    let shim = HarnessCliShim::new(ShimMode::AcpQuestions);
    fs::write(
        shim.record_path.with_extension("script"),
        replies
            .iter()
            .map(|&s| json!(s).to_string())
            .collect::<Vec<_>>()
            .join("\n"),
    )?;
    let mut step = Step::harness::<GateResult>(
        "review",
        HarnessKind::Antigravity,
        "workflow.ask.ask",
        Vec::new(),
        StepMode::ReadOnly,
        Duration::from_secs(20),
        PermissionPosture::ReadOnly,
    )?;
    step.retries.process_retries = 0;
    step.retries.structured_repair_retries = structured_repair_retries;
    let runner = TaskRunner::new(
        crate::registry::WorkflowRegistry::new(vec![
            Box::new(SingleAntigravityJsonWorkflow { step }) as Box<dyn Workflow>,
        ])?,
        HarnessAdapterMap::real(),
    );
    Ok((shim, runner))
}

async fn run_antigravity_json(
    target: &Utf8Path,
    replies: &[&str],
    structured_repair_retries: u32,
) -> Result<(
    HarnessCliShim,
    crate::task_runner::TaskOutcome,
    ArtifactStore,
)> {
    let (shim, runner) = prepare_antigravity_json(replies, structured_repair_retries)?;
    let outcome = tokio::time::timeout(
        Duration::from_secs(90),
        runner.start(
            "antigravity_json",
            WorkflowInput {
                user_prompt: "Inspect the repository".into(),
                target: target.to_path_buf(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        ),
    )
    .await??;
    let store = ArtifactStore::open(target, outcome.task_id)?;
    Ok((shim, outcome, store))
}

#[tokio::test]
async fn antigravity_json_banner_stops_without_structured_repair_and_keeps_worktree() -> Result<()>
{
    let (_temp, target) = crate::test_support::temp_git_repo();
    let (shim, outcome, store) = run_antigravity_json(
        &target,
        &["⚠ Individual quota reached. Your quota will reset soon."],
        2,
    )
    .await?;
    assert_eq!(outcome.status, TaskStatus::Stopped);
    assert_eq!(requests(&shim, "session/prompt").len(), 1);
    let metadata = store.read_metadata()?;
    let step = metadata.step("review").unwrap();
    assert_eq!(step.status, StepStatus::Blocked);
    assert_eq!(step.retry_state.structured_repair_retries_used, 0);
    let error = step.error.as_deref().expect("quota stop message");
    assert!(error.contains("Individual quota reached"), "{error}");
    let worktree = step.worktree.as_ref().expect("retained worktree");
    assert!(worktree.is_dir(), "{worktree}");
    assert!(
        fs::read_to_string(store.stderr_path("review"))
            .unwrap()
            .contains("Individual quota reached")
    );
    assert!(
        fs::read_to_string(store.step_transcript_path("review"))
            .unwrap()
            .contains("Individual quota reached")
    );
    Ok(())
}

#[tokio::test]
async fn antigravity_json_invalid_output_still_enters_structured_repair() -> Result<()> {
    let (_temp, target) = crate::test_support::temp_git_repo();
    let (shim, outcome, store) = run_antigravity_json(
        &target,
        &["not json", r#"{"passed":true,"summary":"ok"}"#],
        2,
    )
    .await?;
    assert_eq!(outcome.status, TaskStatus::Completed);
    assert_eq!(requests(&shim, "session/prompt").len(), 2);
    let metadata = store.read_metadata()?;
    let step = metadata.step("review").unwrap();
    assert_eq!(step.status, StepStatus::Completed);
    assert_eq!(step.retry_state.structured_repair_retries_used, 1);
    Ok(())
}

#[tokio::test]
async fn antigravity_json_valid_output_completes() -> Result<()> {
    let (_temp, target) = crate::test_support::temp_git_repo();
    let (shim, outcome, store) =
        run_antigravity_json(&target, &[r#"{"passed":true,"summary":"ok"}"#], 2).await?;
    assert_eq!(outcome.status, TaskStatus::Completed);
    assert_eq!(requests(&shim, "session/prompt").len(), 1);
    let metadata = store.read_metadata()?;
    let step = metadata.step("review").unwrap();
    assert_eq!(step.status, StepStatus::Completed);
    assert_eq!(step.retry_state.structured_repair_retries_used, 0);
    Ok(())
}

#[tokio::test]
async fn antigravity_markdown_ask_and_plan_quota_banners_stop_and_valid_json_quoting_banner_succeeds()
-> Result<()> {
    let banner = "⚠ Individual quota reached. Your quota will reset soon.";

    // 1. Markdown Ask step receiving a quota banner stops (never completes with banner as answer).
    {
        let (_temp_ask, ask_target) = crate::test_support::temp_git_repo();
        let ask_shim = HarnessCliShim::new(ShimMode::AcpQuestions);
        fs::write(
            ask_shim.record_path.with_extension("script"),
            json!(banner).to_string(),
        )?;
        let ask_step = Step::harness_markdown(
            "ask",
            HarnessKind::Antigravity,
            "workflow.ask.ask",
            Vec::new(),
            StepMode::ReadOnly,
            Duration::from_secs(20),
            PermissionPosture::ReadOnly,
        )?;
        let ask_runner = TaskRunner::new(
            crate::registry::WorkflowRegistry::new(vec![Box::new(SingleAntigravityJsonWorkflow {
                step: ask_step,
            }) as Box<dyn Workflow>])?,
            HarnessAdapterMap::real(),
        );
        let ask_outcome = tokio::time::timeout(
            Duration::from_secs(90),
            ask_runner.start(
                "antigravity_json",
                WorkflowInput {
                    user_prompt: "Inspect repo".into(),
                    target: ask_target.clone(),
                    input: None,
                    image_attachments: Vec::new(),
                },
                1,
            ),
        )
        .await??;
        assert_eq!(ask_outcome.status, TaskStatus::Stopped);
        assert_eq!(requests(&ask_shim, "session/prompt").len(), 1);
        let ask_store = ArtifactStore::open(&ask_target, ask_outcome.task_id)?;
        let ask_meta = ask_store.read_metadata()?;
        assert_eq!(ask_meta.step("ask").unwrap().status, StepStatus::Blocked);
        assert!(
            ask_meta
                .step("ask")
                .unwrap()
                .error
                .as_deref()
                .is_some_and(|e| e.contains("Individual quota reached"))
        );
    }

    // 2. Markdown Plan step receiving a quota banner stops immediately without
    // sending a clarification follow-up prompt or failing with AmbiguousAcpPlan.
    {
        let (_temp_plan, plan_target) = crate::test_support::temp_git_repo();
        let (plan_shim, plan_runner, plan_store) = prepare(&plan_target, &[banner], true)?;
        let plan_outcome = tokio::time::timeout(
            Duration::from_secs(90),
            plan_runner.resume(&plan_target, plan_store.task_id()),
        )
        .await??;
        assert_eq!(plan_outcome.status, TaskStatus::Stopped);
        assert_eq!(requests(&plan_shim, "session/prompt").len(), 1);
        let plan_meta = plan_store.read_metadata()?;
        let plan_err = plan_meta
            .step("plan")
            .unwrap()
            .error
            .as_deref()
            .unwrap_or("");
        assert!(plan_err.contains("Individual quota reached"), "{plan_err}");
        assert!(!plan_err.contains("Ambiguous"), "{plan_err}");
    }

    // 3. Valid JSON step whose string payload mentions the quota banner still completes.
    {
        let (_temp_json, json_target) = crate::test_support::temp_git_repo();
        let valid_json =
            r#"{"passed":true,"summary":"Verified ⚠ Individual quota reached handling in docs"}"#;
        let (json_shim, json_outcome, json_store) =
            run_antigravity_json(&json_target, &[valid_json], 1).await?;
        assert_eq!(json_outcome.status, TaskStatus::Completed);
        assert_eq!(requests(&json_shim, "session/prompt").len(), 1);
        assert_eq!(
            json_store.read_metadata()?.step("review").unwrap().status,
            StepStatus::Completed
        );
    }
    Ok(())
}
