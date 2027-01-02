use super::*;
use crate::artifacts::{TaskKind, TaskMetadata};
use crate::git::run_git_status_at;
use crate::harness_adapters::{
    HarnessAdapterMap, HarnessExecution, HarnessLiveAnswer, HarnessOutput, HarnessRequest,
    HarnessStreamEvent, approval,
};
use crate::muse::fixture;
use crate::workflows::types::{
    HarnessKind, HarnessRole, PermissionPosture, StepArtifactFormat, StepMode,
};
use std::fs;

fn request(root: &Utf8Path, step: &str) -> HarnessRequest {
    let script = root.join(".git/muse-fixture");
    fs::create_dir_all(&script).unwrap();
    let mut execution = HarnessExecution::default();
    execution.workspace.catalog_root = Some(root.to_owned());
    execution.workspace.muse_recovery = Some(Recovery {
        path: script.join("state.json"),
        fresh: false,
    });
    HarnessRequest {
        harness: HarnessKind::Muse,
        harness_role: None,
        step_id: step.into(),
        skill: None,
        skill_source: None,
        prompt: "Original".into(),
        image_attachments: vec![],
        cwd: root.to_owned(),
        output_schema: json!({"type":"object","properties":{"ok":{"type":"boolean"}}}),
        output_format: StepArtifactFormat::Json,
        timeout: Duration::from_secs(10),
        mode: StepMode::ReadOnly,
        permission: PermissionPosture::ReadOnly,
        options: Default::default(),
        execution,
    }
}

fn reply(root: &Utf8Path, method: &str, result: Value, events: &[Value]) {
    let mut frames = json!({"jsonrpc":"2.0","id":"$id","result":result}).to_string();
    for event in events {
        frames.push('\n');
        frames.push_str(&event.to_string());
    }
    fs::write(
        root.join(".git/muse-fixture")
            .join(method.replace('/', "-")),
        frames,
    )
    .unwrap();
}

fn turn(root: &Utf8Path, text: &str) {
    reply(
        root,
        "turn/start",
        json!({"commandId":"$command","turnId":"t",
        "status":"accepted","startedNewTurn":true,"disposition":"started"}),
        &[
            json!({"jsonrpc":"2.0","method":"item/completed","params":{"sessionId":"chat",
            "item":{"turnId":"t","kind":"agentMessage","messagePhase":"finalAnswer",
            "itemId":"agent","revision":2,"text":text,"status":"completed"}}}),
            json!({"jsonrpc":"2.0","method":"turn/completed","params":{"sessionId":"chat",
            "turnId":"t","terminal":"completed","viewCursor":"done"}}),
        ],
    );
}

#[tokio::test]
async fn muse_multiple_final_answers_json_output_returns_last_document() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let first_document = json!({"ok":false,"attempt":1});
    let last_document = json!({"ok":true,"attempt":2});
    let req = request(&root, "ask");
    reply(
        &root,
        "turn/start",
        json!({"commandId":"$command","turnId":"t",
        "status":"accepted","startedNewTurn":true,"disposition":"started"}),
        &[
            json!({"jsonrpc":"2.0","method":"item/completed","params":{"sessionId":"chat",
            "item":{"turnId":"t","kind":"agentMessage","messagePhase":"finalAnswer",
            "itemId":"agent-first","revision":2,"text":first_document.to_string(),"status":"completed"}}}),
            json!({"jsonrpc":"2.0","method":"item/completed","params":{"sessionId":"chat",
            "item":{"turnId":"t","kind":"agentMessage","messagePhase":"finalAnswer",
            "itemId":"agent-last","revision":2,"text":last_document.to_string(),"status":"completed"}}}),
            json!({"jsonrpc":"2.0","method":"turn/completed","params":{"sessionId":"chat",
            "turnId":"t","terminal":"completed","viewCursor":"done"}}),
        ],
    );
    let response = HarnessAdapterMap::real().execute(req).await?;
    assert_eq!(response.output, Some(HarnessOutput::Json(last_document)));
    assert_ne!(response.output, Some(HarnessOutput::Json(first_document)));
    Ok(())
}

fn requests(root: &Utf8Path, method: &str) -> Vec<Value> {
    fs::read_to_string(root.join(".git/muse-fixture/requests"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|v| v["method"] == method)
        .collect()
}

#[tokio::test]
async fn muse_usage_changed_during_turn_feeds_live_observer() -> Result<()> {
    let _guard = crate::muse::usage::test_live_usage_guard().await;
    let live = crate::muse::usage::subscribe_live_usage();
    let (_dir, root) = crate::test_support::temp_git_repo();
    let req = request(&root, "ask");
    let now_ms = crate::muse::usage::now();
    let usage_changed = json!({
        "jsonrpc": "2.0",
        "method": "usage/changed",
        "params": {
            "observedAtMs": now_ms,
            "tier": "fixture-tier",
            "window": {
                "windowDurationMins": 300,
                "usedPercent": 25,
                "resetsAtMs": now_ms + 3_600_000
            },
            "weekly": {"usedPercent": 42, "resetsAtMs": now_ms + 604_800_000}
        }
    });
    reply(
        &root,
        "turn/start",
        json!({"commandId":"$command","turnId":"t",
            "status":"accepted","startedNewTurn":true,"disposition":"started"}),
        &[
            usage_changed,
            json!({"jsonrpc":"2.0","method":"item/completed","params":{"sessionId":"chat",
                "item":{"turnId":"t","kind":"agentMessage","messagePhase":"finalAnswer",
                "itemId":"agent","revision":2,"text":"{\"ok\":true}","status":"completed"}}}),
            json!({"jsonrpc":"2.0","method":"turn/completed","params":{"sessionId":"chat",
                "turnId":"t","terminal":"completed","viewCursor":"done"}}),
        ],
    );
    let response = HarnessAdapterMap::real().execute(req).await?;
    assert_eq!(
        response.output,
        Some(HarnessOutput::Json(json!({"ok": true})))
    );
    let broadcast = live.borrow().clone().expect("observed live usage");
    assert!(broadcast.from_live_msp);
    let observed = broadcast.observed;
    assert_eq!(observed.tier_id.as_deref(), Some("fixture-tier"));
    assert_eq!(observed.allowance.tier(), None);
    assert_eq!(observed.allowance.five_hour().unwrap().used_percent(), 25.0);
    assert_eq!(observed.allowance.weekly().unwrap().used_percent(), 42.0);
    Ok(())
}

#[tokio::test]
async fn muse_required_flag_rejection_fails_before_submission() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let req = request(&root, "ask");
    let script = root.join(".git/muse-fixture");
    fs::write(script.join("reject-flag"), "")?;
    let error = execute(&req, "ask", false, None).await.err().unwrap();
    assert!(format!("{error:#}").contains("--disable-sandbox"));
    assert_eq!(
        fs::read_to_string(script.join("launches"))?.lines().count(),
        1
    );
    assert!(!script.join("requests").exists());
    Ok(())
}

fn completed(root: &Utf8Path, cursor: &str, turn: &str) -> Value {
    json!({"session":{"sessionId":"chat","workspaceRoot":root,"createdByClient":{"name":"forgra"},
        "providerId":"meta","activeTurnId":null,"status":"idle","approvalMode":{"mode":"onRequest"}},
        "pendingRequests":[],"viewCursor":cursor,"lastTurn":{"turnId":turn,"terminal":"completed"},
        "history":{"mode":"inline","items":[
            {"itemId":"user","kind":"userMessage","turnId":"t","revision":1,"status":"completed","text":"First"},
            {"itemId":"agent","kind":"agentMessage","turnId":"t","revision":2,"status":"completed","text":"reply","messagePhase":"finalAnswer"}]}})
}

