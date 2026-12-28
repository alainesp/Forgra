use super::*;
use crate::artifacts::{TaskKind, TaskMetadata};
use crate::git::run_git_status_at;
use crate::harness_adapters::{
    HarnessAdapterMap, HarnessExecution, HarnessLiveAnswer, HarnessRequest, HarnessStreamEvent,
    approval,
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

fn requests(root: &Utf8Path, method: &str) -> Vec<Value> {
    fs::read_to_string(root.join(".git/muse-fixture/requests"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|v| v["method"] == method)
        .collect()
}

fn grant_shell(root: &Utf8Path) -> Result<()> {
    use crate::muse_trust::{Action, Scope, update};
    update(root, Action::Grant, Some(Scope::UnsandboxedShell))?;
    Ok(())
}

fn writable(req: &mut HarnessRequest, role: HarnessRole) {
    req.harness_role = Some(role);
    req.mode = StepMode::Mutating;
    req.permission = PermissionPosture::WorkspaceWrite;
}

#[tokio::test]
async fn muse_launch_arguments_follow_role_and_repository() -> Result<()> {
    use crate::muse_trust::{Action, Scope, update};
    use HarnessRole::*;
    let (_dir, root) = crate::test_support::temp_git_repo();
    let (_other, outside) = crate::test_support::temp_utf8_dir();
    let restricted = "serve --disable-sandbox --disable-write --disable-shell";
    let write_args = "serve --disable-sandbox";
    for (dir, step, role, expected) in [
        (&outside, "review", WorkflowReview, restricted),
        (&root, "ask", WorkflowAsk, restricted),
        (&root, "plan", WorkflowPlan, restricted),
        (&root, "classification", Classification, restricted),
        (&root, "diagnostic", WorkflowImplement, restricted),
        (
            &root,
            "review",
            ReviewHigh,
            "serve --disable-sandbox --disable-write",
        ),
        (&root, "implement", WorkflowImplement, write_args),
        (&root, "refactor", Refactor, write_args),
        (
            &root,
            "queue_conflict_resolution",
            ConflictResolution,
            write_args,
        ),
    ] {
        let mut req = request(dir, step);
        req.execution.workspace.muse_recovery = None;
        req.harness_role = Some(role);
        if matches!(role, WorkflowImplement | Refactor | ConflictResolution) {
            writable(&mut req, role);
        }
        req.execution.workspace.diagnostic = step == "diagnostic";
        turn(dir, "ok");
        let path = dir.join(".git/muse-fixture/launches");
        if expected != restricted {
            let before = fs::read(&path)?;
            let error = execute(&req, step, false, None).await.err().unwrap();
            assert!(error.to_string().contains("grant unsandboxed-shell"));
            assert_eq!(fs::read(&path)?, before);
            grant_shell(dir)?;
        }
        let result = execute(&req, step, false, None).await?;
        let audit = result.actual.approval.unwrap();
        assert!(audit.provider_sandbox.unwrap().contains("sandbox disabled"));
        assert_eq!(audit.reason.is_some(), expected != restricted);
        assert_eq!(
            fs::read_to_string(path)?.lines().last(),
            Some(expected),
            "{step}"
        );
        if expected != restricted {
            update(dir, Action::Revoke, Some(Scope::UnsandboxedShell))?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn muse_shell_rejects_grants_from_an_unrelated_repository() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let (_other, target) = crate::test_support::temp_git_repo();
    grant_shell(&target)?;
    for role in [HarnessRole::WorkflowReview, HarnessRole::WorkflowImplement] {
        let mut req = request(&root, "review");
        req.harness_role = Some(role);
        if role == HarnessRole::WorkflowImplement {
            req.step_id = "implement".into();
            writable(&mut req, role);
        }
        req.execution.workspace.catalog_root = Some(target.clone());
        assert!(crate::muse_trust::missing(&req, false).is_err());
        let error = execute(&req, "test", false, None).await.err().unwrap();
        assert!(error.to_string().contains("repository changed"));
    }
    assert!(!root.join(".git/muse-fixture/launches").exists());
    Ok(())
}

#[tokio::test]
async fn muse_usage_probe_launches_restricted_ephemeral_host() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let (_fixture, exe) = crate::test_support::muse_fixture()?;
    let script = root.join(".git/muse-fixture");
    fs::create_dir(&script)?;
    let mut init = fixture::initialize(fixture::RELEASE_155, "ephemeral");
    init["sandboxAvailability"] = json!("unavailable");
    reply(&root, "initialize", init, &[]);
    reply(&root, "usage/read", json!({}), &[]);
    let mut stage = Stage::Startup;
    restricted_probe(&exe, root.as_std_path(), &mut stage, usage_probe).await?;
    assert_eq!(
        fs::read_to_string(script.join("launches"))?.trim(),
        "serve --disable-sandbox --no-session-log --disable-write --disable-shell"
    );
    assert_eq!(requests(&root, "usage/read").len(), 1);
    assert!(requests(&root, "session/start").is_empty());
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

#[tokio::test]
async fn muse_same_attempt_repairs_and_clarifications_are_distinct() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    grant_shell(&root)?;
    let mut req = request(&root, "queue_conflict_resolution");
    writable(&mut req, HarnessRole::ConflictResolution);
    let adapters = HarnessAdapterMap::real();
    turn(&root, "invalid");
    assert!(adapters.execute(req.clone()).await?.output.is_none());
    turn(&root, r#"{"ok":true}"#);
    let repaired = crate::structured_output::execute_direct_v2::<Value, _>(
        &adapters,
        req.clone(),
        &req.prompt,
        |_| Ok(()),
    )
    .await?;
    assert_eq!(repaired.parsed["ok"], true);
    req.prompt
        .push_str("\nLatest explicit user answer: keep both");
    adapters.execute(req.clone()).await?;
    adapters.execute(req).await?;
    let calls = requests(&root, "turn/start");
    assert_eq!(calls.len(), 3);
    assert_ne!(
        calls[0]["params"]["commandId"],
        calls[1]["params"]["commandId"]
    );
    assert!(
        calls[2]["params"]["input"][0]["text"]
            .as_str()
            .unwrap()
            .contains("keep both")
    );
    Ok(())
}

#[tokio::test]
async fn muse_resolver_and_parent_keep_separate_recovery_records() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    grant_shell(&root)?;
    let (_owner, target) = crate::test_support::temp_utf8_dir();
    let task = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &task)?;
    for (resolver, parent) in [
        ("implement_preflight_conflict_resolution", "implement"),
        ("git_conflict_resolution", "git"),
    ] {
        let mut req = request(&root, resolver);
        writable(&mut req, HarnessRole::ConflictResolution);
        req.execution.workspace.muse_recovery =
            Recovery::task(req.harness, &store, resolver, false);
        turn(&root, "resolved");
        execute(&req, "resolve", false, None).await?;
        assert!(Recovery::continuing(&store, resolver, &root)?);
        assert!(!Recovery::continuing(&store, parent, &root)?);
        let mut req = request(&root, parent);
        if parent == "implement" {
            writable(&mut req, HarnessRole::WorkflowImplement);
        }
        req.execution.workspace.muse_recovery = Recovery::task(req.harness, &store, parent, false);
        turn(&root, parent);
        assert_eq!(execute(&req, parent, false, None).await?.text, parent);
        assert!(Recovery::continuing(&store, resolver, &root)?);
        assert!(Recovery::continuing(&store, parent, &root)?);
    }
    Ok(())
}

#[tokio::test]
async fn muse_completed_write_requires_unchanged_edits_index_and_head() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    grant_shell(&root)?;
    let mut req = request(&root, "implement");
    writable(&mut req, HarnessRole::WorkflowImplement);
    turn(&root, "implemented");
    let tracked = root.join("README.md");
    let new_file = root.join("new.txt");
    fs::write(&tracked, "edited")?;
    fs::write(&new_file, "new")?;
    let run = || execute(&req, "implement", false, None);
    run().await?;
    let path = &req.execution.workspace.muse_recovery.as_ref().unwrap().path;
    let mut saved = Recovery::load(path)?;
    saved.policy.unsandboxed = false;
    saved.result.as_mut().unwrap().actual.approval = Some(saved.policy.audit());
    saved.save()?;
    let original = fs::read(path)?;
    use crate::muse_trust::{Action, Scope, update};
    update(&root, Action::Revoke, Some(Scope::UnsandboxedShell))?;
    assert!(run().await.is_err());
    grant_shell(&root)?;
    // Reuse is local even if a new host could not start.
    fs::write(root.join(".git/muse-fixture/reject-flag"), "")?;
    let replay = run().await?;
    assert_eq!(replay.text, "implemented");
    assert_eq!(replay.actual.approval, Some(saved.policy.audit()));
    assert_eq!(fs::read(path)?, original);
    assert!(requests(&root, "session/resume").is_empty());
    assert!(execute(&req, "other prompt", false, None).await.is_err());
    fs::write(&new_file, "changed")?;
    assert!(run().await.is_err());
    fs::write(&new_file, "new")?;
    fs::write(&tracked, "changed")?;
    assert!(run().await.is_err());
    fs::write(&tracked, "edited")?;
    run_git_status_at(&root, ["add", "README.md"])?;
    assert!(run().await.is_err());
    run_git_status_at(&root, ["restore", "--staged", "README.md"])?;
    run().await?;
    run_git_status_at(&root, ["commit", "--allow-empty", "-m", "advance"])?;
    assert!(run().await.is_err());
    assert_eq!(requests(&root, "turn/start").len(), 1);
    assert_eq!(requests(&root, "initialize").len(), 1);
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
async fn muse_saved_markdown_plan_accepts_free_text_and_choices() -> Result<()> {
    for (question, notes, expected) in [
        ("What name should we use?", Some("Harbor"), "Harbor"),
        (
            "Which color should we use?\n\nA. Green\nB. Blue",
            None,
            "Green",
        ),
    ] {
        let (_dir, root) = crate::test_support::temp_git_repo();
        let req = request(&root, "plan");
        turn(&root, question);
        let q = execute(&req, "Plan", true, None).await?.question.unwrap();
        let path = &req.execution.workspace.muse_recovery.as_ref().unwrap().path;
        let token = crate::acp::question_request_token(&q.question).unwrap();
        let answer = |text: Option<&str>| {
            Recovery::answer(
                path,
                &q.question,
                &json!({"acpRequest":token,"index":1,"notes":text}),
            )
        };
        if notes.is_some() {
            assert!(answer(Some("  ")).is_err());
            assert!(answer(Some("api_key=supersecret")).is_err());
            assert!(Recovery::load(path)?.pending.unwrap().answer.is_none());
        }
        answer(notes)?;
        let mut legacy = Recovery::load(path)?;
        legacy.policy.unsandboxed = false;
        legacy.save()?;
        reply(&root, "session/resume", completed(&root, "done", "t"), &[]);
        turn(&root, "<forgra_plan>Decided</forgra_plan>");
        assert_eq!(execute(&req, "Plan", true, None).await?.text, "Decided");
        let calls = requests(&root, "turn/start");
        assert_eq!(calls.len(), 2);
        assert!(
            calls[1]["params"]["input"][0]["text"]
                .as_str()
                .unwrap()
                .contains(expected)
        );
        assert!(!fs::read_to_string(path)?.contains(expected));
        assert!(Recovery::load(path)?.policy.unsandboxed);
    }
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
    fn verify_permissions(&self) -> Result<()> {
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
async fn muse_sandboxed_shell_chat_needs_handoff_even_with_matching_grants() -> Result<()> {
    use crate::muse_trust::{Action, Scope, update};
    let (_dir, root) = crate::test_support::temp_git_repo();
    grant_shell(&root)?;
    update(&root, Action::Grant, Some(Scope::Chat))?;
    let mut req = request(&root, "chat");
    writable(&mut req, HarnessRole::WorkflowImplement);
    turn(&root, "reply");
    let mut chat = TestChat(&root, vec![]);
    execute(&req, "First", false, Some(&mut chat)).await?;
    let path = &req.execution.workspace.muse_recovery.as_ref().unwrap().path;
    assert!(!Recovery::needs_handoff(path, &req)?);
    let mut legacy = Recovery::load(path)?;
    legacy.policy.unsandboxed = false;
    legacy.save()?;
    assert!(Recovery::needs_handoff(path, &req)?);
    assert!(execute(&req, "Next", false, Some(&mut chat)).await.is_err());
    assert!(requests(&root, "session/resume").is_empty());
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
    fn verify_permissions(&self) -> Result<()> {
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

struct PendingChat {
    answers: bool,
}

#[async_trait::async_trait]
impl Chat for PendingChat {
    fn stream(&mut self, _: HarnessStreamEvent) -> Result<()> {
        Ok(())
    }
    fn approval(&mut self, _: approval::Resolution) -> Result<()> {
        Ok(())
    }
    fn verify_permissions(&self) -> Result<()> {
        Ok(())
    }
    async fn opened(&mut self, _: &str) -> Result<()> {
        Ok(())
    }
    async fn sent(&mut self) -> Result<()> {
        Ok(())
    }
    async fn question(&mut self, q: HarnessUserQuestion) -> Result<HarnessLiveAnswer> {
        if !self.answers {
            anyhow::bail!("simulated unanswered question");
        }
        let token = crate::acp::question_request_token(&q.question).unwrap();
        Ok(HarnessLiveAnswer {
            selected_index: 0,
            selected_indices: vec![],
            notes: None,
            answer: json!({"acpRequest":token,"index":1}),
        })
    }
    async fn delivery(&mut self, _: Uuid, _: crate::acp::Delivery) -> Result<()> {
        Ok(())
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
        "providerId":"meta","activeTurnId":active,"status":status,"approvalMode":{"mode":"onRequest"}},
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
async fn muse_pending_turn_recovers_with_truncated_tool_output() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let req = request(&root, "chat");
    let path = req
        .execution
        .workspace
        .muse_recovery
        .as_ref()
        .unwrap()
        .path
        .clone();
    let approval = json!({"sessionId":"chat","turnId":"t","approvalId":"a","toolName":"read",
        "currentRequirementId":{"approvalId":"a","sourceIndex":0},
        "availableChoices":[{"scope":"once","choiceId":"once","decision":"approved","label":"Once"}]});
    reply(
        &root,
        "turn/start",
        json!({"commandId":"$command","turnId":"t","status":"accepted",
            "startedNewTurn":true,"disposition":"started"}),
        &[json!({"jsonrpc":"2.0","id":99,"method":"approval/request","params":approval})],
    );
    reply(&root, "turn/interrupt", json!({}), &[]);
    let mut unanswered = PendingChat { answers: false };
    assert!(
        execute(&req, "First", false, Some(&mut unanswered))
            .await
            .is_err()
    );
    let saved = Recovery::load(&path)?;
    assert!(saved.pending.is_some());
    assert_eq!(saved.turn.as_deref(), Some("t"));

    let resume_with = |agent_truncated: bool| {
        let mut agent = agent_item("t", "agent", "recovered reply", "completed");
        agent["truncated"] = json!(agent_truncated);
        let mut view = resume_view(
            &root,
            "350",
            vec![tool_item("t", "completed", true), agent],
            json!({"turnId":"prev","terminal":"completed"}),
            "running",
            json!("t"),
        );
        view["pendingRequests"] = json!([{"kind":"approval","approvalId":"a"}]);
        view
    };
    let setup = |agent_truncated: bool| {
        reply(&root, "session/read", completed(&root, "done", "t"), &[]);
        reply(&root, "session/resume", resume_with(agent_truncated), &[]);
        let mut page_agent = agent_item("t", "agent", "recovered reply", "completed");
        page_agent["truncated"] = json!(agent_truncated);
        page_reply(
            &root,
            vec![
                delta_ev(
                    "item/completed",
                    json!({"sessionId":"chat","viewCursor":"349",
                        "item":tool_item("t","completed",true)}),
                ),
                delta_ev(
                    "item/completed",
                    json!({"sessionId":"chat","viewCursor":"350","item":page_agent}),
                ),
            ],
            "350",
        );
        reply(
            &root,
            "approval/listPending",
            json!({"approvals":[approval.clone()]}),
            &[],
        );
        reply(
            &root,
            "approval/decide",
            json!({"commandId":"$command","status":"accepted","approvalId":"a"}),
            &[
                json!({"jsonrpc":"2.0","method":"turn/completed","params":{"sessionId":"chat",
                "turnId":"t","terminal":"completed","viewCursor":"351"}}),
            ],
        );
    };

    // A truncated agentMessage for the pending turn still fails.
    setup(true);
    let mut chat = PendingChat { answers: true };
    let error = execute(&req, "First", false, Some(&mut chat))
        .await
        .err()
        .unwrap();
    assert!(
        format!("{error:#}").contains("Truncated Muse history item"),
        "{error:#}"
    );
    assert!(requests(&root, "approval/decide").is_empty());

    // Truncated tool output alone recovers through the answered approval.
    setup(false);
    let out = execute(&req, "First", false, Some(&mut chat)).await?;
    assert_eq!(out.text, "recovered reply");
    assert_eq!(requests(&root, "approval/decide").len(), 1);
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

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn muse_queue_replaces_a_permission_then_retries_the_waiting_conflict() -> Result<()> {
    use crate::queue::{QueueExecutor, QueueItemStatus, QueueStore, enqueue_git_command};
    let (_dir, root) = crate::test_support::temp_git_repo();
    grant_shell(&root)?;
    let file = root.join("README.md");
    let branch = crate::git::run_git_at(&root, ["branch", "--show-current"])?;
    run_git_status_at(&root, ["checkout", "-b", "incoming"])?;
    fs::write(&file, "incoming\n")?;
    crate::test_support::commit_all(&root, "incoming");
    run_git_status_at(&root, ["checkout", branch.trim()])?;
    fs::write(&file, "target\n")?;
    crate::test_support::commit_all(&root, "target");
    let id = enqueue_git_command(&root, vec!["merge".into(), "incoming".into()], false)?;
    fs::write(
        root.join(".forgra/config.json"),
        json!({"harnesses":{"enabled":["muse"]},"roles":{"git_conflict_resolution":"native"},
            "harness_profiles":{"native":{"harness":"muse"}}})
        .to_string(),
    )?;
    fs::create_dir_all(root.join(".git/muse-fixture"))?;
    let permission = |stage: u8| {
        json!({"sessionId":"chat","turnId":"t","approvalId":"a","toolName":"read",
            "currentRequirementId":{"approvalId":"a","sourceIndex":stage},
            "availableChoices":[{"scope":"once","choiceId":"once","decision":"approved","label":"Once"}]})
    };
    let event =
        |stage| json!({"jsonrpc":"2.0","method":"approval/request","params":permission(stage)});
    reply(
        &root,
        "turn/start",
        json!({"commandId":"$command","turnId":"t","status":"accepted",
            "startedNewTurn":true,"disposition":"started"}),
        &[event(0)],
    );
    let executor = QueueExecutor::new(root.clone(), HarnessAdapterMap::real());
    let store = QueueStore::new(root.clone());
    let path = store.logs_dir().join(format!("{id}-muse.json"));
    let token = || -> Result<String> {
        let item = store.read_item(id)?;
        assert_eq!(
            item.status,
            QueueItemStatus::WaitingForUser,
            "{:?}",
            item.error
        );
        Ok(item.conflict_resolution.unwrap().muse_request.unwrap())
    };
    executor.drain().await?;
    let first = token()?;
    assert_eq!(
        fs::read_to_string(root.join(".git/muse-fixture/launches"))?.trim(),
        "serve --disable-sandbox"
    );
    assert!(store.confirm_item(id).is_err());
    store.answer_conflict_question(id, &json!({"museRequest":first,"index":1}).to_string())?;
    let saved = Recovery::load(&path)?;
    saved.verify_snapshot()?;
    let conflicted = fs::read(&file)?;
    fs::write(&file, "changed while waiting\n")?;
    assert!(saved.verify_snapshot().is_err());
    fs::write(&file, conflicted)?;

    reply(
        &root,
        "session/resume",
        json!({"session":{"sessionId":"chat","workspaceRoot":root,"createdByClient":{"name":"forgra"},
            "providerId":"meta","status":"running","activeTurnId":"t"},"viewCursor":"wait",
            "history":{"mode":"inline","items":[]},"pendingRequests":[{"kind":"approval","approvalId":"a"}]}),
        &[],
    );
    reply(
        &root,
        "view/page",
        json!({"events":[{"method":"approval/request",
        "params":{"sessionId":"chat","viewCursor":"wait"}}]}),
        &[],
    );
    reply(
        &root,
        "approval/listPending",
        json!({"approvals":[permission(0)]}),
        &[],
    );
    reply(
        &root,
        "approval/decide",
        json!({"commandId":"$command","status":"accepted","approvalId":"a"}),
        &[event(1)],
    );
    executor.drain().await?;
    assert_ne!(token()?, first);
    assert_eq!(requests(&root, "approval/decide").len(), 1);
    assert_eq!(requests(&root, "turn/start").len(), 1);
    store.retry_item(id)?;
    let item = store.read_item(id)?;
    assert_eq!(item.status, QueueItemStatus::Pending);
    let conflict = item.conflict_resolution.unwrap();
    assert!(conflict.muse_request.is_none() && conflict.pending_question.is_none());
    assert!(!path.exists());
    Ok(())
}

#[tokio::test]
async fn muse_revoked_shell_blocks_provider_answers_and_legacy_pending_turns() -> Result<()> {
    use crate::harness_adapters::HarnessExecutionControl;
    use crate::muse_trust::{Action, Scope, update};
    let (_dir, root) = crate::test_support::temp_git_repo();
    grant_shell(&root)?;
    let mut req = request(&root, "implement");
    writable(&mut req, HarnessRole::WorkflowImplement);
    let approval = json!({"sessionId":"chat","turnId":"t","approvalId":"a","toolName":"read",
        "currentRequirementId":{"approvalId":"a","sourceIndex":0},
        "availableChoices":[{"scope":"once","choiceId":"once","decision":"approved","label":"Once"}]});
    reply(
        &root,
        "turn/start",
        json!({"commandId":"$command","turnId":"t",
        "status":"accepted","startedNewTurn":true,"disposition":"started"}),
        &[json!({"jsonrpc":"2.0","id":99,"method":"approval/request","params":approval})],
    );
    reply(
        &root,
        "approval/listPending",
        json!({"approvals":[approval]}),
        &[],
    );
    reply(&root, "turn/interrupt", json!({}), &[]);
    let (events, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (answers, incoming) = std::sync::mpsc::channel();
    req.execution.output.event_sender = Some(events);
    req.execution.control.live_answer_receiver =
        Some(HarnessExecutionControl::live_answer_receiver(incoming));
    let revoke = async {
        while let Some(event) = rx.recv().await {
            if let HarnessStreamEvent::UserQuestion { batch, .. } = event {
                let token = crate::acp::question_request_token(&batch.first.question).unwrap();
                update(&root, Action::Revoke, Some(Scope::UnsandboxedShell)).unwrap();
                answers
                    .send(HarnessLiveAnswer {
                        selected_index: 0,
                        selected_indices: vec![],
                        notes: None,
                        answer: json!({"acpRequest":token, "index":1}),
                    })
                    .unwrap();
                break;
            }
        }
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(15), async {
        tokio::join!(execute(&req, "edit", false, None), revoke)
    })
    .await?;
    assert!(format!("{:#}", result.err().unwrap()).contains("unsandboxed-shell"));
    assert!(requests(&root, "turn/interrupt").is_empty());
    assert!(requests(&root, "approval/decide").is_empty());
    let path = &req.execution.workspace.muse_recovery.as_ref().unwrap().path;
    let mut saved = Recovery::load(path)?;
    assert!(saved.pending.as_ref().unwrap().submitted.is_none());
    saved.policy.unsandboxed = false;
    saved.save()?;
    let original = fs::read(path)?;
    grant_shell(&root)?;
    assert!(execute(&req, "edit", false, None).await.is_err());
    let mut retry = req.clone();
    let recovery = retry.execution.workspace.muse_recovery.as_mut().unwrap();
    recovery.fresh = true;
    let error = execute(&retry, "edit", false, None).await.err().unwrap();
    assert!(error.to_string().contains("owning TUI"));
    assert_eq!(requests(&root, "initialize").len(), 1);
    assert_eq!(fs::read(path)?, original);
    assert!(requests(&root, "session/resume").is_empty());
    assert_eq!(requests(&root, "turn/start").len(), 1);
    Ok(())
}

#[tokio::test]
async fn muse_approval_rechecks_index_after_live_decision() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    let req = request(&root, "chat");
    fs::write(root.join("README.md"), "unstaged")?;
    let approval = json!({"sessionId":"chat","turnId":"t","approvalId":"a","toolName":"read",
        "currentRequirementId":{"approvalId":"a","sourceIndex":0},
        "availableChoices":[{"scope":"once","choiceId":"one","decision":"approved","label":"Once"}]});
    reply(
        &root,
        "turn/start",
        json!({"commandId":"$command","turnId":"t",
        "status":"accepted","startedNewTurn":true,"disposition":"started"}),
        &[json!({"jsonrpc":"2.0","id":99,"method":"approval/request","params":approval})],
    );
    reply(
        &root,
        "approval/listPending",
        json!({"approvals":[approval]}),
        &[],
    );
    reply(&root, "turn/interrupt", json!({}), &[]);
    let error = execute(&req, "Read", false, Some(&mut TestChat(&root, vec![])))
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("workspace changed"), "{error:#}");
    assert!(requests(&root, "approval/decide").is_empty());
    let state = Recovery::load(&req.execution.workspace.muse_recovery.unwrap().path)?;
    assert!(state.pending.as_ref().unwrap().submitted.is_none());
    run_git_status_at(&root, ["restore", "--staged", "README.md"])?;
    state.verify_snapshot()?;
    fs::write(root.join("README.md"), "different unstaged content")?;
    assert!(state.verify_snapshot().is_err());
    Ok(())
}

#[tokio::test]
async fn muse_interrupted_workflow_requires_live_confirmation_for_a_fresh_session() -> Result<()> {
    use crate::harness_adapters::{ApprovalPolicy, HarnessExecutionControl, HarnessQuestionKind};
    use crate::muse_trust::{Action, Scope, update};
    let (_dir, root) = crate::test_support::temp_git_repo();
    crate::artifacts::write_json(
        crate::harness_config::config_path(&root),
        &json!({
            "roles":{"implement_high":"main"},
            "harness_profiles":{"main":{"harness":"muse","approval_policy":"full_access"}}
        }),
    )?;
    update(&root, Action::Grant, Some(Scope::WorkflowFullAccess))?;
    grant_shell(&root)?;
    let mut req = request(&root, "implement");
    writable(&mut req, HarnessRole::ImplementHigh);
    req.options.approval_policy = Some(ApprovalPolicy::FullAccess);
    let path = req
        .execution
        .workspace
        .muse_recovery
        .as_ref()
        .unwrap()
        .path
        .clone();
    // A cancelled turn was acknowledged but has no durable result.
    reply(
        &root,
        "turn/start",
        json!({"commandId":"$command","turnId":"t",
        "status":"accepted","startedNewTurn":true,"disposition":"started"}),
        &[
            json!({"jsonrpc":"2.0","method":"turn/completed","params":{"sessionId":"chat",
                "turnId":"t","terminal":"cancelled","viewCursor":"stopped"}}),
        ],
    );
    assert!(execute(&req, "original", false, None).await.is_err());
    let mut legacy: Value = read_json(&path)?;
    legacy["policy"]
        .as_object_mut()
        .unwrap()
        .remove("unsandboxed");
    legacy["session"] = json!("interrupted");
    write_json(&path, &legacy)?;
    let original = fs::read(&path)?;
    fs::write(root.join("README.md"), "kept")?;
    turn(&root, "implemented");
    req.execution.control.attempt += 1;
    assert!(execute(&req, "retry", false, None).await.is_err());
    let recovery = req.execution.workspace.muse_recovery.as_mut().unwrap();
    recovery.fresh = true;
    let err = execute(&req, "retry", false, None).await.err().unwrap();
    assert!(err.to_string().contains("owning TUI"));
    assert_eq!(requests(&root, "initialize").len(), 1);
    assert_eq!(fs::read(&path)?, original);

    let (events, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (answers, incoming) = std::sync::mpsc::channel();
    req.execution.output.event_sender = Some(events);
    req.execution.control.live_answer_receiver =
        Some(HarnessExecutionControl::live_answer_receiver(incoming));
    req.execution.control.muse_consent = true;
    for (index, revoke) in [(1, false), (0, true), (0, false)] {
        let recovery = req.execution.workspace.muse_recovery.as_mut().unwrap();
        recovery.fresh = index == 1 || revoke;
        let respond = async {
            let Some(HarnessStreamEvent::UserQuestion { batch, .. }) =
                tokio::time::timeout(Duration::from_secs(5), rx.recv())
                    .await
                    .unwrap()
            else {
                panic!()
            };
            let q = batch.first;
            assert_eq!(q.kind, HarnessQuestionKind::MuseConsent);
            assert_eq!(q.restored_indices, [1]);
            assert_eq!(q.options[0].label, "Retry in fresh session");
            assert_eq!(q.options[1].label, "Cancel");
            assert!(q.question.contains(crate::muse_trust::SHELL_WARNING));
            assert_eq!(requests(&root, "session/start").len(), 1);
            if revoke {
                update(&root, Action::Revoke, Some(Scope::UnsandboxedShell)).unwrap();
            }
            let token = crate::acp::question_request_token(&q.question).unwrap();
            for id in ["stale", token] {
                answers.send(HarnessLiveAnswer {
                    selected_index: index,
                    selected_indices: vec![],
                    notes: None,
                    answer: json!({"acpRequest":id,"index":index+1,"answer":q.options[index].label}),
                }).unwrap();
            }
        };
        let (result, ()) = tokio::join!(execute(&req, "retry", false, None), respond);
        if index == 1 || revoke {
            assert!(result.is_err());
            assert_eq!(fs::read(&path)?, original);
            assert_eq!(requests(&root, "turn/start").len(), 1);
            assert_eq!(requests(&root, "initialize").len(), 1);
            if revoke {
                grant_shell(&root)?;
            }
        } else {
            assert_eq!(result?.text, "implemented");
        }
    }
    assert!(requests(&root, "session/read").is_empty());
    assert!(requests(&root, "session/resume").is_empty());
    assert_eq!(requests(&root, "session/start").len(), 2);
    assert_eq!(requests(&root, "turn/start").len(), 2);
    let state = Recovery::load(&path)?;
    assert!(state.complete && state.session == "chat");
    assert!(state.policy.unsandboxed);
    assert_eq!(fs::read_to_string(root.join("README.md"))?, "kept");
    let history = fs::read_dir(path.parent().unwrap())?
        .map(|entry| entry.unwrap().path())
        .find(|p| p.extension().is_some_and(|e| e == "history"))
        .unwrap();
    assert_eq!(fs::read(history)?, original);
    Ok(())
}

#[tokio::test]
async fn muse_consent_workflow_waits_before_msp_and_rejects_stale_answers() -> Result<()> {
    use crate::harness_adapters::{ApprovalPolicy, HarnessExecutionControl};
    let (_config_dir, config) = crate::test_support::temp_git_repo();
    let worktree = crate::git::GitRepo::require(&config)?
        .acquire_pooled_worktree(Uuid::new_v4(), "implement_2")?;
    let root = worktree.join("project");
    crate::artifacts::write_json(
        crate::harness_config::config_path(&config),
        &json!({
            "roles":{"implement_medium":"main","git_conflict_resolution":"main"},
            "harness_profiles":{"main":{"harness":"muse","approval_policy":"full_access"}}
        }),
    )?;
    let mut req = request(&root, "implement_2");
    req.execution.workspace.workspace_writable_root = Some(worktree);
    req.execution.workspace.catalog_root = Some(config.clone());
    writable(&mut req, HarnessRole::WorkflowImplement);
    req.options.approval_policy = Some(ApprovalPolicy::FullAccess);
    turn(&root, "done");
    let (events, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (answers, incoming) = std::sync::mpsc::channel();
    req.execution.output.event_sender = Some(events);
    req.execution.control.live_answer_receiver =
        Some(HarnessExecutionControl::live_answer_receiver(incoming));
    assert!(execute(&req, "hello", false, None).await.is_err());
    assert!(rx.try_recv().is_err());
    req.execution.control.muse_consent = true;
    for index in [2, 1] {
        let respond = async {
            let Some(HarnessStreamEvent::UserQuestion { step_id, batch }) =
                tokio::time::timeout(Duration::from_secs(5), rx.recv())
                    .await
                    .unwrap()
            else {
                panic!()
            };
            assert_eq!(step_id, "implement_2");
            assert!(batch.first.question.contains("unsandboxed-shell"));
            assert!(batch.first.question.contains("workflow-full-access"));
            assert_eq!(batch.first.restored_indices, [1]);
            assert!(!root.join(".git/muse-fixture/requests").exists());
            assert!(!root.join(".git/muse-fixture/state.json").exists());
            let token = crate::acp::question_request_token(&batch.first.question).unwrap();
            for id in ["stale", token, token] {
                answers
                    .send(HarnessLiveAnswer {
                        selected_index: index - 1,
                        selected_indices: vec![],
                        notes: None,
                        answer: json!({"acpRequest":id,"index":index}),
                    })
                    .unwrap();
            }
        };
        let (result, ()) = tokio::join!(execute(&req, "hello", false, None), respond);
        if index == 2 {
            assert!(result.is_err());
            assert!(crate::muse_trust::missing(&req, false)?.is_some());
        } else {
            result?;
        }
    }
    assert_eq!(requests(&root, "turn/start").len(), 1);
    assert_eq!(
        requests(&root, "session/setApprovalMode")[0]["params"]["mode"],
        "allowAll"
    );
    assert!(crate::trust_store::trust_path(&config, HarnessKind::Muse)?.exists());
    assert!(!root.join(".git/info/forgra-muse-trust.json").exists());
    assert!(crate::muse_trust::missing(&req, false)?.is_none());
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
async fn workflow_steering_muse_uses_the_active_workflow_session() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_git_repo();
    grant_shell(&root)?;
    let mut req = request(&root, "implement");
    writable(&mut req, HarnessRole::WorkflowImplement);
    let (mut active, _events) = crate::workflow_steering::fixture(&mut req, Uuid::new_v4(), &root);
    turn(&root, r#"{"ok":true}"#);
    let script = root.join(".git/muse-fixture");
    let start = fs::read_to_string(script.join("turn-start"))?;
    let (ack, events) = start.split_once('\n').unwrap();
    fs::write(script.join("turn-start"), ack)?;
    let steer = json!({"jsonrpc":"2.0","id":"$id","result":{"commandId":"$command","turnId":"t","status":"accepted"}});
    // The terminal event can precede the command acknowledgment.
    fs::write(script.join("turn-steer"), format!("{events}\n{steer}"))?;
    let adapters = HarnessAdapterMap::real();
    let (result, receipt) = tokio::join!(adapters.execute(req), async {
        active.changed().await.unwrap();
        let endpoint = active.borrow().clone().unwrap();
        assert!(!endpoint.images);
        endpoint.text("adjust the tests")
    });
    assert!(result?.output.is_some());
    assert_eq!(*receipt.status.borrow(), crate::acp::Delivery::Accepted);
    let sent = requests(&root, "turn/steer");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["params"]["expectedTurnId"], "t");
    assert_eq!(sent[0]["params"]["input"][0]["text"], "adjust the tests");
    assert_eq!(requests(&root, "turn/start").len(), 1);
    Ok(())
}