#[tokio::test]
async fn muse_pending_plan_requires_retry_in_another_workspace() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let (_owner, target) = crate::test_support::temp_utf8_dir();
    let task = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &task)?;
    let mut req = request(&root, "plan");
    req.execution.workspace.muse_recovery = Recovery::task(req.harness, &store, "plan", false);
    turn(&root, "What name should we use?");
    let q = execute(&req, "Plan", true, None).await?.question.unwrap();
    Recovery::answer(
        &Recovery::path(&store, "plan"),
        &q.question,
        &json!({"acpRequest":crate::acp::question_request_token(&q.question),
            "index":1,"notes":"Harbor"}),
    )?;
    let error = Recovery::continuing(&store, "plan", &target).unwrap_err();
    assert!(error.is::<approval::ApprovalStop>());
    assert!(format!("{error:#}").contains("Retry"));
    assert!(Recovery::continuing(&store, "plan", &root)?);
    Ok(())
}

#[tokio::test]
async fn image_history_muse_completed_answers_survive_recovery() -> Result<()> {
    for format in [StepArtifactFormat::Markdown, StepArtifactFormat::Json] {
        let (_dir, root) = crate::test_support::temp_git_repo();
        let mut req = request(&root, "ask");
        req.output_format = format;
        let (images, chart) = crate::tui::image_history::tests::execution(&root, "ask");
        req.execution.output.images = Some(images.clone());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        req.execution.output.event_sender = Some(tx);
        let body = format!("Example {chart} after");
        let text = if format == StepArtifactFormat::Markdown {
            body
        } else {
            json!({"ok":true,"summary":body}).to_string()
        };
        turn(&root, &text);
        let adapters = HarnessAdapterMap::real();
        let first = adapters.execute(req.clone()).await?;
        let mut events = vec![];
        while let Ok(event) = rx.try_recv() {
            if let HarnessStreamEvent::SemanticTranscript { event, .. } = event {
                events.push(event);
            }
        }
        let id = events
            .iter()
            .find_map(crate::tui::image_history::reference)
            .unwrap();
        assert!(images.resolve(id).is_ok());
        assert!(first.stdout.contains(&format!("forgra:image/{id}")));
        assert_eq!(events[events.len() - 2].body(), first.stdout);
        assert_eq!(
            crate::tui::image_history::reference(events.last().unwrap()),
            Some(id)
        );
        assert!(images.take_prepared());
        let path = &req.execution.workspace.muse_recovery.as_ref().unwrap().path;
        assert!(!fs::read_to_string(path)?.contains("base64"));
        let saved = Recovery::load(path)?.result.unwrap();
        assert_eq!(saved.text, first.stdout);
        let replay = adapters.execute(req).await?;
        assert_eq!(replay.stdout, first.stdout);
        let replayed: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok())
            .filter_map(|event| match event {
                HarnessStreamEvent::SemanticTranscript { event, .. } => Some(event),
                _ => None,
            })
            .collect();
        assert_eq!(replayed[0].body(), first.stdout);
        assert_eq!(crate::tui::image_history::reference(&replayed[1]), Some(id));
        assert!(images.take_prepared());
        assert_eq!(requests(&root, "turn/start").len(), 1);
    }
    Ok(())
}

#[tokio::test]
async fn image_history_muse_plan_question_and_interrupted_final() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let mut req = request(&root, "plan");
    req.output_format = StepArtifactFormat::Markdown;
    let (images, chart) = crate::tui::image_history::tests::execution(&root, "plan");
    req.execution.output.images = Some(images);
    turn(&root, &format!("Which layout should we use?\n\n{chart}"));
    let q = execute(&req, "Plan", true, None).await?.question.unwrap();
    let path = &req.execution.workspace.muse_recovery.as_ref().unwrap().path;
    assert!(q.question.contains("forgra:image/") && !fs::read_to_string(path)?.contains("base64"));

    let (_dir, root) = crate::test_support::temp_git_repo();
    let mut req = request(&root, "chat");
    let (_session, images) = crate::tui::image_history::tests::session();
    req.execution.output.images = Some(images.clone());
    turn(&root, &format!("Finished diagram {chart} after"));
    let frames = root.join(".git/muse-fixture/turn-start");
    fs::write(
        &frames,
        fs::read_to_string(&frames)?
            .replace("\"terminal\":\"completed\"", "\"terminal\":\"cancelled\""),
    )?;
    let mut chat = TestChat(&root, vec![]);
    assert!(execute(&req, "chat", false, Some(&mut chat)).await.is_err());
    assert_eq!(chat.1.len(), 2);
    let id = crate::tui::image_history::reference(&chat.1[1]).unwrap();
    assert_eq!(
        chat.1[0].body(),
        format!("Finished diagram ![chart](forgra:image/{id}) after")
    );
    assert!(images.resolve(id).is_ok());
    Ok(())
}

struct TestChat<'a>(&'a Utf8Path, Vec<crate::artifacts::TranscriptEvent>);

#[async_trait::async_trait]
impl Chat for TestChat<'_> {
    fn stream(&mut self, event: HarnessStreamEvent) -> Result<()> {
        if let HarnessStreamEvent::SemanticTranscript { event, .. } = event {
            self.1.push(event);
        }
        Ok(())
    }
    fn approval(&mut self, _: approval::Resolution) -> Result<()> {
        Ok(())
    }
    async fn opened(&mut self, _: &str) -> Result<()> {
        Ok(())
    }
    async fn sent(&mut self) -> Result<()> {
        Ok(())
    }
    async fn question(&mut self, q: HarnessUserQuestion) -> Result<HarnessLiveAnswer> {
        let token = crate::acp::question_request_token(&q.question).unwrap();
        run_git_status_at(self.0, ["add", "README.md"])?;
        Ok(HarnessLiveAnswer {
            selected_index: 0,
            selected_indices: vec![],
            notes: None,
            answer: json!({"acpRequest":token,"index":1}),
        })
    }
    async fn delivery(&mut self, _: Uuid, _: crate::acp::Delivery) -> Result<()> {
        unreachable!()
    }
    fn steer(&mut self) -> Option<&mut tokio::sync::mpsc::UnboundedReceiver<crate::acp::Steer>> {
        None
    }
}

#[tokio::test]
async fn muse_recovery_and_fork_validate_before_accessing_parent() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let req = request(&root, "chat");
    let mut chat = TestChat(&root, vec![]);
    turn(&root, "reply");
    execute(&req, "First", false, Some(&mut chat)).await?;
    let parent = root.join(".git/muse-fixture/state.json");
    let child = root.join(".git/muse-fixture/child.json");
    let original = fs::read(&parent)?;
    let mut init = fixture::initialize(fixture::FUTURE, "durable");
    init["schema"]["compatibilityEpoch"] = json!(3);
    reply(&root, "initialize", init, &[]);
    fs::write(
        root.join(".git/muse-fixture/shutdown-stderr"),
        r#"stdin_closed {"imageBase64":"privatepayload","nested":{"type":"image","bytes":[241,242]}}"#,
    )?;
    let before = fs::read_to_string(root.join(".git/muse-fixture/requests"))?;
    let error = execute(&req, "Next", false, Some(&mut chat))
        .await
        .err()
        .unwrap();
    let message = format!("{error:#}");
    assert!(message.contains("stdin_closed"), "{message}");
    assert!(!message.contains("privatepayload") && !message.contains("241"));
    assert!(
        message.contains("Unsupported MSP compatibility epoch"),
        "{message}"
    );
    let error = crate::muse::fork(&parent, &child, &root, "chat")
        .await
        .unwrap_err();
    assert!(format!("{error:#}").contains("Unsupported MSP compatibility epoch"));
    let after = fs::read_to_string(root.join(".git/muse-fixture/requests"))?;
    let added = after.strip_prefix(&before).unwrap();
    assert_eq!(added.lines().count(), 2);
    for line in added.lines() {
        let request = serde_json::from_str::<Value>(line)?;
        assert_eq!(request["method"], "initialize");
        assert_eq!(request["params"]["capabilities"]["userInputDialogs"], true);
    }
    assert_eq!(fs::read(&parent)?, original);
    assert!(!child.exists());

    reply(
        &root,
        "initialize",
        fixture::initialize(fixture::RELEASE_155, "durable"),
        &[],
    );
    crate::muse::fork(&parent, &child, &root, "chat").await?;
    assert_eq!(fs::read(&parent)?, original);
    let fork = Recovery::load(&child)?;
    assert_eq!(fork.session, "child");
    assert_eq!(fork.owner, child);
    let launches = fs::read_to_string(root.join(".git/muse-fixture/launches"))?;
    assert_eq!(
        launches.lines().last(),
        Some("serve --disable-sandbox --disable-write --disable-shell")
    );
    assert_eq!(requests(&root, "turn/start").len(), 1);

    Ok(())
}

#[tokio::test]
async fn muse_chat_checks_the_recorded_turn_and_cursor_before_continuing() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let req = request(&root, "chat");
    let mut chat = TestChat(&root, vec![]);
    turn(&root, "reply");
    execute(&req, "First", false, Some(&mut chat)).await?;
    let path = &req.execution.workspace.muse_recovery.as_ref().unwrap().path;
    let mut legacy = Recovery::load(path)?;
    legacy.policy.unsandboxed = false;
    legacy.save()?;
    assert!(!Recovery::needs_handoff(path, &req)?);
    reply(
        &root,
        "initialize",
        fixture::initialize(fixture::FUTURE, "durable"),
        &[],
    );
    let mut foreign = completed(&root, "done", "t");
    foreign["session"]["createdByClient"]["name"] = json!("other");
    reply(&root, "session/read", foreign, &[]);
    assert!(execute(&req, "Next", false, Some(&mut chat)).await.is_err());
    // Cursor and lastTurn on the pre-resume read are advisory now: an
    // advanced head is reconciled from the attached snapshot and delta.
    // Without a view/page response that reconciliation must stop.
    for (cursor, turn) in [("advanced", "t")] {
        reply(&root, "session/read", completed(&root, cursor, turn), &[]);
        reply(&root, "session/resume", completed(&root, cursor, turn), &[]);
        let error = execute(&req, "Next", false, Some(&mut chat))
            .await
            .err()
            .unwrap();
        assert!(format!("{error:#}").contains("/fresh"), "{error:#}");
    }
    assert_eq!(requests(&root, "turn/start").len(), 1);
    reply(&root, "session/read", completed(&root, "done", "t"), &[]);
    reply(
        &root,
        "session/resume",
        completed(&root, "branch", "external"),
        &[],
    );
    assert!(execute(&req, "Next", false, Some(&mut chat)).await.is_err());
    assert_eq!(requests(&root, "turn/start").len(), 1);
    reply(
        &root,
        "session/resume",
        completed(&root, "branch", "t"),
        &[],
    );
    let suffix = |method: &str| {
        reply(
            &root,
            "view/page",
            json!({"events":[{"method":method,
            "params":{"sessionId":"chat","viewCursor":"branch"}}],"nextCursor":null}),
            &[],
        );
    };
    suffix("item/completed");
    assert!(execute(&req, "Next", false, Some(&mut chat)).await.is_err());
    suffix("session/branchChanged");
    let mut pinned = req.clone();
    pinned.options.model = Some("unavailable".into());
    reply(
        &root,
        "model/list",
        json!({"source":"providerCatalog","providerId":"meta",
            "models":[{"providerId":"meta","modelId":"available"}]}),
        &[],
    );
    let error = execute(&pinned, "Next", false, Some(&mut chat))
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("not available"), "{error:#}");
    assert_eq!(requests(&root, "turn/start").len(), 1);
    reply(&root, "session/read", completed(&root, "branch", "t"), &[]);
    execute(&req, "Next", false, Some(&mut chat)).await?;
    assert_eq!(requests(&root, "turn/start").len(), 2);
    Ok(())
}

struct RecordingChat {
    log: Vec<String>,
    messages: Vec<Vec<crate::artifacts::TranscriptEvent>>,
    written: std::collections::HashSet<String>,
    fail_catch_up_once: bool,
    fail_prompt_ready_once: bool,
}

impl RecordingChat {
    fn new() -> Self {
        Self {
            log: vec![],
            messages: vec![],
            written: Default::default(),
            fail_catch_up_once: false,
            fail_prompt_ready_once: false,
        }
    }
}

#[async_trait::async_trait]
impl Chat for RecordingChat {
    fn stream(&mut self, _: HarnessStreamEvent) -> Result<()> {
        Ok(())
    }
    fn approval(&mut self, _: approval::Resolution) -> Result<()> {
        Ok(())
    }
    async fn opened(&mut self, _: &str) -> Result<()> {
        self.log.push("opened".into());
        Ok(())
    }
    async fn sent(&mut self) -> Result<()> {
        self.log.push("sent".into());
        Ok(())
    }
    fn has_catch_up(&self, key: &str) -> Result<bool> {
        Ok(self.written.contains(key))
    }
    async fn catch_up(&mut self, messages: Vec<crate::muse::CatchUpMessage>) -> Result<()> {
        self.log.push("catch_up".into());
        for message in messages {
            if !self.written.insert(message.key) {
                continue;
            }
            self.messages.push(message.events);
        }
        if self.fail_catch_up_once {
            self.fail_catch_up_once = false;
            anyhow::bail!("simulated crash after catch-up write");
        }
        Ok(())
    }
    async fn prompt_ready(&mut self) -> Result<()> {
        self.log.push("prompt_ready".into());
        if self.fail_prompt_ready_once {
            self.fail_prompt_ready_once = false;
            anyhow::bail!("simulated failure before prompt commit");
        }
        Ok(())
    }
    async fn question(&mut self, _: HarnessUserQuestion) -> Result<HarnessLiveAnswer> {
        unreachable!()
    }
    async fn delivery(&mut self, _: Uuid, _: crate::acp::Delivery) -> Result<()> {
        unreachable!()
    }
    fn steer(&mut self) -> Option<&mut tokio::sync::mpsc::UnboundedReceiver<crate::acp::Steer>> {
        None
    }
}

fn tool_item(turn: &str, status: &str, truncated: bool) -> Value {
    json!({"itemId":"tool","kind":"toolCall","tool":"powershell","turnId":turn,
        "revision":3,"status":status,"truncated":truncated,
        "visibleOutput":"partial output","outputRef":"muse-output://tool"})
}

fn agent_item(turn: &str, id: &str, text: &str, status: &str) -> Value {
    json!({"itemId":id,"kind":"agentMessage","turnId":turn,"revision":2,
        "status":status,"text":text,"messagePhase":"finalAnswer"})
}

fn resume_view(
    root: &Utf8Path,
    cursor: &str,
    items: Vec<Value>,
    last_turn: Value,
    status: &str,
    active: Value,
) -> Value {
    json!({"session":{"sessionId":"chat","workspaceRoot":root,"createdByClient":{"name":"forgra"},
        "providerId":"meta","modelId":"muse-ember-1.1","activeTurnId":active,"status":status,
        "approvalMode":{"mode":"onRequest"}},
        "pendingRequests":[],"viewCursor":cursor,"lastTurn":last_turn,
        "history":{"mode":"inline","items":items}})
}

fn delta_ev(method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","method":method,"params":params})
}

fn page_reply(root: &Utf8Path, events: Vec<Value>, head: &str) {
    reply(
        root,
        "view/page",
        json!({"events":events,"nextCursor":head}),
        &[],
    );
}

fn second_turn(root: &Utf8Path, text: &str) {
    reply(
        root,
        "turn/start",
        json!({"commandId":"$command","turnId":"t2",
        "status":"accepted","startedNewTurn":true,"disposition":"started"}),
        &[
            json!({"jsonrpc":"2.0","method":"item/completed","params":{"sessionId":"chat",
            "item":{"turnId":"t2","kind":"agentMessage","messagePhase":"finalAnswer",
            "itemId":"agent2","revision":2,"text":text,"status":"completed"}}}),
            json!({"jsonrpc":"2.0","method":"turn/completed","params":{"sessionId":"chat",
            "turnId":"t2","terminal":"completed","viewCursor":"done2"}}),
        ],
    );
}

async fn first_chat_turn(root: &Utf8Path, req: &HarnessRequest) -> Result<Utf8PathBuf> {
    turn(root, "reply one");
    let mut chat = TestChat(root, vec![]);
    execute(req, "First", false, Some(&mut chat)).await?;
    Ok(req
        .execution
        .workspace
        .muse_recovery
        .as_ref()
        .unwrap()
        .path
        .clone())
}

fn background_reply_events() -> Vec<Value> {
    vec![
        delta_ev(
            "turn/started",
            json!({"sessionId":"chat","turnId":"bg","viewCursor":"341"}),
        ),
        delta_ev(
            "item/completed",
            json!({"sessionId":"chat","viewCursor":"342","item":agent_item("bg","bgItem","Background hello","completed")}),
        ),
        delta_ev(
            "turn/completed",
            json!({"sessionId":"chat","turnId":"bg","terminal":"completed","viewCursor":"348"}),
        ),
    ]
}

#[tokio::test]
async fn muse_benign_background_tail_advances_watermark() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let req = request(&root, "chat");
    let path = first_chat_turn(&root, &req).await?;
    reply(&root, "session/read", completed(&root, "done", "t"), &[]);
    reply(
        &root,
        "session/resume",
        resume_view(
            &root,
            "348",
            vec![agent_item("t", "agent", "reply one", "completed")],
            json!({"turnId":"bg","terminal":"cancelled"}),
            "idle",
            json!(null),
        ),
        &[],
    );
    page_reply(
        &root,
        vec![
            delta_ev(
                "session/branchChanged",
                json!({"sessionId":"chat","viewCursor":"341"}),
            ),
            delta_ev(
                "session/statusChanged",
                json!({"sessionId":"chat","status":"running","viewCursor":"342"}),
            ),
            delta_ev(
                "item/completed",
                json!({"sessionId":"chat","viewCursor":"343","item":{"itemId":"tool","kind":"toolCall","turnId":"bg","revision":2,"status":"completed"}}),
            ),
            delta_ev(
                "turn/completed",
                json!({"sessionId":"chat","turnId":"bg","terminal":"cancelled","viewCursor":"348"}),
            ),
        ],
        "348",
    );
    second_turn(&root, "reply two");
    let mut chat = RecordingChat::new();
    let out = execute(&req, "Next", false, Some(&mut chat)).await?;
    assert_eq!(out.text, "reply two");
    assert!(chat.messages.is_empty(), "{:?}", chat.log);
    assert_eq!(chat.log, ["opened", "prompt_ready", "sent"]);
    assert_eq!(requests(&root, "turn/start").len(), 2);
    let saved = Recovery::load(&path)?;
    assert_eq!(saved.turn.as_deref(), Some("t2"));
    assert_eq!(saved.cursor, "done2");
    Ok(())
}

#[tokio::test]
async fn muse_saved_turn_tool_tail_after_completion_continues() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let req = request(&root, "chat");
    let path = first_chat_turn(&root, &req).await?;
    reply(&root, "session/read", completed(&root, "done", "t"), &[]);
    reply(
        &root,
        "session/resume",
        resume_view(
            &root,
            "350",
            vec![
                agent_item("t", "agent", "reply one", "completed"),
                tool_item("t", "cancelled", true),
                json!({"itemId":"notice","kind":"overdueNotice","turnId":"01a2bb3d-361e",
                    "revision":1,"status":"completed"}),
            ],
            json!({"turnId":"01a2bb3d-361e","terminal":"cancelled"}),
            "idle",
            json!(null),
        ),
        &[],
    );
    let bg = "01a2bb3d-361e";
    let mut updated = tool_item("t", "cancelled", true);
    updated["revision"] = json!(2);
    page_reply(
        &root,
        vec![
            delta_ev(
                "session/branchChanged",
                json!({"sessionId":"chat","viewCursor":"341"}),
            ),
            delta_ev(
                "turn/started",
                json!({"sessionId":"chat","turnId":bg,"viewCursor":"342"}),
            ),
            delta_ev(
                "item/completed",
                json!({"sessionId":"chat","viewCursor":"343","item":{"itemId":"notice",
                    "kind":"overdueNotice","turnId":bg,"revision":1,"status":"completed"}}),
            ),
            delta_ev(
                "turn/modelAttemptStarted",
                json!({"sessionId":"chat","turnId":bg,"viewCursor":"344"}),
            ),
            delta_ev(
                "turn/completed",
                json!({"sessionId":"chat","turnId":bg,"terminal":"cancelled","viewCursor":"345"}),
            ),
            delta_ev(
                "item/updated",
                json!({"sessionId":"chat","viewCursor":"346","item":updated}),
            ),
            delta_ev(
                "item/updated",
                json!({"sessionId":"chat","viewCursor":"347","item":tool_item("t","cancelled",true)}),
            ),
            delta_ev(
                "item/completed",
                json!({"sessionId":"chat","viewCursor":"348","item":tool_item("t","cancelled",true)}),
            ),
            delta_ev(
                "session/branchChanged",
                json!({"sessionId":"chat","viewCursor":"349"}),
            ),
            delta_ev(
                "session/branchChanged",
                json!({"sessionId":"chat","viewCursor":"350"}),
            ),
        ],
        "350",
    );
    second_turn(&root, "reply two");
    let mut chat = RecordingChat::new();
    let out = execute(&req, "Next", false, Some(&mut chat)).await?;
    assert_eq!(out.text, "reply two");
    assert!(chat.messages.is_empty(), "{:?}", chat.log);
    assert_eq!(chat.log, ["opened", "prompt_ready", "sent"]);
    assert_eq!(requests(&root, "turn/start").len(), 2);
    let saved = Recovery::load(&path)?;
    assert_eq!(saved.turn.as_deref(), Some("t2"));
    assert_eq!(saved.cursor, "done2");
    Ok(())
}

#[tokio::test]
async fn muse_saved_tool_tail_after_background_reply_still_imports_catch_up() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let req = request(&root, "chat");
    let path = first_chat_turn(&root, &req).await?;
    reply(&root, "session/read", completed(&root, "done", "t"), &[]);
    reply(
        &root,
        "session/resume",
        resume_view(
            &root,
            "350",
            vec![
                agent_item("t", "agent", "reply one", "completed"),
                agent_item("bg", "bgItem", "Background hello", "completed"),
                tool_item("t", "cancelled", true),
            ],
            json!({"turnId":"bg","terminal":"completed"}),
            "idle",
            json!(null),
        ),
        &[],
    );
    page_reply(
        &root,
        vec![
            delta_ev(
                "session/branchChanged",
                json!({"sessionId":"chat","viewCursor":"341"}),
            ),
            delta_ev(
                "turn/started",
                json!({"sessionId":"chat","turnId":"bg","viewCursor":"342"}),
            ),
            delta_ev(
                "item/completed",
                json!({"sessionId":"chat","viewCursor":"343",
                    "item":agent_item("bg","bgItem","Background hello","completed")}),
            ),
            delta_ev(
                "turn/completed",
                json!({"sessionId":"chat","turnId":"bg","terminal":"completed","viewCursor":"344"}),
            ),
            delta_ev(
                "item/updated",
                json!({"sessionId":"chat","viewCursor":"345","item":tool_item("t","cancelled",true)}),
            ),
            delta_ev(
                "item/completed",
                json!({"sessionId":"chat","viewCursor":"346","item":tool_item("t","cancelled",true)}),
            ),
            delta_ev(
                "session/branchChanged",
                json!({"sessionId":"chat","viewCursor":"350"}),
            ),
        ],
        "350",
    );
    second_turn(&root, "reply two");
    let mut chat = RecordingChat::new();
    let out = execute(&req, "Next", false, Some(&mut chat)).await?;
    assert_eq!(out.text, "reply two");
    assert_eq!(chat.log, ["catch_up", "opened", "prompt_ready", "sent"]);
    assert_eq!(chat.messages.len(), 1);
    assert!(
        chat.messages[0][0].body().contains("Background hello"),
        "{}",
        chat.messages[0][0].body()
    );
    assert_eq!(requests(&root, "turn/start").len(), 2);
    let saved = Recovery::load(&path)?;
    assert_eq!(saved.turn.as_deref(), Some("t2"));
    assert_eq!(saved.cursor, "done2");
    Ok(())
}

#[tokio::test]
async fn muse_truncated_or_changed_saved_message_is_still_a_conflict() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let req = request(&root, "chat");
    let path = first_chat_turn(&root, &req).await?;
    reply(&root, "session/read", completed(&root, "done", "t"), &[]);

    // (a) The saved agentMessage itself is truncated.
    let mut truncated = agent_item("t", "agent", "reply one", "completed");
    truncated["truncated"] = json!(true);
    reply(
        &root,
        "session/resume",
        resume_view(
            &root,
            "341",
            vec![truncated],
            json!({"turnId":"t","terminal":"completed"}),
            "idle",
            json!(null),
        ),
        &[],
    );
    let mut chat = RecordingChat::new();
    let error = execute(&req, "Next", false, Some(&mut chat))
        .await
        .err()
        .unwrap();
    assert!(
        format!("{error:#}").contains("saved reply is incomplete"),
        "{error:#}"
    );
    assert!(format!("{error:#}").contains("/fresh"), "{error:#}");
    assert!(
        !chat.log.iter().any(|e| e == "prompt_ready"),
        "{:?}",
        chat.log
    );
    assert_eq!(requests(&root, "turn/start").len(), 1);
    assert_eq!(Recovery::load(&path)?.cursor, "done");

    // (b) A delta rewrites the saved turn's agentMessage.
    reply(
        &root,
        "session/resume",
        resume_view(
            &root,
            "341",
            vec![agent_item("t", "agent", "reply one", "completed")],
            json!({"turnId":"t","terminal":"completed"}),
            "idle",
            json!(null),
        ),
        &[],
    );
    page_reply(
        &root,
        vec![delta_ev(
            "item/updated",
            json!({"sessionId":"chat","viewCursor":"341",
                "item":agent_item("t","agent","rewritten","completed")}),
        )],
        "341",
    );
    let mut chat = RecordingChat::new();
    let error = execute(&req, "Next", false, Some(&mut chat))
        .await
        .err()
        .unwrap();
    assert!(
        format!("{error:#}").contains("saved turn was changed"),
        "{error:#}"
    );
    assert!(
        !chat.log.iter().any(|e| e == "prompt_ready"),
        "{:?}",
        chat.log
    );
    assert_eq!(requests(&root, "turn/start").len(), 1);
    assert_eq!(Recovery::load(&path)?.cursor, "done");

    // (c) A background agentMessage is truncated in the paged delta.
    reply(
        &root,
        "session/resume",
        resume_view(
            &root,
            "341",
            vec![agent_item("t", "agent", "reply one", "completed")],
            json!({"turnId":"t","terminal":"completed"}),
            "idle",
            json!(null),
        ),
        &[],
    );
    let mut bg_truncated = agent_item("bg", "bgItem", "Background hello", "completed");
    bg_truncated["truncated"] = json!(true);
    page_reply(
        &root,
        vec![delta_ev(
            "item/completed",
            json!({"sessionId":"chat","viewCursor":"341","item":bg_truncated}),
        )],
        "341",
    );
    let mut chat = RecordingChat::new();
    let error = execute(&req, "Next", false, Some(&mut chat))
        .await
        .err()
        .unwrap();
    assert!(
        format!("{error:#}").contains("Muse history is unavailable"),
        "{error:#}"
    );
    assert!(format!("{error:#}").contains("/fresh"), "{error:#}");
    assert!(
        !chat.log.iter().any(|e| e == "prompt_ready"),
        "{:?}",
        chat.log
    );
    assert_eq!(requests(&root, "turn/start").len(), 1);
    assert_eq!(Recovery::load(&path)?.cursor, "done");
    Ok(())
}

#[tokio::test]
async fn muse_background_reply_is_published_before_next_prompt() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let req = request(&root, "chat");
    first_chat_turn(&root, &req).await?;
    reply(&root, "session/read", completed(&root, "done", "t"), &[]);
    reply(
        &root,
        "session/resume",
        resume_view(
            &root,
            "348",
            vec![
                agent_item("t", "agent", "reply one", "completed"),
                agent_item("bg", "bgItem", "Background hello", "completed"),
            ],
            json!({"turnId":"bg","terminal":"completed"}),
            "idle",
            json!(null),
        ),
        &[],
    );
    page_reply(&root, background_reply_events(), "348");
    second_turn(&root, "reply two");
    let mut chat = RecordingChat::new();
    let out = execute(&req, "Next", false, Some(&mut chat)).await?;
    assert_eq!(out.text, "reply two");
    assert_eq!(chat.log, ["catch_up", "opened", "prompt_ready", "sent"]);
    assert_eq!(chat.messages.len(), 1);
    let main = &chat.messages[0][0];
    assert!(
        main.body().contains("Muse background update"),
        "{}",
        main.body()
    );
    assert!(main.body().contains("Background hello"), "{}", main.body());
    assert!(
        main.item_id()
            .is_some_and(|id| id.starts_with("muse-background:")),
        "{:?}",
        main.item_id()
    );
    assert_eq!(requests(&root, "turn/start").len(), 2);
    Ok(())
}

#[tokio::test]
async fn muse_foreign_activity_stops_before_submit() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let req = request(&root, "chat");
    let path = first_chat_turn(&root, &req).await?;
    reply(&root, "session/read", completed(&root, "done", "t"), &[]);
    reply(
        &root,
        "session/resume",
        resume_view(
            &root,
            "341",
            vec![agent_item("t", "agent", "reply one", "completed")],
            json!({"turnId":"foreign","terminal":"completed"}),
            "idle",
            json!(null),
        ),
        &[],
    );
    second_turn(&root, "reply two");
    page_reply(
        &root,
        vec![delta_ev(
            "item/completed",
            json!({"sessionId":"chat","viewCursor":"341","item":{"itemId":"fu","kind":"userMessage","turnId":"foreign","revision":1,"status":"completed","text":"foreign prompt"}}),
        )],
        "341",
    );
    let mut chat = RecordingChat::new();
    let error = execute(&req, "Next", false, Some(&mut chat))
        .await
        .err()
        .unwrap();
    assert!(format!("{error:#}").contains("/fresh"), "{error:#}");
    assert!(
        !chat.log.iter().any(|e| e == "prompt_ready"),
        "{:?}",
        chat.log
    );
    assert_eq!(requests(&root, "turn/start").len(), 1);
    assert_eq!(Recovery::load(&path)?.cursor, "done");
    page_reply(
        &root,
        vec![delta_ev(
            "turn/queued",
            json!({"sessionId":"chat","turnId":"foreign","viewCursor":"341"}),
        )],
        "341",
    );
    let error = execute(&req, "Next", false, Some(&mut chat))
        .await
        .err()
        .unwrap();
    assert!(format!("{error:#}").contains("queued"), "{error:#}");
    assert_eq!(requests(&root, "turn/start").len(), 1);
    Ok(())
}

#[tokio::test]
async fn muse_retracted_saved_reply_stops_ask_continuation() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let mut req = request(&root, "ask");
    req.harness_role = Some(HarnessRole::WorkflowAsk);
    turn(&root, "reply one");
    let mut first = RecordingChat::new();
    execute(&req, "Original", false, Some(&mut first)).await?;
    reply(&root, "session/read", completed(&root, "done", "t"), &[]);
    reply(
        &root,
        "session/resume",
        resume_view(
            &root,
            "341",
            vec![agent_item("t", "agent", "reply one", "failed")],
            json!({"turnId":"t","terminal":"failed"}),
            "idle",
            json!(null),
        ),
        &[],
    );
    page_reply(
        &root,
        vec![delta_ev(
            "session/branchChanged",
            json!({"sessionId":"chat","viewCursor":"341"}),
        )],
        "341",
    );
    let mut chat = RecordingChat::new();
    let error = match execute(&req, "different prompt", false, Some(&mut chat)).await {
        Ok(out) => panic!(
            "expected retracted failure, got success text={:?} starts={}",
            out.text,
            requests(&root, "turn/start").len()
        ),
        Err(error) => error,
    };
    assert!(format!("{error:#}").contains("/fresh"), "{error:#}");
    assert_eq!(requests(&root, "turn/start").len(), 1);
    Ok(())
}

#[tokio::test]
async fn muse_ask_background_reply_is_not_skipped() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let mut req = request(&root, "ask");
    req.harness_role = Some(HarnessRole::WorkflowAsk);
    turn(&root, "reply one");
    let mut first = RecordingChat::new();
    execute(&req, "Original", false, Some(&mut first)).await?;
    reply(&root, "session/read", completed(&root, "done", "t"), &[]);
    reply(
        &root,
        "session/resume",
        resume_view(
            &root,
            "348",
            vec![
                agent_item("t", "agent", "reply one", "completed"),
                agent_item("bg", "bgItem", "Background hello", "completed"),
            ],
            json!({"turnId":"bg","terminal":"completed"}),
            "idle",
            json!(null),
        ),
        &[],
    );
    page_reply(&root, background_reply_events(), "348");
    let mut chat = RecordingChat::new();
    let error = execute(&req, "different prompt", false, Some(&mut chat))
        .await
        .err()
        .unwrap();
    assert!(format!("{error:#}").contains("/fresh"), "{error:#}");
    assert!(chat.messages.is_empty());
    assert_eq!(requests(&root, "turn/start").len(), 1);
    Ok(())
}

#[tokio::test]
async fn muse_rewritten_or_unavailable_saved_history_is_conflict() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let req = request(&root, "chat");
    let path = first_chat_turn(&root, &req).await?;
    reply(&root, "session/read", completed(&root, "done", "t"), &[]);

    reply(
        &root,
        "session/resume",
        resume_view(
            &root,
            "341",
            vec![agent_item("t", "agent", "rewritten", "completed")],
            json!({"turnId":"t","terminal":"completed"}),
            "idle",
            json!(null),
        ),
        &[],
    );
    let mut chat = RecordingChat::new();
    let error = execute(&req, "Next", false, Some(&mut chat))
        .await
        .err()
        .unwrap();
    assert!(format!("{error:#}").contains("changed"), "{error:#}");
    assert!(format!("{error:#}").contains("/fresh"), "{error:#}");
    assert_eq!(Recovery::load(&path)?.cursor, "done");

    let mut missing = completed(&root, "done", "t");
    missing.as_object_mut().unwrap().remove("history");
    reply(&root, "session/resume", missing, &[]);
    let error = execute(&req, "Next", false, Some(&mut chat))
        .await
        .err()
        .unwrap();
    assert!(format!("{error:#}").contains("/fresh"), "{error:#}");

    reply(
        &root,
        "session/resume",
        resume_view(
            &root,
            "341",
            vec![agent_item("t", "agent", "reply one", "completed")],
            json!({"turnId":"t","terminal":"completed"}),
            "idle",
            json!(null),
        ),
        &[],
    );
    page_reply(
        &root,
        vec![delta_ev(
            "session/futureThing",
            json!({"sessionId":"chat","viewCursor":"341"}),
        )],
        "341",
    );
    let error = execute(&req, "Next", false, Some(&mut chat))
        .await
        .err()
        .unwrap();
    assert!(
        format!("{error:#}").contains("unaccounted event"),
        "{error:#}"
    );
    page_reply(
        &root,
        vec![delta_ev(
            "item/completed",
            json!({"sessionId":"chat","viewCursor":"341",
                "item":agent_item("t","agent","rewritten","completed")}),
        )],
        "341",
    );
    let error = execute(&req, "Next", false, Some(&mut chat))
        .await
        .err()
        .unwrap();
    assert!(
        format!("{error:#}").contains("saved turn was changed"),
        "{error:#}"
    );
    assert_eq!(requests(&root, "turn/start").len(), 1);
    assert!(!chat.log.iter().any(|event| event == "prompt_ready"));
    Ok(())
}

#[tokio::test]
async fn muse_blocked_background_turn_is_not_answered() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let req = request(&root, "chat");
    first_chat_turn(&root, &req).await?;
    reply(&root, "session/read", completed(&root, "done", "t"), &[]);
    let mut pending = resume_view(
        &root,
        "341",
        vec![agent_item("t", "agent", "reply one", "completed")],
        json!({"turnId":"t","terminal":"completed"}),
        "running",
        json!("bg"),
    );
    pending["pendingRequests"] = json!([{"kind":"approval","approvalId":"a"}]);
    reply(&root, "session/resume", pending, &[]);
    let mut chat = RecordingChat::new();
    let error = execute(&req, "Next", false, Some(&mut chat))
        .await
        .err()
        .unwrap();
    assert!(
        format!("{error:#}").contains("waiting for input"),
        "{error:#}"
    );
    assert_eq!(requests(&root, "turn/start").len(), 1);

    reply(
        &root,
        "session/resume",
        resume_view(
            &root,
            "341",
            vec![agent_item("t", "agent", "reply one", "completed")],
            json!({"turnId":"t","terminal":"completed"}),
            "running",
            json!("bg"),
        ),
        &[
            json!({"jsonrpc":"2.0","id":99,"method":"approval/request","params":{"sessionId":"chat","turnId":"bg","viewCursor":"341"}}),
        ],
    );
    let error = execute(&req, "Next", false, Some(&mut chat))
        .await
        .err()
        .unwrap();
    assert!(
        format!("{error:#}").contains("waiting for input"),
        "{error:#}"
    );
    assert!(
        !chat.log.iter().any(|e| e == "prompt_ready"),
        "{:?}",
        chat.log
    );
    assert!(requests(&root, "approval/decide").is_empty());
    assert_eq!(requests(&root, "turn/start").len(), 1);
    Ok(())
}

#[tokio::test]
async fn muse_catch_up_retry_does_not_duplicate() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let req = request(&root, "chat");
    let path = first_chat_turn(&root, &req).await?;
    reply(&root, "session/read", completed(&root, "done", "t"), &[]);
    reply(
        &root,
        "session/resume",
        resume_view(
            &root,
            "348",
            vec![
                agent_item("t", "agent", "reply one", "completed"),
                agent_item("bg", "bgItem", "Background hello", "completed"),
            ],
            json!({"turnId":"bg","terminal":"completed"}),
            "idle",
            json!(null),
        ),
        &[],
    );
    page_reply(&root, background_reply_events(), "348");
    second_turn(&root, "reply two");
    let mut chat = RecordingChat::new();
    chat.fail_catch_up_once = true;
    // First attempt records the import, then fails before the watermark
    // can advance. Cloning its written set into the retry stands in for
    // the durable transcript dedup the real host performs by identity.
    assert!(execute(&req, "Next", false, Some(&mut chat)).await.is_err());
    assert_eq!(Recovery::load(&path)?.cursor, "done");
    let before = chat.messages.len();
    let mut dedup = RecordingChat::new();
    dedup.written.clone_from(&chat.written);
    dedup.messages.clone_from(&chat.messages);
    let out = execute(&req, "Next", false, Some(&mut dedup)).await?;
    assert_eq!(out.text, "reply two");
    assert_eq!(dedup.messages.len(), before);
    assert_eq!(requests(&root, "turn/start").len(), 2);
    Ok(())
}

#[tokio::test]
async fn muse_retry_after_saved_watermark_does_not_repeat_catch_up() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let req = request(&root, "chat");
    let path = first_chat_turn(&root, &req).await?;
    reply(&root, "session/read", completed(&root, "done", "t"), &[]);
    reply(
        &root,
        "session/resume",
        resume_view(
            &root,
            "348",
            vec![
                agent_item("t", "agent", "reply one", "completed"),
                agent_item("bg", "bgItem", "Background hello", "completed"),
            ],
            json!({"turnId":"bg","terminal":"completed"}),
            "idle",
            json!(null),
        ),
        &[],
    );
    page_reply(&root, background_reply_events(), "348");
    second_turn(&root, "reply two");
    let mut chat = RecordingChat::new();
    chat.fail_prompt_ready_once = true;
    assert!(execute(&req, "Next", false, Some(&mut chat)).await.is_err());
    assert_eq!(Recovery::load(&path)?.cursor, "348");
    assert_eq!(chat.messages.len(), 1);
    let out = execute(&req, "Next", false, Some(&mut chat)).await?;
    assert_eq!(out.text, "reply two");
    assert_eq!(chat.messages.len(), 1);
    assert_eq!(requests(&root, "turn/start").len(), 2);
    Ok(())
}

#[tokio::test]
async fn muse_cancellation_during_attach_never_starts_turn() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let req = request(&root, "chat");
    first_chat_turn(&root, &req).await?;
    reply(&root, "session/read", completed(&root, "done", "t"), &[]);
    reply(
        &root,
        "session/resume",
        resume_view(
            &root,
            "341",
            vec![agent_item("t", "agent", "reply one", "completed")],
            json!({"turnId":"t","terminal":"completed"}),
            "running",
            json!("bg"),
        ),
        &[],
    );
    let token = req.execution.control.cancellation_token.clone();
    let root2 = root.clone();
    let handle = tokio::spawn(async move {
        let mut chat = RecordingChat::new();
        let result = execute(&req, "Next", false, Some(&mut chat)).await;
        (result, chat.log)
    });
    let requests_path = root2.join(".git/muse-fixture/requests");
    let mut attached = false;
    for _ in 0..200 {
        if requests_path.try_exists().unwrap_or(false)
            && fs::read_to_string(&requests_path)
                .unwrap_or_default()
                .contains("session/resume")
        {
            attached = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(attached, "resume never reached");
    token.cancel();
    let (result, log) = tokio::time::timeout(Duration::from_secs(20), handle)
        .await
        .expect("execute hung after cancellation")
        .unwrap();
    let error = result.err().unwrap();
    assert!(format!("{error:#}").contains("cancelled"), "{error:#}");
    assert!(!log.iter().any(|e| e == "prompt_ready"), "{log:?}");
    assert_eq!(requests(&root, "turn/start").len(), 1);
    Ok(())
}

#[tokio::test]
async fn image_history_muse_fragment_and_correction_recover_only_the_final_revision() -> Result<()>
{
    let (_dir, root) = crate::test_support::temp_git_repo();
    let mut req = request(&root, "ask");
    req.output_format = StepArtifactFormat::Markdown;
    let (store, chart) = crate::tui::image_history::tests::execution(&root, "ask");
    req.execution.output.images = Some(store.clone());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    req.execution.output.event_sender = Some(tx);
    let item = |rev, text: &str, status| {
        json!({"turnId":"t","kind":"agentMessage","messagePhase":"finalAnswer",
            "itemId":"agent","revision":rev,"text":text,"status":status})
    };
    let first = format!("Draft {chart}\n\n");
    reply(
        &root,
        "turn/start",
        json!({"commandId":"$command","turnId":"t",
            "status":"accepted","startedNewTurn":true,"disposition":"started"}),
        &[
            json!({"jsonrpc":"2.0","method":"item/started","params":{"sessionId":"chat",
                "item":item(1, "", "running")}}),
            json!({"jsonrpc":"2.0","method":"item/delta","params":{"sessionId":"chat",
                "turnId":"t","itemId":"agent","delta":&first[..12]}}),
            json!({"jsonrpc":"2.0","method":"item/delta","params":{"sessionId":"chat",
                "turnId":"t","itemId":"agent","delta":&first[12..]}}),
            json!({"jsonrpc":"2.0","method":"item/completed","params":{"sessionId":"chat",
                "item":item(2, &first, "completed")}}),
            json!({"jsonrpc":"2.0","method":"item/completed","params":{"sessionId":"chat",
                "item":item(3, "Correction", "completed")}}),
            json!({"jsonrpc":"2.0","method":"item/delta","params":{"sessionId":"chat",
                "turnId":"t","itemId":"agent","delta":first}}),
            json!({"jsonrpc":"2.0","method":"turn/completed","params":{"sessionId":"chat",
                "turnId":"t","terminal":"completed","viewCursor":"done"}}),
        ],
    );
    let adapters = HarnessAdapterMap::real();
    assert_eq!(adapters.execute(req.clone()).await?.stdout, "Correction");
    let mut ids = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if let HarnessStreamEvent::SemanticTranscript { event, .. } = event {
            assert!(!event.body().contains("base64"));
            ids.extend(crate::tui::image_history::reference(&event));
        }
    }
    assert_eq!(ids.len(), 1);
    assert!(store.resolve(ids[0]).is_ok());
    assert!(store.metadata(ids)?.is_empty());
    assert_eq!(adapters.execute(req).await?.stdout, "Correction");
    while let Ok(event) = rx.try_recv() {
        if let HarnessStreamEvent::SemanticTranscript { event, .. } = event {
            assert!(crate::tui::image_history::reference(&event).is_none());
        }
    }
    Ok(())
}

#[tokio::test]
async fn muse_inline_resume_confirms_unchanged_saved_effort_but_not_changed_or_fresh() -> Result<()>
{
    let (_dir, root) = crate::test_support::temp_git_repo();
    let mut req = request(&root, "chat");
    req.options.effort = Some("max".into());
    turn(&root, "reply one");
    let mut chat = TestChat(&root, vec![]);
    execute(&req, "First", false, Some(&mut chat)).await?;
    let item = agent_item("t", "agent", "reply one", "completed");
    let inline = resume_view(
        &root,
        "done",
        vec![item],
        json!({"turnId":"t","terminal":"completed"}),
        "idle",
        json!(null),
    );
    reply(&root, "session/read", completed(&root, "done", "t"), &[]);
    reply(&root, "session/resume", inline, &[]);
    second_turn(&root, "reply two");
    let out = execute(&req, "Next", false, Some(&mut chat)).await?;
    assert_eq!(out.text, "reply two");
    assert_eq!(out.actual.effort.as_deref(), Some("max"));
    assert_eq!(requests(&root, "session/setReasoningEffort").len(), 2);
    assert_eq!(requests(&root, "turn/start").len(), 2);

    let (_dir, root) = crate::test_support::temp_git_repo();
    let mut req = request(&root, "chat");
    req.options.effort = Some("max".into());
    turn(&root, "reply one");
    let mut chat = TestChat(&root, vec![]);
    execute(&req, "First", false, Some(&mut chat)).await?;
    let item = agent_item("t", "agent", "reply one", "completed");
    reply(&root, "session/read", completed(&root, "done", "t"), &[]);
    reply(
        &root,
        "session/resume",
        resume_view(
            &root,
            "done",
            vec![item],
            json!({"turnId":"t","terminal":"completed"}),
            "idle",
            json!(null),
        ),
        &[],
    );
    reply(
        &root,
        "session/setReasoningEffort",
        json!({"commandId":"$command","status":"accepted"}),
        &[],
    );
    let mut changed = req.clone();
    changed.options.effort = Some("high".into());
    let error = execute(&changed, "Next", false, Some(&mut chat))
        .await
        .err()
        .unwrap();
    assert!(
        format!("{error:#}").contains("Muse effort not confirmed"),
        "{error:#}"
    );
    assert_eq!(requests(&root, "turn/start").len(), 1);

    let (_dir, root) = crate::test_support::temp_git_repo();
    let mut req = request(&root, "chat");
    req.options.effort = Some("max".into());
    reply(
        &root,
        "session/setReasoningEffort",
        json!({"commandId":"$command","status":"accepted"}),
        &[],
    );
    let mut chat = TestChat(&root, vec![]);
    let error = execute(&req, "First", false, Some(&mut chat))
        .await
        .err()
        .unwrap();
    assert!(
        format!("{error:#}").contains("Muse effort not confirmed"),
        "{error:#}"
    );
    assert!(requests(&root, "turn/start").is_empty());
    Ok(())
}

#[tokio::test]
async fn muse_drain_background_reads_inline_history_and_preserves_snapshot_effort() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let mut req = request(&root, "chat");
    req.options.effort = Some("max".into());
    turn(&root, "reply one");
    let mut chat = TestChat(&root, vec![]);
    execute(&req, "First", false, Some(&mut chat)).await?;
    let item = agent_item("t", "agent", "reply one", "completed");
    let mut running = resume_view(
        &root,
        "done",
        vec![item.clone()],
        json!({"turnId":"t","terminal":"completed"}),
        "running",
        json!("bg"),
    );
    running["history"] = json!({
        "mode":"snapshot",
        "items":null,
        "snapshot":{
            "schemaVersion":1,
            "viewCursor":"done",
            "state":{
                "items":[item.clone()],
                "reasoningEffort":{"reasoningEffort":"max","source":"user"}
            }
        }
    });
    reply(
        &root,
        "session/read",
        resume_view(
            &root,
            "done",
            vec![item],
            json!({"turnId":"t","terminal":"completed"}),
            "idle",
            json!(null),
        ),
        &[],
    );
    reply(
        &root,
        "session/resume",
        running,
        &[delta_ev(
            "turn/completed",
            json!({"sessionId":"chat","turnId":"bg","terminal":"completed","viewCursor":"done-a4"}),
        )],
    );
    second_turn(&root, "reply two");
    let inserted = requests(&root, "session/setReasoningEffort").len();
    let out = execute(&req, "Next", false, Some(&mut chat)).await?;
    assert_eq!(out.text, "reply two");
    assert_eq!(out.actual.effort.as_deref(), Some("max"));
    assert_eq!(
        requests(&root, "session/setReasoningEffort").len(),
        inserted
    );
    let reads = requests(&root, "session/read");
    assert_eq!(
        reads.last().unwrap()["params"]["excludeItems"],
        json!(false),
        "{reads:?}"
    );
    Ok(())
}

#[tokio::test]
async fn muse_drain_background_observes_effort_change_before_configure() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let mut req = request(&root, "chat");
    req.options.effort = Some("max".into());
    turn(&root, "reply one");
    let mut chat = TestChat(&root, vec![]);
    execute(&req, "First", false, Some(&mut chat)).await?;
    let item = agent_item("t", "agent", "reply one", "completed");
    let mut running = resume_view(
        &root,
        "done",
        vec![item.clone()],
        json!({"turnId":"t","terminal":"completed"}),
        "running",
        json!("bg"),
    );
    running["history"] = json!({
        "mode":"snapshot",
        "items":null,
        "snapshot":{
            "schemaVersion":1,
            "viewCursor":"done",
            "state":{
                "items":[item.clone()],
                "reasoningEffort":{"reasoningEffort":"max","source":"user"}
            }
        }
    });
    // Simulate Muse lowering the session's standing effort during the background turn.
    std::fs::write(root.join(".git/muse-fixture/reasoning-effort"), "low")?;
    reply(
        &root,
        "session/read",
        resume_view(
            &root,
            "done",
            vec![item],
            json!({"turnId":"t","terminal":"completed"}),
            "idle",
            json!(null),
        ),
        &[],
    );
    reply(
        &root,
        "session/resume",
        running,
        &[
            delta_ev(
                "session/reasoningEffortChanged",
                json!({"sessionId":"chat","reasoningEffort":"low","viewCursor":"done-a3"}),
            ),
            delta_ev(
                "turn/completed",
                json!({"sessionId":"chat","turnId":"bg","terminal":"completed","viewCursor":"done-a4"}),
            ),
        ],
    );
    second_turn(&root, "reply two");
    let before = requests(&root, "session/setReasoningEffort").len();
    let out = execute(&req, "Next", false, Some(&mut chat)).await?;
    assert_eq!(out.text, "reply two");
    assert_eq!(out.actual.effort.as_deref(), Some("max"));
    assert_eq!(
        requests(&root, "session/setReasoningEffort").len(),
        before + 1
    );
    Ok(())
}
