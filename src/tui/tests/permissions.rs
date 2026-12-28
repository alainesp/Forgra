use super::super::permissions::Snapshot;
use super::*;
use ApprovalPolicy::{AskUser, Auto, FullAccess, ProviderAuto};
use CodexSandboxMode::{DangerFullAccess, ReadOnly, WorkspaceWrite};
use InteractiveHarness::{Antigravity, Codex, Copilot, Muse, OpenCode};
use InteractivePreset::{Default, Plan, Review};
use uuid::Uuid;

fn profile(provider: InteractiveHarness, policy: Option<ApprovalPolicy>) -> String {
    let mut settings = json!({"harness": provider.harness_kind()});
    if let Some(policy) = policy {
        settings["approval_policy"] = json!(policy);
    }
    json!({
        "roles": {"implement_medium": "work", "plan": "work", "review_high": "work"},
        "harness_profiles": {"work": settings}
    })
    .to_string()
}

fn assert_review_heading(screen: &str, policy: &str) {
    assert_no_interactive_difficulty_labels(screen);
    let expected = format!("Review · {policy}");
    let heading = screen
        .lines()
        .find(|line| line.contains(&expected))
        .unwrap_or_else(|| panic!("missing {expected} in {screen}"));
    assert_eq!(heading.matches("Review").count(), 1, "{heading}");
}

fn assert_permission_change(app: &TuiApp, mode: InteractivePreset) {
    let message = app.error_message.as_deref().expect("permission change");
    assert_no_interactive_difficulty_labels(message);
    assert_eq!(message.matches(mode.label()).count(), 1, "{message}");
    assert!(message.contains("submit again"), "{message}");
}

#[test]
fn interactive_permissions_all_role_policies() -> anyhow::Result<()> {
    let mut cases = 0;
    for provider in InteractiveHarness::all() {
        let (_temp, root) = temp_git_root();
        let app = test_app(root.clone());
        for policy in [
            None,
            Some(AskUser),
            Some(Auto),
            Some(ProviderAuto),
            Some(FullAccess),
        ] {
            write_forgra_config(&root, &profile(provider, policy));
            let config = crate::runtime_config::load_validated_forgra_config(&root)?;
            match provider {
                Copilot => {
                    crate::copilot_trust::update(&root, false, policy == Some(FullAccess), false)?;
                }
                Codex if policy == Some(FullAccess) => {
                    crate::codex_trust::trust_codex_config(&root, &config)?;
                }
                OpenCode => {
                    crate::opencode_trust::trust_opencode_config(&root, &config)?;
                }
                Muse => {
                    use crate::muse_trust::{Action, Scope, update};
                    update(
                        &root,
                        Action::Grant,
                        Some(if policy == Some(FullAccess) {
                            Scope::ChatFullAccess
                        } else {
                            Scope::Chat
                        }),
                    )?;
                }
                _ => {}
            }
            for mode in [Default, Plan, Review] {
                let snapshot = Snapshot::load(&root, provider, mode, &app.composer)?;
                let requested = policy.unwrap_or(AskUser);
                let effective = match (provider, mode, requested) {
                    (_, Plan | Review, ProviderAuto)
                    | (Copilot, Default, ProviderAuto)
                    | (Copilot, Plan | Review, FullAccess)
                    | (InteractiveHarness::Claude, Plan, FullAccess) => Auto,
                    _ => requested,
                };
                let sandbox = match (provider, mode, effective) {
                    (OpenCode, Plan, _) | (Muse | InteractiveHarness::Claude, Plan | Review, _) => {
                        ReadOnly
                    }
                    (Muse | InteractiveHarness::Claude, Default, _) => WorkspaceWrite,
                    (_, _, FullAccess) => DangerFullAccess,
                    (_, Default, _) => WorkspaceWrite,
                    _ => ReadOnly,
                };
                let _guard = super::super::guarded_fs::forbid_io();
                let resolved = snapshot.resolve();
                let mut options = HarnessOptions::default();
                snapshot.apply(&mut options);
                assert_eq!(
                    (resolved.requested, resolved.effective, resolved.sandbox),
                    (requested, effective, sandbox),
                    "{provider:?} {mode:?} {policy:?}"
                );
                assert_eq!(options.approval_policy, Some(effective));
                assert_eq!(resolved.reason.is_some(), requested != effective);
                assert!(snapshot.pending_review().is_none());
                if provider == OpenCode && mode == Default {
                    assert!(!snapshot.needs_chat_confirmation());
                }
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 90);
    Ok(())
}

#[test]
fn interactive_permissions_follow_verified_owner_and_keep_agent_intent() -> anyhow::Result<()> {
    let (_tmp, owner) = temp_git_root();
    let mut app = test_app(owner.clone());
    let managed = GitRepo::require(&owner)?.acquire_pooled_worktree(Uuid::new_v4(), "implement")?;
    let linked = owner.join("linked");
    crate::git::run_git_status_at(
        &owner,
        ["worktree", "add", "--detach", linked.as_str(), "HEAD"],
    )?;
    let nested = managed.join("nested");
    fs::create_dir_all(&nested)?;
    init_git_repo(&nested);
    let (_outside, outside) = temp_root();
    let invalid = managed.parent().unwrap().join("unrelated");
    fs::create_dir_all(&invalid)?;
    init_git_repo(&invalid);
    write_forgra_config(
        &owner,
        r#"{
        "roles":{"implement_medium":"impl","plan":"planning","review_high":"audit"},
        "harness_profiles":{
            "impl":{"harness":"opencode","approval_policy":"auto","opencode_agent":"owner"},
            "planning":{"harness":"codex","approval_policy":"full_access"},
            "audit":{"harness":"opencode","approval_policy":"ask_user","opencode_agent":"reviewer"}
        }}"#,
    );
    let load = |cwd, mode, composer: &ComposerState| {
        let mut launch = codex_launch_options("inspect");
        launch.preset = mode;
        launch.capture_permissions(cwd, OpenCode, composer)?;
        Ok::<_, anyhow::Error>(launch)
    };
    assert!(load(&invalid, Plan, &app.composer).is_err());
    for (cwd, expected) in [
        (&linked, AskUser),
        (&outside, Auto),
        (&nested, ProviderAuto),
    ] {
        write_forgra_config(cwd, &profile(OpenCode, Some(expected)));
        let snapshot = Snapshot::load(cwd, OpenCode, Plan, &app.composer)?;
        assert_eq!(&snapshot.root, cwd);
        assert_eq!(snapshot.resolve().requested, expected);
    }
    for conflict in [false, true] {
        if conflict {
            write_forgra_config(&managed, &profile(OpenCode, Some(ProviderAuto)));
        }
        let launch = load(&managed, Default, &app.composer)?;
        assert_eq!(launch.permissions.as_ref().unwrap().root, owner);
        assert_eq!(launch.harness_options.approval_policy, Some(Auto));
        assert_eq!(
            launch.harness_options.opencode_agent.as_deref(),
            Some("owner")
        );
        let plan = load(&managed, Plan, &app.composer)?;
        assert_eq!(plan.turn_approval(false).0.requested, FullAccess);
        assert_eq!(plan.harness_options.approval_policy, Some(AskUser));
        assert!(plan.restricted_read_only());
        let review = load(&managed, Review, &app.composer)?;
        assert_eq!(review.harness_options.approval_policy, Some(AskUser));
        assert_eq!(
            review.harness_options.opencode_agent.as_deref(),
            Some("reviewer")
        );
    }
    for (selection, expected) in [
        (AgentSelection::Explicit("chosen".into()), Some("chosen")),
        (AgentSelection::ProviderDefault, None),
    ] {
        app.composer
            .targets
            .entry(OpenCode)
            .or_default()
            .agent_selection = selection;
        for mode in [Default, Plan, Review] {
            let launch = load(&managed, mode, &app.composer)?;
            assert_eq!(launch.harness_options.opencode_agent.as_deref(), expected);
        }
    }
    Ok(())
}

#[test]
fn interactive_permissions_outside_review_retains_both_restrictions() -> anyhow::Result<()> {
    let (_temp, root) = temp_root();
    let app = test_app(root.clone());
    write_forgra_config(&root, &profile(Antigravity, Some(ProviderAuto)));
    for provider in [Codex, OpenCode] {
        let mut options = codex_launch_options("inspect");
        options.preset = Review;
        options.capture_permissions(&root, provider, &app.composer)?;
        let (approval, read_only) = options.turn_approval(false);
        assert!(read_only);
        assert_eq!(approval.requested, ProviderAuto);
        assert_eq!(approval.effective, Auto);
        assert_eq!(approval.sandbox, ReadOnly);
        let reason = approval.reason.unwrap();
        assert!(reason.contains("Native Auto") && reason.contains("Outside Git"));
    }
    Ok(())
}

#[test]
fn interactive_permissions_recheck_chat_ownership_before_dispatch() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    let cwd = root.join("subdir");
    fs::create_dir(&cwd)?;
    let app = test_app(root.clone());
    let mut launches = Vec::new();
    for provider in [Muse, Antigravity, Codex, OpenCode] {
        let mut launch = codex_launch_options("inspect");
        launch.preset = Plan;
        launch.capture_permissions(&cwd, provider, &app.composer)?;
        launch.verify_permissions(&cwd)?;
        launches.push(launch);
    }
    init_git_repo(&cwd);
    for launch in launches {
        assert!(launch.verify_permissions(&cwd).is_err());
    }
    Ok(())
}

#[test]
fn interactive_permissions_opencode_plan_requires_the_profile_grant() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    let app = test_app(root.clone());
    write_forgra_config(&root, &profile(OpenCode, Some(FullAccess)));
    let config = crate::runtime_config::load_validated_forgra_config(&root)?;
    crate::opencode_trust::trust_opencode_repository_only(&root)?;
    let load = || {
        let mut launch = codex_launch_options("inspect");
        launch.preset = Plan;
        launch.capture_permissions(&root, OpenCode, &app.composer)?;
        Ok::<_, anyhow::Error>(launch)
    };
    let restricted = load()?;
    let (audit, read_only) = restricted.turn_approval(false);
    assert!(read_only);
    assert_eq!((audit.requested, audit.effective), (FullAccess, AskUser));
    assert!(audit.reason.is_some());
    crate::opencode_trust::trust_opencode_config(&root, &config)?;
    let trusted = load()?;
    assert!(trusted.harness_options.full_access_requested());
    assert!(trusted.restricted_read_only());
    trusted.verify_permissions(&root)?;
    let plan = &config.roles[&HarnessRole::WorkflowPlan];
    let revoked = crate::opencode_trust::revoke_opencode_profile_trust(&root, plan)?;
    assert!(revoked);
    assert!(crate::opencode_trust::repo_is_trusted(&root));
    assert!(trusted.verify_permissions(&root).is_err());
    restricted.verify_permissions(&root)?;
    Ok(())
}

#[test]
fn interactive_permissions_antigravity_requires_its_own_full_access() -> anyhow::Result<()> {
    for source in [Codex, OpenCode, Muse] {
        let (_tmp, root) = temp_git_root();
        let mut app = test_app(root.clone());
        write_forgra_config(&root, &profile(source, Some(FullAccess)));
        let config = crate::runtime_config::load_validated_forgra_config(&root)?;
        if source == Codex {
            crate::codex_trust::trust_codex_config(&root, &config)?;
        } else if source == OpenCode {
            crate::opencode_trust::trust_opencode_config(&root, &config)?;
        }
        for mode in [Default, Plan, Review] {
            let mut launch = codex_launch_options("inspect");
            launch.preset = mode;
            launch.capture_permissions(&root, Antigravity, &app.composer)?;
            let (audit, read_only) = launch.turn_approval(false);
            assert_eq!((audit.requested, audit.effective), (FullAccess, AskUser));
            assert!(audit.reason.unwrap().contains("Antigravity"));
            let args = crate::acp::command_args(read_only, &launch.harness_options);
            assert!(!args.contains(&"--dangerously-skip-permissions"));
            assert_eq!(args.contains(&"--sandbox"), mode != Default);
            launch.verify_permissions(&root)?;

            write_forgra_config(&root, &profile(Antigravity, Some(FullAccess)));
            launch.capture_permissions(&root, Antigravity, &app.composer)?;
            assert!(launch.harness_options.full_access_requested());
            launch.verify_permissions(&root)?;
            write_forgra_config(&root, &profile(source, Some(FullAccess)));
            assert!(launch.verify_permissions(&root).is_err());
        }
        app.composer.chat_approval = Some(FullAccess);
        let explicit = Snapshot::load(&root, Antigravity, Default, &app.composer)?;
        assert_eq!(explicit.resolve().effective, FullAccess);
    }
    Ok(())
}

#[test]
fn interactive_permissions_cross_provider_and_explicit_default() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    write_forgra_config(&root, &profile(OpenCode, Some(FullAccess)));
    let config = crate::runtime_config::load_validated_forgra_config(&root)?;
    crate::opencode_trust::trust_opencode_config(&root, &config)?;
    let mut app = test_app(root.clone());
    for mode in [Default, Plan] {
        let resolved = Snapshot::load(&root, Codex, mode, &app.composer)?.resolve();
        assert_eq!(resolved.requested, FullAccess);
        assert_eq!(resolved.effective, AskUser);
        assert_ne!(resolved.sandbox, DangerFullAccess);
        assert!(resolved.reason.unwrap().contains("provider"));
    }
    app.open_chat_draft(Codex, Default, 0);
    app.seed_permission_preview(Codex, Default);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for width in [200, 40, 200] {
            let header = composer_header_line_text(&mut app, width, 32);
            assert_no_interactive_difficulty_labels(&header);
            assert!(header.contains("Ask the User"), "{header}");
            assert_eq!(
                header.contains("Requested Full Access · no matching Codex trust"),
                width == 200,
                "{header}"
            );
            assert!(!header.contains("Default"), "{header}");
        }
    }
    app.composer.chat_approval = Some(FullAccess);
    app.composer.opencode_approval = Some(AskUser);
    for provider in [OpenCode, Codex, Muse, Antigravity] {
        app.composer.interactive_harness = provider;
        let snapshot = Snapshot::load(&root, provider, Default, &app.composer)?;
        assert_eq!(
            snapshot.resolve().effective,
            if provider == OpenCode {
                AskUser
            } else {
                FullAccess
            }
        );
    }
    assert_eq!(
        Snapshot::load(&root, Codex, Plan, &app.composer)?
            .resolve()
            .effective,
        AskUser
    );
    assert!(
        Snapshot::load(&root, Codex, Review, &app.composer)?
            .pending_review()
            .is_some()
    );
    Ok(())
}

#[tokio::test]
async fn interactive_permissions_pooled_chat_uses_owner_through_implementation_and_review()
-> anyhow::Result<()> {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    let (_tmp, owner) = temp_git_root();
    fs::create_dir(owner.join("src"))?;
    fs::write(owner.join("src/tracked"), "")?;
    commit_all(&owner, "add chat directory");
    write_forgra_config(&owner, &profile(Codex, Some(FullAccess)));
    let config = crate::runtime_config::load_validated_forgra_config(&owner)?;
    crate::codex_trust::trust_codex_config(&owner, &config)?;
    let mut app = test_app(owner.clone());
    app.target_input = owner.join("src").to_string();
    app.open_chat_draft(Codex, Default, 0);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    open_chat_worktree_preview(&mut app, &tx, &mut rx).await;
    app.tree_key(KeyCode::Enter);
    receive_chat_tree_update(&mut app, &mut rx).await;
    let cwd = app.focused_chat().unwrap().cwd.clone();
    let slot = GitRepo::require(&cwd)?.root;
    assert!(slot.starts_with(owner.join(".forgra/worktrees/pool")));
    assert_eq!(cwd, slot.join("src"));
    assert!(!forgra_config_path(&slot).exists());
    fs::write(cwd.join("proposal-test"), "")?;
    let (worker, mut previews) = mpsc::unbounded_channel();
    for mode in [Plan, Default, Review] {
        match mode {
            Plan => app.composer.set_prompt("/plan probe-plan".into()),
            Default => {
                assert!(app.plan_ready());
                write_forgra_config(&slot, &profile(Codex, Some(AskUser)));
            }
            Review => app.composer.set_prompt("/review inspect changes".into()),
        }
        app.runtime_tx = Some(worker.clone());
        render_to_text(&mut app, 200, 36);
        app.handle_tui_message(next_preview(&mut previews).await);
        let screen = render_to_text(&mut app, 200, 36);
        assert!(screen.contains("Full Access"), "{mode:?} {screen}");
        app.runtime_tx = None;
        app.handle_key(enter(), &tx, &logs)?;
        while app.tree.open || app.focused_chat().unwrap().status.is_running() {
            app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
            assert!(app.pending_user_question_dialog().is_none());
        }
        assert!(
            app.error_message.is_none(),
            "{mode:?} {:?}",
            app.error_message
        );
        let chat = app.focused_chat().unwrap();
        assert_eq!(chat.cwd, cwd);
        let saved = load_interactive_sessions(&owner)?;
        let record = saved.iter().find(|r| r.id == chat.session_id).unwrap();
        let turn = record.turns.last().unwrap();
        assert_eq!(turn.acp_launch.as_ref().unwrap().preset, mode);
        assert_eq!(turn.implement_from_plan, mode == Default);
        let approval = turn.approval.as_ref().unwrap();
        assert_eq!(
            (approval.requested, approval.effective),
            (FullAccess, FullAccess)
        );
        assert_eq!(approval.sandbox, DangerFullAccess);
        assert!(approval.reason.is_none());
    }
    let requests = fs::read_to_string(cwd.join("requests.jsonl"))?;
    let turns: Vec<_> = requests
        .lines()
        .filter(|l| l.contains("turn/start"))
        .collect();
    assert_eq!(turns.len(), 3);
    assert!(turns.iter().all(|turn| turn.contains("dangerFullAccess")));
    Ok(())
}

#[tokio::test]
async fn interactive_permissions_codex_history_and_replay_use_current_trust() -> anyhow::Result<()>
{
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    let (_tmp, root) = temp_git_root();
    write_forgra_config(&root, &profile(Codex, Some(FullAccess)));
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.open_chat_draft(Codex, Default, 0);
    for (input, policy) in [("hello", AskUser), ("/fresh", FullAccess)] {
        if input == "/fresh" {
            let config = crate::runtime_config::load_validated_forgra_config(&root)?;
            crate::codex_trust::trust_codex_config(&root, &config)?;
        }
        app.composer.set_prompt(input.into());
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &tx,
            &logs,
        )?;
        while app.focused_chat().unwrap().status.is_running() {
            app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
        }
        assert!(app.error_message.is_none(), "{:?}", app.error_message);
        let chat = app.focused_chat().unwrap();
        let records = load_interactive_sessions(&root)?;
        let saved = records.iter().find(|s| s.id == chat.session_id).unwrap();
        let approval = saved.turns[0].approval.as_ref().unwrap();
        assert_eq!(
            (approval.requested, approval.effective),
            (FullAccess, policy)
        );
        if policy == AskUser {
            let reason = approval.reason.as_ref().unwrap();
            assert!(reason.contains("trust"));
            assert!(fs::read_to_string(&chat.markdown_log_path)?.contains(reason));
        }
    }
    let log = fs::read_to_string(root.join("requests.jsonl"))?;
    let calls: Vec<_> = log.lines().filter(|l| l.contains("turn/start")).collect();
    assert_eq!(calls.len(), 2);
    assert!(calls[0].contains("workspaceWrite"));
    assert!(calls[1].contains("dangerFullAccess"));
    Ok(())
}

#[tokio::test]
async fn interactive_permissions_stack_trust_and_provider_fallbacks() -> anyhow::Result<()> {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    let (_tmp, root) = temp_git_root();
    fs::write(root.join("native-policy"), "reject")?;
    write_forgra_config(
        &root,
        r#"{
        "roles":{"implement_medium":"work"},
        "harness_profiles":{"work":{"harness":"codex","approval_policy":"provider_auto","codex_sandbox":"danger_full_access"}}
    }"#,
    );
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.open_chat_draft(Codex, Default, 0);
    app.composer.set_prompt("hello".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )?;
    while app.focused_chat().unwrap().status.is_running() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let records = load_interactive_sessions(&root)?;
    let approval = records[0].turns[0].approval.as_ref().unwrap();
    assert_eq!(approval.requested, ProviderAuto);
    assert_eq!(approval.effective, Auto);
    assert_eq!(approval.sandbox, WorkspaceWrite);
    assert_eq!(approval.provider_setting, "user");
    assert_eq!(
        approval.provider_sandbox.as_deref(),
        Some("workspace-write")
    );
    let reason = approval.reason.as_deref().unwrap();
    assert!(
        reason.contains("trust") && reason.contains("Native Auto"),
        "{reason}"
    );
    assert!(fs::read_to_string(&app.focused_chat().unwrap().markdown_log_path)?.contains(reason));
    let requests = fs::read_to_string(root.join("requests.jsonl"))?;
    assert!(!requests.contains("dangerFullAccess"));
    assert!(requests.contains("auto_review"));
    assert_eq!(requests.matches("turn/start").count(), 1);
    Ok(())
}

#[tokio::test]
async fn interactive_permissions_revoked_queued_chat_recovers_unsent_input() -> anyhow::Result<()> {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    let (_tmp, root) = temp_git_root();
    write_forgra_config(&root, &profile(Codex, Some(FullAccess)));
    let config = crate::runtime_config::load_validated_forgra_config(&root)?;
    crate::codex_trust::trust_codex_config(&root, &config)?;
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.open_chat_draft(Codex, Default, 0);
    let (worker, mut previews) = mpsc::unbounded_channel();
    app.runtime_tx = Some(worker.clone());
    composer_header_line_text(&mut app, 180, 30);
    app.handle_tui_message(next_preview(&mut previews).await);
    assert!(composer_header_line_text(&mut app, 180, 30).contains("Full Access"));
    app.runtime_tx = None;
    app.composer.set_prompt("clarification".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )?;
    while app.focused_chat().unwrap().pending_first_send.is_some() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    app.composer.set_prompt("keep this".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL),
        &tx,
        &logs,
    )?;
    assert_eq!(app.focused_chat().unwrap().queued_turns.len(), 1);
    assert!(
        app.focused_chat().unwrap().queued_turns[0]
            .harness_options
            .full_access_requested()
    );
    assert!(crate::codex_trust::revoke_codex_profile_trust(
        &root,
        &config.roles[&HarnessRole::ImplementMedium]
    )?);
    assert!(
        app.focused_chat().unwrap().queued_turns[0]
            .verify_permissions(&root)
            .is_err()
    );
    while app.focused_chat().unwrap().pending_question.is_none() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    app.answer_codex_session_user_question(
        app.active_pane_tab_id().unwrap(),
        app.focused_chat().unwrap().turn_generation,
        HarnessLiveAnswer {
            selected_index: 0,
            selected_indices: vec![],
            notes: Some("yes".into()),
            answer: json!({"answer":"yes"}),
        },
        "yes",
    )?;
    while app.focused_chat().unwrap().status.is_running() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("authorization changed")),
        "error {:?}, status {:?}",
        app.error_message,
        app.status_message
    );
    assert_eq!(app.composer.prompt, "keep this", "{:?}", app.status_message);
    app.runtime_tx = Some(worker);
    composer_header_line_text(&mut app, 180, 30);
    app.handle_tui_message(next_preview(&mut previews).await);
    let header = composer_header_line_text(&mut app, 180, 30);
    assert!(header.contains("Ask the User"), "{header}");
    let requests = fs::read_to_string(root.join("requests.jsonl"))?;
    assert_eq!(requests.matches("turn/start").count(), 1);
    assert!(!requests.contains("keep this"));
    Ok(())
}

#[test]
fn interactive_permissions_queued_turn_cannot_borrow_a_replacement_grant() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    let mut app = test_app(root.clone());
    let grant = |name: &str| -> anyhow::Result<()> {
        let settings = json!({
            "roles": {"implement_medium": name},
            "harness_profiles": {(name): {"harness": "codex", "approval_policy": "full_access"}}
        });
        write_forgra_config(&root, &settings.to_string());
        let config = crate::runtime_config::load_validated_forgra_config(&root)?;
        assert_eq!(config.roles[&HarnessRole::ImplementMedium], name);
        crate::codex_trust::trust_codex_config(&root, &config)?;
        Ok(())
    };
    grant("initial")?;
    let mut inherited = codex_launch_options("queued");
    inherited.capture_permissions(&root, Codex, &app.composer)?;
    assert!(inherited.harness_options.full_access_requested());
    inherited.verify_permissions(&root)?;
    app.composer.chat_approval = Some(FullAccess);
    let mut explicit = codex_launch_options("explicit");
    explicit.capture_permissions(&root, Codex, &app.composer)?;

    grant("replacement")?;
    app.composer.chat_approval = None;
    let replacement = Snapshot::load(&root, Codex, Default, &app.composer)?;
    assert_eq!(replacement.resolve().effective, FullAccess);
    assert!(
        !inherited
            .permissions
            .as_ref()
            .unwrap()
            .same_permissions(&replacement)
    );
    assert!(inherited.verify_permissions(&root).is_err());
    explicit.verify_permissions(&root)?;
    Ok(())
}

#[test]
fn interactive_permissions_corrections_keep_consent_across_refresh() -> anyhow::Result<()> {
    use crate::muse_trust::{Action, Scope, update};
    for provider in [Codex, Muse, OpenCode] {
        let (_tmp, root) = writable_chat_root(provider);
        write_forgra_config(&root, &profile(provider, Some(FullAccess)));
        let config = crate::runtime_config::load_validated_forgra_config(&root)?;
        if provider == Codex {
            crate::codex_trust::trust_codex_config(&root, &config)?;
        }
        let (mut app, tx, logs) = test_app_with_channels(root.clone());
        app.captured_chat_launches = Some(vec![]);
        app.open_chat_draft(provider, Default, 0);
        let id = app.active_pane_tab_id().unwrap();
        app.composer.set_prompt("first".into());
        app.handle_key(enter(), &tx, &logs)?;
        if provider == OpenCode {
            assert!(render_to_text(&mut app, 160, 40).contains("Ask User"));
            app.handle_key(enter(), &tx, &logs)?;
        } else if provider == Muse {
            update(&root, Action::Grant, Some(Scope::ChatFullAccess))?;
            app.handle_codex_session_event(
                id,
                CodexSessionEvent::Approval(header_approval(FullAccess)),
            );
        }
        app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
        let tab = app.focused_chat().unwrap();
        let (audit, _) = tab.active_options.as_ref().unwrap().turn_approval(false);
        assert_eq!(audit.requested, FullAccess);
        assert_eq!(
            audit.effective,
            if provider == OpenCode {
                AskUser
            } else {
                FullAccess
            }
        );
        let terminal = InteractiveSessionTerminalResult::successful(
            tab.session_id,
            tab.active_turn_index.unwrap(),
            tab.turn_generation,
            None,
            OffsetDateTime::now_utc(),
            StepUsageMetrics::default(),
            Vec::new(),
        );
        app.composer.set_prompt("correction".into());
        app.handle_key(enter(), &tx, &logs)?;
        assert!(
            app.focused_chat().unwrap().queued_turns.is_empty(),
            "{provider:?}"
        );
        let saved = load_interactive_sessions(&root)?;
        assert!(saved[0].turns[0].steering[0].launch.permissions.is_none());
        app.publish_session_snapshot(saved);
        // The receiver closed before dispatch. Completion queues the correction.
        app.handle_codex_session_event(
            id,
            CodexSessionEvent::Finished {
                proposal: None,
                terminal: Box::new(terminal),
            },
        );
        let queued = &app.focused_chat().unwrap().queued_turns[0];
        assert_eq!(queued.prompt, "correction");
        assert_eq!(queued.turn_approval(false).0.effective, audit.effective);
        assert!(queued.permissions.is_some());
        queued.check_launch_settings(provider)?;
        queued.verify_permissions(&root)?;
        if provider == Codex {
            assert!(crate::codex_trust::revoke_codex_profile_trust(
                &root,
                &config.roles[&HarnessRole::ImplementMedium]
            )?);
            assert!(queued.verify_permissions(&root).is_err());
        } else if provider == Muse {
            update(&root, Action::Grant, Some(Scope::Workspace))?;
            assert!(queued.verify_permissions(&root).is_err());
        }
    }
    Ok(())
}

#[test]
fn interactive_permissions_muse_shell_tracks_the_managed_owner_and_revocation() -> anyhow::Result<()>
{
    use crate::muse_trust::{Action, Scope, update};
    let (_tmp, owner) = temp_git_root();
    let app = test_app(owner.clone());
    let managed = GitRepo::require(&owner)?.acquire_pooled_worktree(Uuid::new_v4(), "implement")?;
    update(&managed, Action::Grant, Some(Scope::UnsandboxedShell))?;
    assert!(update(&owner, Action::Inspect, None)?.enabled(Scope::UnsandboxedShell));
    let mut review = codex_launch_options("inspect");
    review.preset = Review;
    review.capture_permissions(&managed, Muse, &app.composer)?;
    review.verify_permissions(&managed)?;
    let request = review.muse_request(&managed, false, std::default::Default::default());
    assert_eq!(
        request.execution.workspace.catalog_root.as_ref(),
        Some(&owner)
    );
    let policy = crate::muse_trust::resolve(&request, true)?;
    assert!(policy.shell && !policy.write && !policy.trusted);
    update(&owner, Action::Grant, Some(Scope::Chat))?;
    let mut queued = codex_launch_options("queued");
    queued.capture_permissions(&managed, Muse, &app.composer)?;
    queued.verify_permissions(&managed)?;
    update(&owner, Action::Revoke, Some(Scope::UnsandboxedShell))?;
    assert!(review.verify_permissions(&managed).is_err());
    assert!(queued.verify_permissions(&managed).is_err());
    assert!(crate::muse_trust::resolve(&request, true).is_err());
    Ok(())
}

#[tokio::test]
async fn interactive_permissions_muse_cold_and_warm_typing_without_io() -> anyhow::Result<()> {
    use crate::muse_trust::{Action, Scope, update};
    let (_tmp, root) = temp_git_root();
    update(&root, Action::Grant, Some(Scope::Chat))?;
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.open_chat_draft(Muse, Default, 0);
    let (worker, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(worker);
    for label in ["Loading approvals", "shell grant required"] {
        if label == "shell grant required" {
            app.handle_tui_message(next_preview(&mut rx).await);
        }
        let _guard = super::super::guarded_fs::forbid_io();
        for c in "abc".chars() {
            app.handle_key(
                KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE),
                &tx,
                &logs,
            )?;
            let header = composer_header_line_text(&mut app, 190, 30);
            assert!(
                header.contains(label) && !header.contains("local user"),
                "{header}"
            );
        }
    }
    assert_eq!(app.composer.prompt, "abcabc");
    Ok(())
}

#[test]
fn interactive_permissions_muse_rechecks_only_the_matching_chat_grant() -> anyhow::Result<()> {
    use crate::muse_trust::{Action, Scope, update};
    let (_tmp, root) = temp_git_root();
    let app = test_app(root.clone());
    for (policy, required, other) in [
        (None, Scope::Chat, Scope::ChatFullAccess),
        (Some(FullAccess), Scope::ChatFullAccess, Scope::Chat),
    ] {
        write_forgra_config(&root, &profile(Muse, policy));
        update(&root, Action::Grant, Some(required))?;
        let mut launch = codex_launch_options("hello");
        launch.capture_permissions(&root, Muse, &app.composer)?;
        launch.verify_permissions(&root)?;
        update(&root, Action::Grant, Some(other))?;
        launch.verify_permissions(&root)?;
        update(&root, Action::Revoke, Some(required))?;
        assert!(launch.verify_permissions(&root).is_err());
    }
    Ok(())
}

#[test]
fn interactive_permissions_muse_plan_review_full_access_grants() -> anyhow::Result<()> {
    use crate::muse_trust::{Action, Scope, update};
    for mode in [Plan, Review] {
        let (_tmp, root) = temp_git_root();
        write_forgra_config(&root, &profile(Muse, Some(FullAccess)));
        let mut app = test_app(root.clone());
        let snapshot = Snapshot::load(&root, Muse, mode, &app.composer)?;
        let resolved = snapshot.resolve();
        assert_eq!(
            (resolved.requested, resolved.effective, resolved.sandbox),
            (FullAccess, FullAccess, ReadOnly),
            "{mode:?}"
        );
        assert!(resolved.reason.is_none(), "{mode:?} {:?}", resolved.reason);
        assert!(snapshot.muse_shell_required());
        assert!(snapshot.muse_chat_required());
        // Missing grants reach the consent flow: the preview stays pending
        // while verification of the not-yet-granted turn still passes.
        app.open_chat_draft(Muse, mode, 0);
        if mode == Review {
            app.composer.set_prompt("/review inspect".into());
        }
        app.seed_permission_preview(Muse, mode);
        let header = composer_header_line_text(&mut app, 220, 32);
        assert!(
            header.contains("chat-full-access grant required"),
            "{mode:?} {header}"
        );
        assert!(header.contains("Full Access"), "{mode:?} {header}");
        assert!(!header.contains("Muse limits this mode"), "{header}");
        let mut launch = codex_launch_options("inspect");
        launch.preset = mode;
        launch.capture_permissions(&root, Muse, &app.composer)?;
        launch.verify_permissions(&root)?;
        // The plain chat grant cannot stand in for Full Access after consent.
        update(&root, Action::Grant, Some(Scope::Chat))?;
        update(&root, Action::Grant, Some(Scope::UnsandboxedShell))?;
        let mut wrong = codex_launch_options("inspect");
        wrong.preset = mode;
        wrong.capture_permissions(&root, Muse, &app.composer)?;
        wrong.permissions.as_mut().unwrap().confirm_muse_chat();
        assert!(wrong.verify_permissions(&root).is_err(), "{mode:?}");
        // Both required grants verify; revoking either one fails verification.
        update(&root, Action::Grant, Some(Scope::ChatFullAccess))?;
        let mut granted = codex_launch_options("inspect");
        granted.preset = mode;
        granted.capture_permissions(&root, Muse, &app.composer)?;
        granted.verify_permissions(&root)?;
        update(&root, Action::Revoke, Some(Scope::ChatFullAccess))?;
        assert!(granted.verify_permissions(&root).is_err(), "{mode:?}");
        update(&root, Action::Grant, Some(Scope::ChatFullAccess))?;
        update(&root, Action::Revoke, Some(Scope::UnsandboxedShell))?;
        assert!(granted.verify_permissions(&root).is_err(), "{mode:?}");
        // With the Full Access chat grant present, only the missing shell
        // grant remains.
        app.seed_permission_preview(Muse, mode);
        let header = composer_header_line_text(&mut app, 220, 32);
        assert!(header.contains("shell grant required"), "{mode:?} {header}");
        assert!(header.contains("Full Access"), "{mode:?} {header}");
        // Toggling the unused plain chat grant leaves permissions unchanged;
        // toggling a required grant changes them.
        update(&root, Action::Grant, Some(Scope::UnsandboxedShell))?;
        let before = Snapshot::load(&root, Muse, mode, &app.composer)?;
        update(&root, Action::Revoke, Some(Scope::Chat))?;
        assert!(
            before.same_permissions(&Snapshot::load(&root, Muse, mode, &app.composer)?),
            "{mode:?}"
        );
        update(&root, Action::Revoke, Some(Scope::ChatFullAccess))?;
        assert!(
            !before.same_permissions(&Snapshot::load(&root, Muse, mode, &app.composer)?),
            "{mode:?}"
        );
    }
    // Plan with Auto needs no repository grants and shows no bogus pending text.
    let (_tmp, root) = temp_git_root();
    write_forgra_config(&root, &profile(Muse, Some(Auto)));
    let mut app = test_app(root.clone());
    let snapshot = Snapshot::load(&root, Muse, Plan, &app.composer)?;
    assert_eq!(snapshot.resolve().effective, Auto);
    assert!(!snapshot.muse_shell_required() && !snapshot.muse_chat_required());
    app.open_chat_draft(Muse, Plan, 0);
    app.seed_permission_preview(Muse, Plan);
    let header = composer_header_line_text(&mut app, 220, 32);
    assert!(header.contains(Auto.display_label()), "{header}");
    assert!(!header.contains("grant required"), "{header}");
    let before = Snapshot::load(&root, Muse, Plan, &app.composer)?;
    update(&root, Action::Grant, Some(Scope::UnsandboxedShell))?;
    update(&root, Action::Grant, Some(Scope::ChatFullAccess))?;
    assert!(before.same_permissions(&Snapshot::load(&root, Muse, Plan, &app.composer)?));
    // Review with Auto requires only the shell grant inside Git and ignores
    // changes to either chat grant.
    let (_tmp, root) = temp_git_root();
    write_forgra_config(&root, &profile(Muse, Some(Auto)));
    let mut app = test_app(root.clone());
    update(&root, Action::Grant, Some(Scope::UnsandboxedShell))?;
    let snapshot = Snapshot::load(&root, Muse, Review, &app.composer)?;
    assert!(snapshot.muse_shell_required() && !snapshot.muse_chat_required());
    app.open_chat_draft(Muse, Review, 0);
    app.composer.set_prompt("/review inspect".into());
    app.seed_permission_preview(Muse, Review);
    let header = composer_header_line_text(&mut app, 220, 32);
    assert!(header.contains(Auto.display_label()), "{header}");
    assert!(!header.contains("grant required"), "{header}");
    let before = Snapshot::load(&root, Muse, Review, &app.composer)?;
    update(&root, Action::Grant, Some(Scope::Chat))?;
    update(&root, Action::Grant, Some(Scope::ChatFullAccess))?;
    assert!(before.same_permissions(&Snapshot::load(&root, Muse, Review, &app.composer)?));
    // Outside Git, Plan and Review Full Access keep Full Access with no grants.
    let (_tmp, outside) = temp_root();
    write_forgra_config(&outside, &profile(Muse, Some(FullAccess)));
    let app = test_app(outside.clone());
    for mode in [Plan, Review] {
        let snapshot = Snapshot::load(&outside, Muse, mode, &app.composer)?;
        let resolved = snapshot.resolve();
        assert_eq!(
            (resolved.effective, resolved.sandbox),
            (FullAccess, ReadOnly),
            "{mode:?}"
        );
        assert!(resolved.reason.is_none(), "{mode:?} {:?}", resolved.reason);
        assert!(!snapshot.muse_shell_required() && !snapshot.muse_chat_required());
    }
    Ok(())
}

#[test]
fn interactive_permissions_muse_workspace_trust_requires_resubmission() -> anyhow::Result<()> {
    use crate::muse_trust::{Action, Scope, update};
    for change in [Action::Grant, Action::Revoke] {
        let (_tmp, root) = temp_git_root();
        update(&root, Action::Grant, Some(Scope::Chat))?;
        if matches!(change, Action::Revoke) {
            update(&root, Action::Grant, Some(Scope::Workspace))?;
        }
        let (mut app, tx, logs) = test_app_with_channels(root.clone());
        app.captured_chat_launches = Some(vec![]);
        app.open_chat_draft(Muse, Default, 0);
        app.composer.set_prompt("hello".into());
        app.seed_permission_preview(Muse, Default);
        composer_header_line_text(&mut app, 220, 32);
        let plan = Snapshot::load(&root, Muse, Plan, &app.composer)?;
        update(&root, change, Some(Scope::Workspace))?;
        assert!(plan.same_permissions(&Snapshot::load(&root, Muse, Plan, &app.composer)?));
        app.handle_key(enter(), &tx, &logs)?;
        assert!(
            app.error_message
                .as_ref()
                .unwrap()
                .contains("workspace trust changed")
        );
        assert_eq!(app.composer.prompt, "hello");
        assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
        app.handle_key(enter(), &tx, &logs)?;
        assert_eq!(app.captured_chat_launches.unwrap().len(), 1);
    }
    Ok(())
}

#[tokio::test]
async fn interactive_permissions_muse_declining_git_review_stops_before_launch()
-> anyhow::Result<()> {
    use crate::muse_trust::{Action, Scope, update};
    let (_tmp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "changed")?;
    let script = super::chat::muse_consent_fixture(&root);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    let mut app = test_app(root.clone());
    app.open_chat_draft(Muse, Default, 0);
    app.composer.set_prompt("/review".into());
    app.handle_key(enter(), &tx, &logs)?;
    app.handle_key(enter(), &tx, &logs)?;
    let mut asked = false;
    while app.focused_chat().unwrap().status.is_running() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
        if app.pending_user_question_dialog().is_some() {
            assert!(!asked);
            asked = true;
            let text = render_to_text(&mut app, 140, 40);
            assert!(
                text.contains("unsandboxed-shell") && text.contains("> 2. Cancel"),
                "{text}"
            );
            app.handle_key(enter(), &tx, &logs)?;
        }
    }
    assert!(asked);
    assert!(!script.join("launches").exists());
    assert!(!update(&root, Action::Inspect, None)?.enabled(Scope::UnsandboxedShell));
    Ok(())
}

#[tokio::test]
async fn interactive_permissions_muse_consent_rechecks_chat_owner() -> anyhow::Result<()> {
    use crate::muse_trust::{Action, Scope, update};
    let (_tmp, root) = temp_git_root();
    let cwd = root.join("subdir");
    fs::create_dir(&cwd)?;
    update(&root, Action::Grant, Some(Scope::Workspace))?;
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.target_input = cwd.to_string();
    app.open_chat_draft(Muse, Default, 0);
    app.composer.set_prompt("keep this".into());
    app.handle_key(enter(), &tx, &logs)?;
    while app.pending_user_question_dialog().is_none() {
        assert!(app.focused_chat().unwrap().status.is_running());
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    assert!(render_to_text(&mut app, 160, 40).contains("Writable chat"));
    init_git_repo(&cwd);
    let script = super::chat::muse_consent_fixture(&cwd);
    app.handle_key(
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        &tx,
        &logs,
    )?;
    while app.focused_chat().unwrap().status.is_running() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    assert!(
        app.error_message
            .as_ref()
            .unwrap()
            .contains("repository changed")
    );
    assert!(!script.join("requests").exists());
    assert_eq!(app.composer.prompt, "keep this");
    for dir in [&root, &cwd] {
        assert!(!update(dir, Action::Inspect, None)?.enabled(Scope::Chat));
    }
    Ok(())
}

#[tokio::test]
async fn interactive_permissions_muse_consent_rechecks_inherited_policy() -> anyhow::Result<()> {
    use crate::muse_trust::{Action, Scope, update};
    let (_tmp, root) = temp_git_root();
    let script = super::chat::muse_consent_fixture(&root);
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.open_chat_draft(Muse, Default, 0);
    app.composer.set_prompt("hello".into());
    for explicit in [false, true] {
        app.composer.chat_approval = explicit.then_some(FullAccess);
        write_forgra_config(&root, &profile(Muse, Some(FullAccess)));
        app.handle_key(enter(), &tx, &logs)?;
        while app.pending_user_question_dialog().is_none() {
            assert!(app.focused_chat().unwrap().status.is_running());
            app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
        }
        assert!(render_to_text(&mut app, 160, 40).contains("chat-full-access"));
        write_forgra_config(&root, &profile(Muse, Some(AskUser)));
        app.handle_key(
            KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
            &tx,
            &logs,
        )?;
        while app.focused_chat().unwrap().status.is_running() {
            app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
        }
        assert_eq!(
            update(&root, Action::Inspect, None)?.enabled(Scope::ChatFullAccess),
            explicit
        );
        if explicit {
            assert!(fs::read_to_string(script.join("requests"))?.contains("allowAll"));
        } else {
            assert!(!script.join("requests").exists());
            assert_eq!(app.composer.prompt, "hello");
            assert!(
                app.error_message
                    .as_deref()
                    .unwrap()
                    .contains("approval changed")
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn interactive_permissions_opencode_revoked_at_launch_keeps_draft() -> anyhow::Result<()> {
    let launches = crate::harness_adapters::opencode_acp_shim();
    let (_tmp, root) = temp_git_root();
    write_forgra_config(&root, &profile(OpenCode, Some(FullAccess)));
    let config = crate::runtime_config::load_validated_forgra_config(&root)?;
    crate::opencode_trust::trust_opencode_config(&root, &config)?;
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.open_chat_draft(OpenCode, Default, 0);
    app.composer.set_prompt("keep this draft".into());
    app.seed_permission_preview(OpenCode, Default);
    assert!(composer_header_line_text(&mut app, 180, 30).contains("Full Access"));
    app.handle_key(enter(), &tx, &logs)?;
    while app.focused_chat().unwrap().status.is_running() {
        let message = receive_tui_message(&mut rx).await;
        if matches!(
            &message,
            TuiMessage::Session(TuiSessionMessage::CodexEvent {
                event: CodexSessionEvent::AcpLaunchStarted(_),
                ..
            })
        ) {
            // The worker cannot spawn ACP until the TUI acknowledges this generation.
            assert!(crate::opencode_trust::revoke_opencode_profile_trust(
                &root,
                &config.roles[&HarnessRole::ImplementMedium]
            )?);
        }
        app.handle_tui_message_with_sender(message, &tx);
    }
    assert!(launches().is_empty());
    assert!(app.focused_chat().unwrap().is_draft);
    assert_eq!(app.composer.prompt, "keep this draft");
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|e| e.contains("authorization changed")),
        "{:?}",
        app.error_message
    );
    let records = load_interactive_sessions(&root)?;
    let turn = &records[0].turns[0];
    assert!(turn.approval.is_none());
    assert_eq!(turn.acp_launch.as_ref().unwrap().submitted, Some(false));
    Ok(())
}

#[tokio::test]
async fn interactive_permissions_codex_rechecks_after_thread_open() -> anyhow::Result<()> {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    let (_tmp, root) = temp_git_root();
    write_forgra_config(
        &root,
        r#"{
        "roles":{"implement_medium":"work"},
        "harness_profiles":{"work":{"harness":"codex","codex_sandbox":"danger_full_access"}}
    }"#,
    );
    let config = crate::runtime_config::load_validated_forgra_config(&root)?;
    crate::codex_trust::trust_codex_config(&root, &config)?;
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.open_chat_draft(Codex, Default, 0);
    app.composer.set_prompt("recover me".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )?;
    while app.focused_chat().unwrap().status.is_running() {
        let msg = receive_tui_message(&mut rx).await;
        if matches!(
            &msg,
            TuiMessage::Session(TuiSessionMessage::CodexEvent {
                event: CodexSessionEvent::Started { .. },
                ..
            })
        ) {
            // The worker is waiting for the TUI to save the thread ID.
            assert!(crate::codex_trust::revoke_codex_profile_trust(
                &root, "work"
            )?);
        }
        app.handle_tui_message_with_sender(msg, &tx);
    }
    let requests = fs::read_to_string(root.join("requests.jsonl"))?;
    assert!(requests.contains("danger-full-access"));
    assert!(!requests.contains("turn/start"));
    assert_eq!(app.composer.prompt, "recover me");
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|e| e.contains("authorization changed"))
    );
    Ok(())
}

#[tokio::test]
async fn interactive_permissions_codex_rejects_conflicting_sandbox_before_submission()
-> anyhow::Result<()> {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    for case in ["unsafe", "other-root"] {
        check_conflicting_codex_permissions(case).await?;
    }
    Ok(())
}

async fn check_conflicting_codex_permissions(case: &str) -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    fs::write(root.join("native-policy"), case)?;
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.open_chat_draft(Codex, Plan, 0);
    app.composer.set_prompt("inspect".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )?;
    while app.focused_chat().unwrap().status.is_running() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    let requests = fs::read_to_string(root.join("requests.jsonl"))?;
    assert!(requests.contains("read-only"));
    assert!(!requests.contains("turn/start"));
    assert_eq!(app.composer.prompt, "inspect");
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|e| e.contains("different chat permissions"))
    );
    Ok(())
}

async fn check_interactive_requests(provider: InteractiveHarness) -> anyhow::Result<()> {
    for policy in [
        None,
        Some(AskUser),
        Some(Auto),
        Some(ProviderAuto),
        Some(FullAccess),
    ] {
        for mode in [Default, Plan, Review] {
            let (_tmp, root) = temp_git_root();
            write_forgra_config(&root, &profile(provider, policy));
            let cfg = crate::runtime_config::load_validated_forgra_config(&root)?;
            let requested = policy.unwrap_or(AskUser);
            let expected = match (provider, mode, requested) {
                (_, Plan | Review, ProviderAuto) => Auto,
                _ => requested,
            };
            match provider {
                InteractiveHarness::Claude => {
                    unreachable!("Claude uses the embedded adapter fixture")
                }
                InteractiveHarness::Copilot => unreachable!("covered by Copilot ACP fixture"),
                Codex if requested == FullAccess => {
                    crate::codex_trust::trust_codex_config(&root, &cfg)?;
                }
                Codex if requested == ProviderAuto => {
                    fs::write(root.join("native-policy"), "confirmed")?
                }
                Codex => (),
                Antigravity => fs::write(root.join("approval-test"), "")?,
                OpenCode => {
                    crate::opencode_trust::trust_opencode_config(&root, &cfg)?;
                }
                Muse => {
                    use crate::muse_trust::{Action, Scope, update};
                    super::chat::muse_consent_fixture(&root);
                    update(&root, Action::Grant, Some(Scope::UnsandboxedShell))?;
                    update(
                        &root,
                        Action::Grant,
                        Some(if expected == FullAccess {
                            Scope::ChatFullAccess
                        } else {
                            Scope::Chat
                        }),
                    )?;
                }
            }
            let mut app = test_app(root.clone());
            let (tx, mut rx) = mpsc::unbounded_channel();
            let (logs, _) = mpsc::unbounded_channel();
            app.open_chat_draft(provider, Default, 0);
            let reopen = mode == Plan && policy == Some(AskUser);
            if reopen {
                app.composer.chat_approval = Some(Auto);
            }
            app.seed_permission_preview(provider, mode);
            let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
            if mode == Review {
                app.open_review();
                assert_review_heading(&render_to_text(&mut app, 180, 35), expected.display_label());
                app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)?;
            }
            let prefix = match mode {
                Default => "",
                Plan => "/plan ",
                Review => "/review ",
            };
            app.composer
                .set_prompt(format!("{prefix}INTERACTIVE_APPROVAL_PROBE"));
            let header = {
                let _guard = super::super::guarded_fs::forbid_io();
                composer_header_line_text(&mut app, 240, 35)
            };
            assert_no_interactive_difficulty_labels(&header);
            let label = expected.display_label();
            if mode == Default {
                assert!(header.contains(label), "{header}");
                assert!(!header.contains(&format!("Default / {label}")), "{header}");
            } else {
                let suffix = format!("{} / {label}", mode.label());
                assert!(header.contains(&suffix), "{header}");
                assert_eq!(header.matches(mode.label()).count(), 1, "{header}");
            }
            if requested != expected {
                let why = "needs writable Default chat";
                let detail = format!("Requested {} · {why}", requested.display_label());
                assert!(header.contains(&detail), "{header}");
            }
            app.handle_key(enter, &tx, &logs)?;
            while app.focused_chat().unwrap().status.is_running() {
                app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
                assert!(app.pending_user_question_dialog().is_none());
            }
            assert!(
                app.error_message.is_none(),
                "{provider:?} {mode:?} {policy:?} {:?}",
                app.error_message
            );
            let records = load_interactive_sessions(&root)?;
            let turn = &records[0].turns[0];
            let launch = turn.acp_launch.as_ref().unwrap();
            assert_eq!(launch.preset, mode);
            assert_eq!(launch.harness_options.approval_policy, Some(expected));
            let audit = turn.approval.as_ref().unwrap();
            assert_eq!(
                (audit.requested, audit.effective),
                (requested, expected),
                "{provider:?} {mode:?}"
            );
            if requested != expected {
                assert!(audit.reason.is_some());
            }
            if reopen {
                drop(app);
                let mut reopened = test_app(root.clone());
                validate_restored_chat(&mut reopened).await;
                reopened.open_interactive_session_card(records[0].id);
                assert_eq!(reopened.composer.chat_approval, Some(Auto), "{provider:?}");
                reopened.set_chat_preset(Default);
                reopened.seed_permission_preview(provider, Default);
                let header = composer_header_line_text(&mut reopened, 180, 35);
                assert!(
                    header.contains(Auto.display_label()),
                    "{provider:?} {header}"
                );
            }
            match provider {
                InteractiveHarness::Claude => {
                    unreachable!("Claude uses the embedded adapter fixture")
                }
                InteractiveHarness::Copilot => unreachable!("covered by Copilot ACP fixture"),
                Codex => {
                    let requests = fs::read_to_string(root.join("requests.jsonl"))?;
                    let turn = requests
                        .lines()
                        .find(|line| line.contains("turn/start"))
                        .unwrap();
                    let sandbox = match audit.sandbox {
                        ReadOnly => "readOnly",
                        WorkspaceWrite => "workspaceWrite",
                        DangerFullAccess => "dangerFullAccess",
                    };
                    assert!(
                        turn.contains(sandbox) && turn.contains("INTERACTIVE_APPROVAL_PROBE"),
                        "{turn}"
                    );
                    assert_eq!(turn.contains("auto_review"), expected == ProviderAuto);
                }
                Antigravity => {
                    let args = fs::read_to_string(root.join("approval-args"))?;
                    let expected_args = if expected == FullAccess {
                        "acp --dangerously-skip-permissions"
                    } else if mode != Default || expected == ProviderAuto {
                        "acp --sandbox"
                    } else {
                        "acp"
                    };
                    assert_eq!(args, expected_args, "{mode:?} {policy:?}");
                    let requests = fs::read_to_string(root.join("requests.jsonl"))?;
                    assert!(requests.lines().any(|l| l.contains("session/prompt")
                        && l.contains("INTERACTIVE_APPROVAL_PROBE")));
                    assert_eq!(
                        audit.provider_setting,
                        if mode == Plan {
                            "plan"
                        } else if expected == ProviderAuto {
                            "auto"
                        } else {
                            "default"
                        }
                    );
                }
                OpenCode => {
                    let agent = fs::read_to_string(root.join(".git/approval-agent"))?;
                    assert_eq!(
                        agent,
                        if mode == Plan || mode == Review && expected != FullAccess {
                            "forgra-readonly"
                        } else {
                            "build"
                        }
                    );
                    assert_eq!(audit.provider_setting, agent);
                }
                Muse => {
                    let launches = fs::read_to_string(root.join(".git/muse-fixture/launches"))?;
                    let expected_args = match mode {
                        Default => "serve --disable-sandbox",
                        Plan if expected == FullAccess => "serve --disable-sandbox --disable-write",
                        Plan => "serve --disable-sandbox --disable-write --disable-shell",
                        Review => "serve --disable-sandbox --disable-write",
                    };
                    assert_eq!(launches.trim(), expected_args);
                    let requests = fs::read_to_string(root.join(".git/muse-fixture/requests"))?;
                    assert!(
                        requests.lines().any(|l| l.contains("turn/start")
                            && l.contains("INTERACTIVE_APPROVAL_PROBE"))
                    );
                    let setting = match expected {
                        FullAccess => "allowAll",
                        ProviderAuto => "onRequest",
                        _ => "promptUnmatched",
                    };
                    assert!(requests.contains(setting), "{requests}");
                    assert_eq!(audit.provider_setting, setting);
                }
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn interactive_permissions_codex_requests() -> anyhow::Result<()> {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    check_interactive_requests(Codex).await
}

#[tokio::test]
async fn interactive_permissions_antigravity_requests() -> anyhow::Result<()> {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    check_interactive_requests(Antigravity).await
}

#[tokio::test]
async fn interactive_permissions_opencode_requests() -> anyhow::Result<()> {
    let _shim = crate::harness_adapters::opencode_acp_shim();
    check_interactive_requests(OpenCode).await
}

#[tokio::test]
async fn interactive_permissions_muse_requests() -> anyhow::Result<()> {
    check_interactive_requests(Muse).await
}

fn enter() -> KeyEvent {
    KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
}

async fn next_preview(rx: &mut mpsc::UnboundedReceiver<TuiMessage>) -> TuiMessage {
    loop {
        let message = receive_tui_message(rx).await;
        if matches!(message, TuiMessage::PermissionPreview(_)) {
            return message;
        }
    }
}

#[tokio::test]
async fn interactive_permissions_workers_ignore_obsolete_results_and_keep_last_good()
-> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    write_forgra_config(&root, &profile(Codex, Some(Auto)));
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.open_chat_draft(Codex, Default, 0);
    let (worker, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(worker);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for width in [180, 72, 180] {
            assert!(composer_header_line_text(&mut app, width, 30).contains("Loading approvals"));
        }
    }
    let stale = next_preview(&mut rx).await;
    app.seed_permission_preview(Codex, Default);
    assert!(rx.try_recv().is_err());
    write_forgra_config(&root, &profile(Codex, Some(AskUser)));
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for c in "/agy-plan ".chars() {
            app.handle_key(
                KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE),
                &tx,
                &logs,
            )?;
        }
        assert!(
            composer_header_line_text(&mut app, 180, 30)
                .contains("Plan / Antigravity · Loading approvals")
        );
    }
    app.handle_tui_message(next_preview(&mut rx).await);
    app.handle_tui_message(stale);
    assert!(
        composer_header_line_text(&mut app, 180, 30).contains("Plan / Antigravity · Ask the User")
    );
    app.composer.clear_prompt();
    app.permission_previews.invalidate();
    composer_header_line_text(&mut app, 180, 30);
    let obsolete = next_preview(&mut rx).await;
    app.permission_previews.invalidate();
    composer_header_line_text(&mut app, 180, 30);
    app.handle_tui_message(obsolete);
    assert!(composer_header_line_text(&mut app, 180, 30).contains(Auto.display_label()));
    app.handle_tui_message(next_preview(&mut rx).await);
    assert!(composer_header_line_text(&mut app, 180, 30).contains(AskUser.display_label()));
    fs::write(forgra_config_path(&root), "{")?;
    app.permission_previews.invalidate();
    composer_header_line_text(&mut app, 180, 30);
    app.handle_tui_message(next_preview(&mut rx).await);
    let _guard = super::super::guarded_fs::forbid_io();
    let header = composer_header_line_text(&mut app, 180, 30);
    assert!(
        header.contains("Stale") && header.contains(AskUser.display_label()),
        "{header}"
    );
    Ok(())
}

#[tokio::test]
async fn interactive_permissions_compare_only_after_paint_and_keep_input() -> anyhow::Result<()> {
    for repaint in [false, true] {
        let (_tmp, root) = temp_git_root();
        write_forgra_config(&root, &profile(Codex, Some(AskUser)));
        let (mut app, tx, logs) = test_app_with_channels(root.clone());
        app.open_chat_draft(Codex, Default, 0);
        app.captured_chat_launches = Some(vec![]);
        let (worker, mut rx) = mpsc::unbounded_channel();
        app.runtime_tx = Some(worker);
        app.composer.set_prompt("/plan inspect ".into());
        app.handle_composer_paste_text(&"long text\n".repeat(50));
        app.composer
            .image_attachments
            .push(composer_png_attachment("keep.png", 1, 1, 4));
        let original = app.composer.prompt.clone();
        assert!(!app.composer.collapsed_pastes.is_empty());
        composer_header_line_text(&mut app, 240, 30);
        app.handle_tui_message(next_preview(&mut rx).await);
        assert!(composer_header_line_text(&mut app, 240, 30).contains("Plan / Ask the User"));
        write_forgra_config(&root, &profile(Codex, Some(ProviderAuto)));
        app.permission_previews.invalidate();
        composer_header_line_text(&mut app, 240, 30);
        app.handle_tui_message(next_preview(&mut rx).await);
        if repaint {
            let header = composer_header_line_text(&mut app, 300, 30);
            assert!(
                header.contains(ProviderAuto.display_label())
                    && header.contains(Auto.display_label()),
                "{header}"
            );
        } else {
            let failed = app.composer.snapshot_input(0);
            app.composer.failed_inputs.push(failed);
            let _guard = super::super::guarded_fs::forbid_io();
            app.handle_key(ctrl_key('r'), &tx, &logs)?;
            for width in [240, 80, 240] {
                let screen = render_to_text(&mut app, width, 30);
                assert!(screen.contains("Recover message"));
                assert!(!screen.contains(ProviderAuto.display_label()));
            }
            app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)?;
        }
        app.handle_key(enter(), &tx, &logs)?;
        if !repaint {
            assert_permission_change(&app, Plan);
            assert_eq!(app.composer.prompt, original);
            assert_eq!(app.composer.collapsed_pastes.len(), 1);
            assert_eq!(app.composer.image_attachments.len(), 1);
            assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
            assert!(app.interactive_sessions.is_empty());
            app.handle_key(enter(), &tx, &logs)?;
        }
        let launches = app.captured_chat_launches.unwrap();
        assert_eq!(launches.len(), 1, "{:?}", app.error_message);
        assert_eq!(launches[0].preset, Plan);
        assert_eq!(launches[0].harness_options.approval_policy, Some(Auto));
    }
    Ok(())
}

#[tokio::test]
async fn interactive_permissions_review_picker_retries_same_target_and_binds_consent()
-> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.open_chat_draft(Codex, Plan, 0);
    app.captured_chat_launches = Some(vec![]);
    app.open_review();
    let (worker, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(worker);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        assert_review_heading(&render_to_text(&mut app, 130, 30), "Loading approvals…");
        render_to_text(&mut app, 50, 15);
    }
    app.handle_tui_message(next_preview(&mut rx).await);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for code in [KeyCode::Down, KeyCode::Up] {
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)?;
            assert_review_heading(&render_to_text(&mut app, 130, 30), "Ask the User");
        }
    }
    write_forgra_config(&root, REVIEW_FULL_CONFIG);
    app.handle_key(enter(), &tx, &logs)?;
    assert_permission_change(&app, Review);
    assert_eq!(app.composer.interactive_preset, Plan);
    assert!(app.review_picker.is_some() && app.opencode_view.is_none());
    {
        let _guard = super::super::guarded_fs::forbid_io();
        assert_review_heading(
            &render_to_text(&mut app, 130, 30),
            "Trust required · Full Access",
        );
    }
    let subdir = root.join("other");
    fs::create_dir(&subdir)?;
    let tab_id = app.active_pane_tab_id().unwrap();
    for change in ["text", "directory", "none"] {
        app.composer.set_prompt("/review".into());
        app.handle_key(enter(), &tx, &logs)?;
        assert!(render_to_text(&mut app, 160, 40).contains("Trust Review Full Access"));
        match change {
            "text" => app.composer.set_prompt("/review changed".into()),
            "directory" => app.codex_session_tab_mut_by_id(tab_id).unwrap().cwd = subdir.clone(),
            _ => {}
        }
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &logs)?;
        app.handle_key(enter(), &tx, &logs)?;
        if change != "none" {
            assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
            assert!(!super::super::ReviewScope::load(&root, Codex, None)?.trusted()?);
            assert!(app.review_picker.is_some());
            app.codex_session_tab_mut_by_id(tab_id).unwrap().cwd = root.clone();
        }
    }
    let launches = app.captured_chat_launches.unwrap();
    assert_eq!(launches.len(), 1, "{:?}", app.error_message);
    assert_eq!(
        launches[0].review,
        Some(super::super::ReviewTarget::Current)
    );
    assert_eq!(
        launches[0].harness_options.approval_policy,
        Some(FullAccess)
    );
    Ok(())
}

#[tokio::test]
async fn interactive_permissions_review_remembers_visible_narrow_header() -> anyhow::Result<()> {
    for (height, running) in [(10, false), (32, false), (32, true)] {
        let (_tmp, root) = temp_git_root();
        let (mut app, tx, logs) = test_app_with_channels(root.clone());
        app.open_chat_draft(Antigravity, Default, 0);
        app.captured_chat_launches = Some(vec![]);
        if running {
            let id = app.active_pane_tab_id().unwrap();
            app.composer.set_prompt("first".into());
            app.handle_key(enter(), &tx, &logs)?;
            app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
            app.handle_codex_session_event(
                id,
                CodexSessionEvent::Approval(header_approval(FullAccess)),
            );
        }
        app.open_review();
        let (worker, mut rx) = mpsc::unbounded_channel();
        app.runtime_tx = Some(worker);
        {
            let _guard = super::super::guarded_fs::forbid_io();
            render_to_text(&mut app, 20, height);
        }
        app.handle_tui_message(next_preview(&mut rx).await);
        {
            let _guard = super::super::guarded_fs::forbid_io();
            let header = composer_header_line_text(&mut app, 20, height);
            if running {
                // The header confirms the active turn, not the clipped Review preview.
                assert!(header.contains("Full Access"), "{header}");
                assert!(app.composer.displayed_permissions.is_none());
                continue;
            }
            assert_eq!(header.contains("Ask the User"), height == 32, "{header}");
        }
        write_forgra_config(&root, &profile(Antigravity, Some(FullAccess)));
        app.handle_key(enter(), &tx, &logs)?;
        if height == 32 {
            assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
            assert!(
                app.error_message
                    .as_deref()
                    .unwrap()
                    .contains("submit again")
            );
            assert!(app.review_picker.is_some());
            app.handle_key(enter(), &tx, &logs)?;
        }
        let launches = app.captured_chat_launches.unwrap();
        assert_eq!(launches.len(), 1, "{:?}", app.error_message);
        assert_eq!(
            launches[0].harness_options.approval_policy,
            Some(FullAccess)
        );
    }
    Ok(())
}

#[test]
fn interactive_permissions_review_compares_the_authorizing_grant() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    let grant = |model: &str, dangerous: bool| -> anyhow::Result<()> {
        let mut config: serde_json::Value =
            serde_json::from_str(&profile(Codex, Some(FullAccess)))?;
        let work = &mut config["harness_profiles"]["work"];
        work["model"] = json!(model);
        if dangerous {
            work["codex_sandbox"] = json!("danger_full_access");
        }
        write_forgra_config(&root, &config.to_string());
        let config = crate::runtime_config::load_validated_forgra_config(&root)?;
        crate::codex_trust::trust_codex_config(&root, &config)?;
        Ok(())
    };
    grant("first", false)?;
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.open_chat_draft(Codex, Default, 0);
    app.captured_chat_launches = Some(vec![]);
    app.open_review();
    app.seed_permission_preview(Codex, Review);
    assert_review_heading(&render_to_text(&mut app, 160, 40), "Full Access");
    let before = Snapshot::load(&root, Codex, Review, &app.composer)?;
    grant("second", false)?;
    assert!(before.same_permissions(&Snapshot::load(&root, Codex, Review, &app.composer)?));
    grant("second", true)?;
    app.handle_key(enter(), &tx, &logs)?;
    assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
    assert_permission_change(&app, Review);
    assert!(
        app.error_message
            .as_deref()
            .unwrap()
            .contains("Authorization changed")
    );
    assert!(app.review_picker.is_some());
    app.handle_key(enter(), &tx, &logs)?;
    assert_eq!(app.captured_chat_launches.unwrap().len(), 1);
    Ok(())
}

#[tokio::test]
async fn interactive_permissions_implementation_rechecks_selection_even_after_refresh()
-> anyhow::Result<()> {
    for (ask, background) in [(false, false), (false, true), (true, true)] {
        let (_tmp, root) = temp_git_root();
        let (mut app, tx, logs, id) = if ask {
            open_test_ask_plan_for_background_clear(root.clone())
        } else {
            open_test_standalone_plan(root.clone())
        };
        let (worker, mut rx) = mpsc::unbounded_channel();
        app.runtime_tx = Some(worker);
        {
            let _guard = super::super::guarded_fs::forbid_io();
            let screen = render_to_text(&mut app, 180, 32);
            assert_no_interactive_difficulty_labels(&screen);
            assert!(
                screen.contains("Implement in a clear session · Loading approvals…"),
                "{screen}"
            );
            render_to_text(&mut app, 46, 24);
        }
        app.handle_tui_message(next_preview(&mut rx).await);
        {
            let _guard = super::super::guarded_fs::forbid_io();
            for width in [180, 46, 180] {
                let screen = render_to_text(&mut app, width, 32);
                assert_no_interactive_difficulty_labels(&screen);
                if width == 180 {
                    assert!(
                        screen.contains("Implement in a clear session · Ask the User"),
                        "{screen}"
                    );
                    assert!(!screen.contains("Ask the User ·"), "{screen}");
                }
            }
        }
        write_forgra_config(&root, &profile(Codex, Some(Auto)));
        if background {
            plan_number_key(&mut app, &tx, '2');
            let pending = app.pending_plan_choice.clone().unwrap();
            app.seed_permission_preview(Codex, Default);
            render_to_text(&mut app, 180, 32);
            app.open_core_tab(MainView::Dashboard);
            let active = app.active_pane_tab_id();
            app.service_pending_plan_choice(pending.deadline, &tx)?;
            assert_eq!(active, app.active_pane_tab_id());
            assert!(
                app.error_message
                    .as_deref()
                    .is_some_and(|error| error.contains("Background implementation"))
            );
        } else {
            app.handle_key(enter(), &tx, &logs)?;
        }
        let tab = app.codex_session_tab_ref_by_id(id).unwrap();
        let proposal = tab.proposal.as_ref().unwrap();
        assert!(proposal.chat.is_none());
        assert_eq!(
            proposal.dialog.as_ref().unwrap().selected,
            if background {
                PlanChoice::ImplementClear
            } else {
                PlanChoice::ImplementCurrent
            }
        );
        assert_permission_change(&app, Default);
        assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
        app.activate_tab_by_id(id);
        app.handle_key(enter(), &tx, &logs)?;
        let launches = app.captured_chat_launches.unwrap();
        assert_eq!(launches.len(), 1, "{:?}", app.error_message);
        assert_eq!(launches[0].harness_options.approval_policy, Some(Auto));
    }
    Ok(())
}

#[test]
fn interactive_permissions_plan_replacement_keeps_recovery_overrides() -> anyhow::Result<()> {
    let (_tmp, root) = writable_chat_root(OpenCode);
    let (mut app, tx, _, _) = open_test_plan_for(root, OpenCode);
    let origin = app.focused_chat().unwrap().session_id;
    app.composer.chat_approval = Some(Auto);
    app.composer.opencode_approval = Some(AskUser);
    let mut input = app.composer.snapshot_input(0);
    input.prompt = "unsent".into();
    app.composer.failed_inputs.push(input);
    plan_number_key(&mut app, &tx, '2');
    let pending = app.pending_plan_choice.clone().unwrap();
    app.service_pending_plan_choice(pending.deadline, &tx)?;
    assert_ne!(app.focused_chat().unwrap().session_id, origin);
    assert_eq!(app.composer.selected_chat_override(), Some(AskUser));
    app.open_interactive_session_card(origin);
    assert_eq!(app.focused_chat().unwrap().session_id, origin);
    assert_eq!(app.composer.failed_inputs[0].prompt, "unsent");
    assert_eq!(app.composer.chat_approval, Some(Auto));
    assert_eq!(app.composer.opencode_approval, Some(AskUser));
    Ok(())
}

#[test]
fn interactive_permissions_muse_plan_consent_precedes_replacement() -> anyhow::Result<()> {
    use crate::muse_trust::{Action, Scope, update};
    for background in [false, true] {
        let (_tmp, root) = temp_git_root();
        write_forgra_config(&root, &profile(Muse, Some(FullAccess)));
        let (mut app, tx, logs, origin) = open_test_plan_for(root.clone(), Muse);
        let session = app.focused_chat().unwrap().session_id;
        app.seed_permission_preview(Muse, Default);
        {
            let _guard = super::super::guarded_fs::forbid_io();
            let screen = render_to_text(&mut app, 180, 36);
            assert_no_interactive_difficulty_labels(&screen);
            assert!(
                screen.contains("Implement plan · chat-full-access grant required · Full Access"),
                "{screen}"
            );
        }
        if background {
            plan_number_key(&mut app, &tx, '2');
            let pending = app.pending_plan_choice.clone().unwrap();
            app.open_core_tab(MainView::Dashboard);
            app.service_pending_plan_choice(pending.deadline, &tx)?;
            app.activate_tab_by_id(origin);
        } else {
            app.handle_key(enter(), &tx, &logs)?;
        }
        let screen = render_to_text(&mut app, 180, 36);
        assert!(screen.contains("chat-full-access"), "{screen}");
        assert_eq!(app.focused_chat().unwrap().session_id, session);
        write_forgra_config(&root, &profile(Muse, Some(AskUser)));
        let grant = KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE);
        app.handle_key(grant, &tx, &logs)?;
        assert!(!update(&root, Action::Inspect, None)?.enabled(Scope::ChatFullAccess));
        assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
        let plan = app.focused_chat().unwrap().proposal.as_ref().unwrap();
        assert_eq!(plan.text, "Plan body");
        assert_eq!(
            plan.dialog.as_ref().unwrap().selected,
            if background {
                PlanChoice::ImplementClear
            } else {
                PlanChoice::ImplementCurrent
            }
        );
        assert!(app.composer.prompt.is_empty());
        assert!(app.error_message.as_ref().unwrap().contains("submit again"));
        render_to_text(&mut app, 180, 36);
        app.handle_key(enter(), &tx, &logs)?;
        assert!(render_to_text(&mut app, 180, 36).contains("Writable chat"));
        app.handle_key(grant, &tx, &logs)?;
        assert!(update(&root, Action::Inspect, None)?.enabled(Scope::Chat));
        let launches = app.captured_chat_launches.unwrap();
        assert_eq!(launches.len(), 1);
        assert_eq!(launches[0].harness_options.approval_policy, Some(AskUser));
    }
    Ok(())
}

#[test]
fn interactive_permissions_ask_muse_implementation_cancel_and_grant() -> anyhow::Result<()> {
    use crate::muse_trust::{Action, Scope, update};
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, logs, origin) = open_test_plan_for(root.clone(), Muse);
    let ask = super::super::AskKey {
        task: Uuid::new_v4(),
        sequence: 0,
    };
    app.codex_session_tab_mut_by_id(origin).unwrap().ask = Some(ask);
    for key in [KeyCode::Esc, KeyCode::Char('1')] {
        plan_number_key(&mut app, &tx, '2');
        if let Some(pending) = &app.pending_plan_choice {
            app.service_pending_plan_choice(pending.deadline, &tx)?;
        }
        assert!(render_to_text(&mut app, 180, 36).contains("Writable chat"));
        app.handle_key(KeyEvent::new(key, KeyModifiers::NONE), &tx, &logs)?;
        let source = app.codex_session_tab_ref_by_id(origin).unwrap();
        assert_eq!(source.ask, Some(ask));
        let proposal = source.proposal.as_ref().unwrap();
        if key == KeyCode::Esc {
            assert!(proposal.chat.is_none());
            assert!(!update(&root, Action::Inspect, None)?.enabled(Scope::Chat));
            assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
            render_to_text(&mut app, 180, 36);
        } else {
            assert!(proposal.chat.is_some());
            assert!(update(&root, Action::Inspect, None)?.enabled(Scope::Chat));
            assert!(app.focused_chat().unwrap().ask.is_none());
            assert_eq!(app.captured_chat_launches.as_ref().unwrap().len(), 1);
        }
    }
    Ok(())
}

#[test]
fn interactive_permissions_muse_implementation_needs_git_before_replacing_plan()
-> anyhow::Result<()> {
    for digit in ['1', '2'] {
        let (_tmp, root) = temp_root();
        let (mut app, tx, logs, origin) = open_test_plan_for(root.clone(), Muse);
        let session = app.focused_chat().unwrap().session_id;
        if digit == '2' {
            plan_number_key(&mut app, &tx, digit);
            let pending = app.pending_plan_choice.clone().unwrap();
            app.open_core_tab(MainView::Dashboard);
            let active = app.active_pane_tab_id();
            app.service_pending_plan_choice(pending.deadline, &tx)?;
            assert_eq!(app.active_pane_tab_id(), active);
        } else {
            app.handle_key(enter(), &tx, &logs)?;
        }
        assert!(
            app.error_message
                .as_ref()
                .unwrap()
                .contains("Git repository")
        );
        assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
        let tab = app.codex_session_tab_ref_by_id(origin).unwrap();
        assert_eq!(tab.session_id, session);
        assert_eq!(tab.proposal.as_ref().unwrap().text, "Plan body");
        init_git_repo(&root);
        use crate::muse_trust::{Action, Scope, update};
        for scope in [Scope::Chat, Scope::UnsandboxedShell] {
            update(&root, Action::Grant, Some(scope))?;
        }
        app.activate_tab_by_id(origin);
        app.handle_key(enter(), &tx, &logs)?;
        let launches = app.captured_chat_launches.unwrap();
        assert_eq!(launches.len(), 1, "{:?}", app.error_message);
        assert_eq!(launches[0].preset, Default);
    }
    Ok(())
}

#[test]
fn interactive_permissions_same_label_changes_and_unrelated_edits() -> anyhow::Result<()> {
    let (_temp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.captured_chat_launches = Some(vec![]);
    app.open_chat_draft(Codex, Default, 0);
    app.composer.set_prompt("inspect".into());
    let load = || Snapshot::load(&root, Codex, Default, &app.composer);
    let before = load()?;
    write_forgra_config(
        &root,
        r#"{"roles":{"implement_medium":"work"},"harness_profiles":{"work":{"harness":"codex","model":"example","effort":"low","codex_service_tier":"fast"}}}"#,
    );
    assert!(before.same_permissions(&load()?));
    app.seed_permission_preview(Codex, Default);
    assert!(composer_header_line_text(&mut app, 170, 32).contains("Ask the User"));
    write_forgra_config(
        &root,
        r#"{"roles":{"implement_medium":"work"},"harness_profiles":{"work":{"harness":"codex","codex_sandbox":"read_only"}}}"#,
    );
    app.handle_key(enter(), &tx, &logs)?;
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|e| e.contains("read-only") && e.contains("submit again")),
        "{:?}",
        app.error_message
    );
    assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
    app.handle_key(enter(), &tx, &logs)?;
    assert_eq!(
        app.captured_chat_launches.unwrap()[0]
            .harness_options
            .codex_sandbox,
        Some(ReadOnly)
    );
    Ok(())
}

#[test]
fn interactive_permissions_overlay_preserves_visible_baseline() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.open_chat_draft(Codex, Default, 0);
    app.captured_chat_launches = Some(vec![]);
    app.composer.set_prompt("unchanged draft".into());
    app.seed_permission_preview(Codex, Default);
    assert!(composer_header_line_text(&mut app, 140, 28).contains("Ask the User"));
    app.handle_key(ctrl_key('p'), &tx, &logs)?;
    assert!(app.command_palette.is_some());
    write_forgra_config(&root, &profile(Codex, Some(Auto)));
    app.seed_permission_preview(Codex, Default);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for width in [100, 70, 100] {
            render_to_text(&mut app, width, 20);
        }
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)?;
    }
    app.handle_key(enter(), &tx, &logs)?;
    assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
    assert_eq!(app.composer.prompt, "unchanged draft");
    assert!(app.error_message.unwrap().contains("submit again"));
    Ok(())
}

#[test]
fn interactive_permissions_provider_picker_preserves_explicit_selections() -> anyhow::Result<()> {
    use crate::harness_adapters::CodexServiceTier;
    let (_tmp, root) = temp_git_root();
    write_forgra_config(&root, &profile(OpenCode, Some(Auto)));
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.open_chat_draft(Codex, Default, 0);
    app.captured_chat_launches = Some(vec![]);
    app.composer.chat_approval = Some(AskUser);
    let codex = app.composer.active_target_config_mut();
    codex.model = Some("saved-codex".into());
    codex.effort = Some("high".into());
    codex.codex_service_tier = Some(CodexServiceTier::Fast);
    app.composer
        .targets
        .entry(OpenCode)
        .or_default()
        .agent_selection = AgentSelection::Explicit("custom".into());

    for provider in [OpenCode, Codex] {
        let selected = InteractiveHarness::all()
            .position(|h| h == provider)
            .unwrap();
        app.composer.popover = Some(ComposerPopover::Target { selected });
        app.handle_composer_popover_key(enter());
        assert_eq!(app.focused_chat().unwrap().harness, provider);
        let options = app.interactive_harness_options(provider, Default);
        assert_eq!(options.approval_policy, Some(AskUser));
        if provider == OpenCode {
            assert_eq!(options.opencode_agent.as_deref(), Some("custom"));
            assert_eq!(options.codex_service_tier, None);
        }
    }
    app.composer.set_prompt("hello".into());
    app.handle_key(enter(), &tx, &logs)?;
    let options = &app.captured_chat_launches.unwrap()[0].harness_options;
    assert_eq!(options.approval_policy, Some(AskUser));
    assert_eq!(options.codex_service_tier, Some(CodexServiceTier::Fast));
    assert_eq!(options.model.as_deref(), Some("saved-codex"));
    assert_eq!(options.effort.as_deref(), Some("high"));
    assert!(options.opencode_agent.is_none());
    Ok(())
}

#[test]
fn interactive_permissions_shortcut_keeps_controls_on_the_selected_provider() -> anyhow::Result<()>
{
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.open_chat_draft(Muse, Default, 0);
    app.captured_chat_launches = Some(vec![]);
    for (provider, model) in [(Muse, "saved-muse"), (Codex, "saved-codex")] {
        app.composer.targets.entry(provider).or_default().model = Some(model.into());
    }
    app.composer.set_prompt("/codex-plan inspect".into());
    app.seed_permission_preview(Codex, Plan);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let header = composer_header_line_text(&mut app, 200, 30);
        assert!(header.contains("Muse / saved-muse"), "{header}");
        assert!(
            header.contains("Codex") && header.contains("Ask the User"),
            "{header}"
        );
        assert!(!header.contains("saved-codex"));
    }
    app.handle_key(enter(), &tx, &logs)?;
    assert_eq!(app.focused_chat().unwrap().harness, Codex);
    assert!(composer_header_line_text(&mut app, 200, 30).contains("saved-codex"));
    app.handle_key(enter(), &tx, &logs)?;
    let launch = &app.captured_chat_launches.unwrap()[0];
    assert_eq!(launch.preset, Plan);
    assert_eq!(launch.harness_options.model.as_deref(), Some("saved-codex"));
    Ok(())
}

#[test]
fn interactive_permissions_dashboard_shortcuts_show_each_mode_once() {
    for provider in InteractiveHarness::all() {
        let (_tmp, root) = writable_chat_root(provider);
        let mut app = test_app(root);
        app.set_side_panel_visible(false);
        for mode in InteractivePreset::all() {
            let suffix = match mode {
                Default => "",
                Plan => "-plan",
                Review => "-review",
            };
            app.composer
                .set_prompt(format!("/{}{suffix} inspect", provider.id()));
            for ready in [false, true] {
                let policy = if ready {
                    app.seed_permission_preview(provider, mode);
                    "Ask the User"
                } else {
                    "Loading approvals…"
                };
                let _guard = super::super::guarded_fs::forbid_io();
                let expected = format!("{} / {} / {policy}", provider.label(), mode.label());
                let trusted_review =
                    ready && provider == InteractiveHarness::Claude && mode == Review;
                for width in [180, 72, 180] {
                    let header = composer_header_line_text(&mut app, width, 32);
                    let (preview, _) = header.split_once('[').expect("composer toggle");
                    let detail = if trusted_review && width == 180 {
                        " · Requested Ask the User · Review shell commands can change files in the checkout"
                    } else {
                        ""
                    };
                    assert_eq!(preview.trim(), format!("{expected}{detail}"));
                }
            }
        }
    }
}

#[test]
fn interactive_permissions_dashboard_shortcut_keeps_displayed_policy() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.captured_chat_launches = Some(vec![]);
    assert_eq!(app.composer.mode, ComposerMode::Workflow);
    app.composer.set_prompt("/agy-plan inspect".into());
    app.seed_permission_preview(Antigravity, Plan);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let header = composer_header_line_text(&mut app, 220, 35);
        assert!(
            header.contains("Antigravity") && header.contains("Ask the User"),
            "{header}"
        );
    }
    app.handle_key(enter(), &tx, &logs)?;
    assert_eq!(app.composer.prompt, "inspect");
    write_forgra_config(&root, &profile(Antigravity, Some(Auto)));
    // Press Enter again before the new tab has been painted.
    app.handle_key(enter(), &tx, &logs)?;
    assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
    assert_eq!(app.composer.prompt, "inspect");
    assert!(
        app.error_message
            .as_deref()
            .unwrap()
            .contains("submit again")
    );
    app.handle_key(enter(), &tx, &logs)?;
    let launches = app.captured_chat_launches.unwrap();
    assert_eq!(launches[0].preset, Plan);
    assert_eq!(launches[0].harness_options.approval_policy, Some(Auto));
    Ok(())
}

#[test]
fn interactive_permissions_dashboard_rechecks_reused_draft_override() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.captured_chat_launches = Some(vec![]);
    let dashboard = app.active_pane_tab_id().unwrap();
    app.open_chat_draft(Codex, Default, 0);
    let draft = app.active_pane_tab_id();
    app.composer.chat_approval = Some(FullAccess);
    app.activate_tab_by_id(dashboard);
    app.focus_pane = FocusPane::Composer;
    app.composer.set_prompt("/codex inspect".into());
    app.seed_permission_preview(Codex, Default);
    assert!(composer_header_line_text(&mut app, 220, 35).contains("Ask the User"));
    app.handle_key(enter(), &tx, &logs)?;
    assert_eq!(app.active_pane_tab_id(), draft);
    app.handle_key(enter(), &tx, &logs)?;
    assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
    assert_eq!(app.composer.prompt, "inspect");
    assert!(
        app.error_message
            .as_deref()
            .unwrap()
            .contains("Full Access")
    );
    Ok(())
}

fn finish_chat_turn(app: &mut TuiApp, id: u64) {
    let tab = app.focused_chat().unwrap();
    let terminal = InteractiveSessionTerminalResult::successful(
        tab.session_id,
        tab.active_turn_index.unwrap(),
        tab.turn_generation,
        None,
        OffsetDateTime::now_utc(),
        StepUsageMetrics::default(),
        vec![],
    );
    app.handle_codex_session_event(
        id,
        CodexSessionEvent::Finished {
            proposal: None,
            terminal: Box::new(terminal),
        },
    );
}

#[test]
fn interactive_permissions_fresh_completion_compares_visible_replay_mode() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.open_chat_draft(Codex, Plan, 0);
    app.captured_chat_launches = Some(vec![]);
    app.composer.set_prompt("original".into());
    let id = app.active_pane_tab_id().unwrap();
    app.handle_key(enter(), &tx, &logs)?;
    app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
    finish_chat_turn(&mut app, id);
    app.set_chat_preset(Default);
    app.seed_permission_preview(Codex, Default);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        composer_header_line_text(&mut app, 160, 32);
        for ch in "/fresh".chars() {
            let key = KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE);
            app.handle_key(key, &tx, &logs)?;
        }
        assert_eq!(app.composer.prompt, "/fresh");
        assert!(app.composer.slash_completion.is_some());
        assert!(composer_header_line_text(&mut app, 160, 32).contains("Loading approvals"));
    }
    app.seed_permission_preview(Codex, Plan);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let header = composer_header_line_text(&mut app, 160, 32);
        assert!(header.contains("Plan / Ask the User"), "{header}");
    }
    write_forgra_config(&root, &profile(Codex, Some(Auto)));
    app.seed_permission_preview(Codex, Plan);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let screen = render_to_text(&mut app, 80, 6);
        assert!(!screen.contains(Auto.display_label()), "{screen}");
    }
    app.handle_key(enter(), &tx, &logs)?;
    assert_eq!(app.captured_chat_launches.as_ref().unwrap().len(), 1);
    assert_eq!(app.composer.prompt, "/fresh");
    assert!(app.error_message.as_ref().unwrap().contains("submit again"));
    app.handle_key(enter(), &tx, &logs)?;
    let launches = app.captured_chat_launches.unwrap();
    assert_eq!(launches[1].preset, Plan);
    assert_eq!(launches[1].harness_options.approval_policy, Some(Auto));
    Ok(())
}

#[test]
fn interactive_permissions_fresh_restores_original_mode_and_checks_generation() -> anyhow::Result<()>
{
    for bare in [false, true] {
        let (_tmp, root) = temp_git_root();
        let (mut app, tx, logs) = test_app_with_channels(root.clone());
        app.open_chat_draft(Codex, Plan, 0);
        app.captured_chat_launches = Some(vec![]);
        app.composer.chat_approval = Some(Auto);
        app.composer.set_prompt("original".into());
        let id = app.active_pane_tab_id().unwrap();
        app.handle_key(enter(), &tx, &logs)?;
        app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
        let tab = app.focused_chat().unwrap();
        let identity = CodexSessionTurnIdentity {
            tab_id: id,
            session_id: tab.session_id,
            turn_index: tab.active_turn_index.unwrap(),
            turn_generation: tab.turn_generation,
        };
        let approval = |identity| {
            TuiMessage::Session(TuiSessionMessage::CodexEvent {
                identity,
                event: CodexSessionEvent::Approval(header_approval(FullAccess)),
            })
        };
        for stale in [
            CodexSessionTurnIdentity {
                session_id: Uuid::new_v4(),
                ..identity
            },
            CodexSessionTurnIdentity {
                turn_index: identity.turn_index + 1,
                ..identity
            },
            CodexSessionTurnIdentity {
                turn_generation: identity.turn_generation + 1,
                ..identity
            },
        ] {
            app.handle_tui_message(approval(stale));
            assert!(app.interactive_sessions[0].turns[0].approval.is_none());
        }
        app.handle_tui_message(approval(identity));
        assert!(composer_header_line_text(&mut app, 180, 32).contains("Full Access"));
        let tab = app.codex_session_tab_mut_by_id(id).unwrap();
        let original_index = tab.active_turn_index;
        tab.active_turn_index = Some(u32::MAX);
        assert!(!composer_header_line_text(&mut app, 180, 32).contains("Full Access"));
        let tab = app.codex_session_tab_mut_by_id(id).unwrap();
        tab.active_turn_index = original_index;
        let original_id = tab.session_id;
        tab.session_id = Uuid::new_v4();
        assert!(!composer_header_line_text(&mut app, 180, 32).contains("Full Access"));
        let tab = app.codex_session_tab_mut_by_id(id).unwrap();
        tab.session_id = original_id;
        tab.turn_generation += 1;
        assert!(!composer_header_line_text(&mut app, 180, 32).contains("Full Access"));
        app.codex_session_tab_mut_by_id(id).unwrap().status = CodexSessionStatus::Idle;
        app.set_chat_preset(Default);
        app.composer
            .set_prompt(if bare { "/fresh" } else { "/fresh new" }.into());
        let expected = if bare { Plan } else { Default };
        app.seed_permission_preview(Codex, expected);
        let label = if bare { AskUser } else { Auto };
        assert!(composer_header_line_text(&mut app, 180, 32).contains(label.display_label()));
        app.handle_key(enter(), &tx, &logs)?;
        let launches = app.captured_chat_launches.unwrap();
        assert_eq!(launches[1].preset, expected);
        assert_eq!(launches[1].harness_options.approval_policy, Some(label));
        assert_eq!(app.composer.chat_approval, Some(Auto));
    }
    Ok(())
}

#[test]
fn interactive_permissions_manual_recovery_restores_mode_and_resolves_again() -> anyhow::Result<()>
{
    for newer in [false, true] {
        let (_tmp, root) = temp_git_root();
        let (mut app, tx, logs) = test_app_with_channels(root.clone());
        app.open_chat_draft(Codex, Plan, 0);
        app.captured_chat_launches = Some(vec![]);
        app.composer.set_prompt("unsent".into());
        app.handle_key(enter(), &tx, &logs)?;
        app.set_chat_preset(Default);
        if newer {
            app.composer.set_prompt("newer".into());
        }
        app.handle_codex_session_event(
            app.active_pane_tab_id().unwrap(),
            CodexSessionEvent::Failed {
                error: "startup failed".into(),
            },
        );
        if newer {
            assert_eq!(app.composer.prompt, "newer");
            assert_eq!(app.composer.interactive_preset, Default);
            app.composer.clear_prompt();
            app.handle_key(ctrl_key('r'), &tx, &logs)?;
            app.handle_key(enter(), &tx, &logs)?;
        }
        assert_eq!(app.composer.interactive_preset, Plan);
        assert_eq!(app.composer.prompt, "unsent");
        write_forgra_config(&root, &profile(Codex, Some(Auto)));
        app.handle_key(enter(), &tx, &logs)?;
        let launches = app.captured_chat_launches.unwrap();
        assert_eq!(launches[1].preset, Plan);
        assert_eq!(launches[1].harness_options.approval_policy, Some(Auto));
    }
    Ok(())
}

#[test]
fn interactive_permissions_review_recovery_while_running_keeps_review() -> anyhow::Result<()> {
    for finish in [false, true] {
        let (_tmp, root) = temp_git_root();
        let (mut app, tx, logs) = test_app_with_channels(root.clone());
        app.open_chat_draft(Antigravity, Default, 0);
        app.captured_chat_launches = Some(vec![]);
        app.composer.chat_approval = Some(FullAccess);
        let tab = app.active_pane_tab_id().unwrap();
        app.composer.set_prompt("/review original".into());
        app.handle_key(enter(), &tx, &logs)?;
        app.handle_codex_session_event(tab, CodexSessionEvent::PromptSent);
        app.composer.set_prompt("clarification".into());
        app.handle_key(enter(), &tx, &logs)?;
        let record = &app.interactive_sessions[0];
        let (saved, _) = tokio::sync::oneshot::channel();
        app.handle_codex_session_event(
            tab,
            CodexSessionEvent::Delivery {
                session: record.id,
                id: record.turns[0].steering[0].id,
                status: crate::acp::Delivery::NotSent,
                saved,
            },
        );
        app.handle_key(ctrl_key('r'), &tx, &logs)?;
        app.handle_key(enter(), &tx, &logs)?;
        assert!(app.composer.prompt.contains("clarification"));
        if finish {
            finish_chat_turn(&mut app, tab);
            write_forgra_config(&root, &profile(Antigravity, Some(Auto)));
            app.seed_permission_preview(Antigravity, Review);
            let _guard = super::super::guarded_fs::forbid_io();
            let header = composer_header_line_text(&mut app, 160, 32);
            assert!(header.contains("Review / Auto (Conservative)"), "{header}");
        }
        app.handle_key(enter(), &tx, &logs)?;
        if finish {
            let replacement = app.active_pane_tab_id().unwrap();
            assert_ne!(replacement, tab);
            app.handle_codex_session_event(
                replacement,
                CodexSessionEvent::Failed {
                    error: "startup failed".into(),
                },
            );
            assert_eq!(app.composer.prompt, "clarification");
            assert_eq!(app.composer.chat_approval, Some(FullAccess));
            app.handle_key(enter(), &tx, &logs)?;
            let launches = app.captured_chat_launches.unwrap();
            assert_eq!(launches.len(), 3);
            for launch in &launches[1..] {
                assert_eq!(launch.preset, Review);
                assert_eq!(launch.harness_options.approval_policy, Some(Auto));
                assert!(launch.prompt.contains("clarification"));
            }
        } else {
            assert_eq!(app.captured_chat_launches.unwrap().len(), 1);
            let retried = &app.interactive_sessions[0].turns[0].steering[1];
            assert_eq!(retried.launch.preset, Review);
            assert_eq!(retried.original, "clarification");
        }
    }
    Ok(())
}

#[test]
fn interactive_permissions_ask_correction_requires_an_ask_composer() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    let (task, _) = write_completed_ask_task(&root, "ask", "question", "answer");
    let mut app = test_app(root.clone());
    app.continue_ask(task);
    let key = app.focused_ask().unwrap();
    let mut record = key.load(&root)?.unwrap();
    let index = record.push_running_turn(None, None);
    record
        .ask
        .as_mut()
        .unwrap()
        .launches
        .insert(index, codex_launch_options("original"));
    record.turns[0].steering.push(SteeringSubmission {
        id: Uuid::new_v4(),
        status: crate::acp::Delivery::NotSent,
        launch: codex_launch_options("correction"),
        original: "correction".into(),
        fallback_turn: None,
        queued_before: 0,
        position: 0,
    });
    record.mark_terminal(InteractiveSessionStatus::Failed);
    save_interactive_session(&root, &record)?;
    save_tui_state(&root, capture_tui_state(&app))?;
    drop(app);

    let mut app = test_app(root);
    assert!(app.focused_chat().unwrap().transcript_only);
    assert!(app.handle_recovery_key(ctrl_key('r')));
    assert!(app.handle_recovery_key(enter()));
    assert_eq!(app.focused_ask(), Some(key));
    assert!(!app.composer.has_chat_input());
    assert!(app.error_message.take().unwrap().contains("Ask"));

    app.close_active_tab();
    app.continue_ask(task);
    assert!(!app.focused_chat().unwrap().transcript_only);
    assert!(app.handle_recovery_key(ctrl_key('r')));
    assert!(app.handle_recovery_key(enter()));
    assert_eq!(app.focused_ask(), Some(key));
    assert_eq!(app.composer.prompt, "correction");
    Ok(())
}

#[test]
fn interactive_permissions_recovered_corrections_use_the_original_role() -> anyhow::Result<()> {
    for mode in [Default, Plan, Review] {
        let (_tmp, root) = temp_git_root();
        let (mut app, tx, logs) = test_app_with_channels(root.clone());
        app.open_chat_draft(Antigravity, mode.persistent(), 0);
        app.captured_chat_launches = Some(vec![]);
        app.composer.chat_approval = Some(FullAccess);
        let tab = app.active_pane_tab_id().unwrap();
        app.composer.set_prompt(if mode == Review {
            "/review original".into()
        } else {
            "original".into()
        });
        app.handle_key(enter(), &tx, &logs)?;
        app.handle_codex_session_event(tab, CodexSessionEvent::PromptSent);
        app.composer.set_prompt("clarification".into());
        app.handle_key(enter(), &tx, &logs)?;
        assert_eq!(app.interactive_sessions[0].turns[0].steering.len(), 1);
        app.handle_codex_session_event(tab, CodexSessionEvent::Stopped);
        app.set_chat_preset(if mode == Default { Plan } else { Default });
        if mode == Plan {
            app.codex_session_tab_mut_by_id(tab)
                .unwrap()
                .transcript_only = true;
        }
        write_forgra_config(&root, &profile(Antigravity, Some(Auto)));
        app.handle_key(ctrl_key('r'), &tx, &logs)?;
        app.handle_key(enter(), &tx, &logs)?;
        assert_eq!(app.captured_chat_launches.as_ref().unwrap().len(), 1);
        assert_eq!(app.focused_chat().unwrap().harness, Antigravity);
        assert_eq!(app.active_pane_tab_id() != Some(tab), mode == Plan);
        app.handle_key(enter(), &tx, &logs)?;
        let launches = app.captured_chat_launches.unwrap();
        assert_eq!(launches.len(), 2, "{:?}", app.error_message);
        assert_eq!(launches[1].preset, mode);
        assert!(launches[1].prompt.contains("clarification"));
        assert_eq!(
            launches[1].harness_options.approval_policy,
            Some(if mode == Default { FullAccess } else { Auto })
        );
    }
    Ok(())
}

#[test]
fn interactive_permissions_picker_distinguishes_matching_explicit_policy() -> anyhow::Result<()> {
    for provider in InteractiveHarness::all() {
        let (_tmp, root) = temp_git_root();
        write_forgra_config(&root, &profile(provider, Some(AskUser)));
        let (mut app, tx, logs) = test_app_with_channels(root);
        app.open_chat_draft(provider, Default, 0);
        app.runtime_tx = Some(tx.clone());
        for selected in [0, 1] {
            app.composer.set_prompt("/approval".into());
            {
                let _guard = super::super::guarded_fs::forbid_io();
                app.handle_key(enter(), &tx, &logs)?;
                assert!(matches!(app.composer.popover,
                    Some(ComposerPopover::ChatApproval {selected: index}) if index == selected));
                for width in [160, 64, 160] {
                    render_to_text(&mut app, width, 32);
                }
                let direction = if selected == 0 {
                    KeyCode::Down
                } else {
                    KeyCode::Up
                };
                app.handle_composer_popover_key(KeyEvent::new(direction, KeyModifiers::NONE));
            }
            app.handle_composer_popover_key(enter());
            assert_eq!(
                app.composer.chat_approval,
                (selected == 0).then_some(AskUser)
            );
        }
    }
    Ok(())
}

#[test]
fn interactive_permissions_opencode_compares_only_required_profile_grants() -> anyhow::Result<()> {
    use crate::opencode_trust::chat::Scope;

    let (_tmp, root) = temp_git_root();
    let grant = |name: &str, model: &str| -> anyhow::Result<()> {
        write_forgra_config(
            &root,
            &json!({
                "roles": {"implement_medium": name},
                "harness_profiles": {(name): {
                    "harness": "opencode", "approval_policy": "full_access", "model": model
                }}
            })
            .to_string(),
        );
        let config = crate::runtime_config::load_validated_forgra_config(&root)?;
        crate::opencode_trust::trust_opencode_config(&root, &config)?;
        Ok(())
    };
    grant("first", "provider/one")?;
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.captured_chat_launches = Some(vec![]);
    app.open_chat_draft(OpenCode, Default, 0);
    app.composer.set_prompt("inspect".into());
    app.seed_permission_preview(OpenCode, Default);
    composer_header_line_text(&mut app, 220, 32);
    let before = Snapshot::load(&root, OpenCode, Default, &app.composer)?;
    let queued = before.opencode_scope().unwrap();
    let scope = || Scope::load(&root, HarnessRole::ImplementMedium, None);
    grant("first", "provider/two")?;
    assert!(before.same_permissions(&Snapshot::load(&root, OpenCode, Default, &app.composer)?));
    queued.verify(&scope()?, true)?;
    write_tui_config(&root, r#"{"onboarding":{"model_preset":"cheap"}}"#);
    queued.verify(&scope()?, true)?;
    grant("second", "provider/two")?;
    assert!(queued.verify(&scope()?, true).is_err());
    app.handle_key(enter(), &tx, &logs)?;
    assert!(
        app.error_message
            .as_ref()
            .unwrap()
            .contains("Authorization changed")
    );
    assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
    app.handle_key(enter(), &tx, &logs)?;
    assert_eq!(app.captured_chat_launches.as_ref().unwrap().len(), 1);

    scope()?.grant(true)?;
    let load = || Snapshot::load(&root, OpenCode, Default, &app.composer);
    let independent = load()?;
    grant("third", "provider/two")?;
    assert!(independent.same_permissions(&load()?));
    let queued = independent.opencode_scope().unwrap();
    write_forgra_config(&root, &profile(OpenCode, Some(AskUser)));
    queued.verify(&scope()?, true)?;
    let other = Scope::load(&root, HarnessRole::ImplementMedium, Some("build"))?;
    assert!(queued.verify(&other, false).is_err());
    scope()?.forget()?;
    assert!(queued.verify(&scope()?, true).is_err());
    Ok(())
}

#[test]
fn interactive_permissions_agent_change_precedes_opencode_trust() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    let config = |agent: &str| {
        json!({
            "roles": {"implement_medium": "work", "plan": "work", "review_high": "work"},
            "harness_profiles": {"work": {"harness": "opencode", "opencode_agent": agent}}
        })
        .to_string()
    };
    write_forgra_config(&root, &config("first"));
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.open_chat_draft(OpenCode, Default, 0);
    app.composer.set_prompt("inspect".into());
    app.seed_permission_preview(OpenCode, Default);
    let header = composer_header_line_text(&mut app, 220, 32);
    assert!(
        header.contains("repository trust required") && header.contains(AskUser.display_label()),
        "{header}"
    );
    let readonly = |mode| Snapshot::load(&root, OpenCode, mode, &app.composer);
    let plan = readonly(Plan)?;
    let review = readonly(Review)?;
    write_forgra_config(&root, &config("second"));
    assert!(plan.same_permissions(&readonly(Plan)?));
    assert!(review.same_permissions(&readonly(Review)?));
    app.handle_key(enter(), &tx, &logs)?;
    assert!(app.opencode_view.is_none());
    assert_eq!(app.composer.prompt, "inspect");
    let error = app.error_message.as_deref().unwrap_or_default();
    assert!(
        error.contains("agent first") && error.contains("agent second"),
        "{error}"
    );
    app.handle_key(enter(), &tx, &logs)?;
    assert!(app.opencode_view.is_some());
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)?;
    assert_eq!(app.composer.prompt, "inspect");
    assert!(app.interactive_sessions.is_empty());
    Ok(())
}

#[test]
fn interactive_permissions_attachment_only_replay_retries_in_fresh_chat() -> anyhow::Result<()> {
    let (_tmp, root) = writable_chat_root(OpenCode);
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.open_chat_draft(OpenCode, Default, 0);
    app.captured_chat_launches = Some(vec![]);
    app.composer
        .text_files
        .push(super::super::opencode::Snapshot::sample());
    app.handle_key(enter(), &tx, &logs)?;
    let origin = app.active_pane_tab_id().unwrap();
    app.handle_codex_session_event(origin, CodexSessionEvent::PromptSent);
    app.codex_session_tab_mut_by_id(origin).unwrap().status = CodexSessionStatus::Idle;
    app.composer.set_prompt("/fresh".into());
    app.handle_key(enter(), &tx, &logs)?;
    let replay = app.active_pane_tab_id().unwrap();
    assert_ne!(origin, replay, "{:?}", app.error_message);
    app.handle_codex_session_event(replay, CodexSessionEvent::Stopped);
    app.activate_tab_by_id(origin);
    app.focus_pane = FocusPane::Composer;
    assert_eq!(app.composer.text_files.len(), 1);
    app.handle_key(enter(), &tx, &logs)?;
    assert_ne!(
        app.active_pane_tab_id(),
        Some(origin),
        "{:?}",
        app.error_message
    );
    let launches = app.captured_chat_launches.unwrap();
    assert_eq!(launches.len(), 3);
    assert!(launches[2].prompt.is_empty());
    let blocks = super::super::opencode::resources(&launches[2].text_files, &app.state_dir, None)?;
    assert_eq!(blocks[0]["resource"]["text"], "approved");
    Ok(())
}

#[test]
fn interactive_permissions_detached_fresh_retry_keeps_literal_slash() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    write_test_skill(&root, "inspect");
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.open_chat_draft(Codex, Default, 0);
    app.cached_skill_names = vec!["inspect".into()];
    app.captured_chat_launches = Some(vec![]);
    app.composer.set_prompt("original".into());
    app.handle_key(enter(), &tx, &logs)?;
    let origin = app.active_pane_tab_id().unwrap();
    app.handle_codex_session_event(origin, CodexSessionEvent::PromptSent);
    app.codex_session_tab_mut_by_id(origin).unwrap().status = CodexSessionStatus::Idle;
    app.composer.set_prompt("/fresh /inspect literal".into());
    app.handle_key(enter(), &tx, &logs)?;
    let linked = app.active_pane_tab_id().unwrap();
    let id = app.focused_chat().unwrap().session_id;
    assert_ne!(origin, linked);
    app.clear_chat_in_place();
    app.handle_codex_session_event(linked, CodexSessionEvent::Stopped);
    app.open_interactive_session_card(id);
    assert!(app.composer.prompt.contains("/inspect literal"));
    app.focus_pane = FocusPane::Composer;
    app.handle_key(enter(), &tx, &logs)?;
    let launches = app.captured_chat_launches.unwrap();
    assert_eq!(launches.len(), 3, "{:?}", app.error_message);
    for launch in &launches[1..] {
        assert!(launch.skill.is_none());
        assert_eq!(launch.prompt, "/inspect literal");
    }
    Ok(())
}

#[test]
fn interactive_permissions_failed_plan_replay_keeps_original_input() -> anyhow::Result<()> {
    for prompt in ["inspect", "/clear", "/inspect original", "/inspect literal"] {
        let (_tmp, root) = temp_git_root();
        write_test_skill(&root, "inspect");
        let (mut app, tx, logs) = test_app_with_channels(root.clone());
        app.open_chat_draft(Codex, Plan, 0);
        app.cached_skill_names = vec!["inspect".into()];
        app.captured_chat_launches = Some(vec![]);
        app.composer.set_prompt(format!("/plan {prompt}"));
        app.add_composer_png_attachment(composer_png_attachment("original.png", 2, 1, 4))?;
        app.handle_key(enter(), &tx, &logs)?;
        let origin = app.active_pane_tab_id().unwrap();
        app.handle_codex_session_event(origin, CodexSessionEvent::PromptSent);
        app.codex_session_tab_mut_by_id(origin).unwrap().status = CodexSessionStatus::Idle;
        app.set_chat_preset(Default);
        app.composer.set_prompt("/fresh".into());
        app.handle_key(enter(), &tx, &logs)?;
        let replay = app.active_pane_tab_id().unwrap();
        assert_ne!(origin, replay);
        app.activate_tab_by_id(origin);
        app.focus_pane = FocusPane::Composer;
        app.composer.set_prompt("newer".into());
        app.handle_codex_session_event(replay, CodexSessionEvent::Stopped);
        assert_eq!(app.composer.prompt, "newer");
        app.handle_key(enter(), &tx, &logs)?;
        app.handle_codex_session_event(origin, CodexSessionEvent::PromptSent);
        app.codex_session_tab_mut_by_id(origin).unwrap().status = CodexSessionStatus::Idle;
        app.handle_key(ctrl_key('r'), &tx, &logs)?;
        app.handle_key(enter(), &tx, &logs)?;
        assert_eq!(app.composer.prompt, format!("/fresh {prompt}"));
        assert_eq!(app.composer.interactive_preset, Plan);
        assert_eq!(app.composer.image_attachments.len(), 1);
        if prompt == "/inspect literal" {
            // A manually entered replacement with the same text is still literal.
            app.composer.clear_prompt();
            app.composer.set_prompt(format!("/fresh {prompt}"));
        }
        write_forgra_config(&root, &profile(Codex, Some(Auto)));
        app.handle_key(enter(), &tx, &logs)?;
        let launches = app.captured_chat_launches.as_ref().unwrap();
        assert_eq!(launches.len(), 4, "{:?}", app.error_message);
        assert_eq!(launches[3].preset, Plan);
        let skill = prompt == "/inspect original";
        assert_eq!(launches[3].skill.as_deref(), skill.then_some("inspect"));
        assert!(
            launches[3]
                .prompt
                .contains(if skill { "original" } else { prompt })
        );
        assert_ne!(app.active_pane_tab_id(), Some(origin));
        assert_eq!(launches[3].harness_options.approval_policy, Some(Auto));
    }
    Ok(())
}

#[test]
fn interactive_permissions_review_replay_preserves_literal_slash() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.open_chat_draft(Codex, Default, 0);
    app.captured_chat_launches = Some(vec![]);
    app.composer.set_prompt("/review /inspect literal".into());
    app.handle_key(enter(), &tx, &logs)?;
    let origin = app.active_pane_tab_id().unwrap();
    app.handle_codex_session_event(origin, CodexSessionEvent::PromptSent);
    app.codex_session_tab_mut_by_id(origin).unwrap().status = CodexSessionStatus::Idle;
    app.composer.set_prompt("/fresh".into());
    app.handle_key(enter(), &tx, &logs)?;
    let replay = app.active_pane_tab_id().unwrap();
    assert_ne!(origin, replay);
    app.handle_codex_session_event(replay, CodexSessionEvent::Stopped);
    app.activate_tab_by_id(origin);
    assert_eq!(app.composer.prompt, "/review /inspect literal");
    write_test_skill(&root, "inspect");
    app.cached_skill_names = vec!["inspect".into()];
    app.focus_pane = FocusPane::Composer;
    app.handle_key(enter(), &tx, &logs)?;
    let launches = app.captured_chat_launches.unwrap();
    assert_eq!(launches.len(), 3, "{:?}", app.error_message);
    assert!(launches[0].prompt.contains("/inspect literal"));
    for launch in &launches {
        assert_eq!(launch.preset, Review);
        assert!(launch.skill.is_none());
        assert_eq!(launch.prompt, launches[0].prompt);
    }
    Ok(())
}

#[test]
fn interactive_permissions_failed_review_replay_recovers_the_selected_target() -> anyhow::Result<()>
{
    let (_tmp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.open_chat_draft(Codex, Default, 0);
    app.captured_chat_launches = Some(vec![]);
    app.composer.set_prompt("/review".into());
    app.handle_key(enter(), &tx, &logs)?;
    app.handle_key(enter(), &tx, &logs)?;
    let origin = app.active_pane_tab_id().unwrap();
    app.handle_codex_session_event(origin, CodexSessionEvent::PromptSent);
    app.codex_session_tab_mut_by_id(origin).unwrap().status = CodexSessionStatus::Idle;
    app.composer.set_prompt("/fresh".into());
    app.handle_key(enter(), &tx, &logs)?;
    let replay = app.active_pane_tab_id().unwrap();
    assert_ne!(origin, replay);
    app.activate_tab_by_id(origin);
    app.composer.set_prompt("new draft".into());
    app.handle_codex_session_event(
        replay,
        CodexSessionEvent::Failed {
            error: "before dispatch".into(),
        },
    );
    assert_eq!(app.composer.prompt, "new draft");
    app.composer.clear_prompt();
    app.focus_pane = FocusPane::Composer;
    app.handle_key(ctrl_key('r'), &tx, &logs)?;
    app.handle_key(enter(), &tx, &logs)?;
    assert_eq!(app.composer.prompt, "/review");
    assert!(render_to_text(&mut app, 150, 40).contains("Recovered review"));
    write_forgra_config(&root, &profile(Codex, Some(Auto)));
    app.handle_key(enter(), &tx, &logs)?;
    let launches = app.captured_chat_launches.unwrap();
    assert_eq!(launches.len(), 3, "{:?}", app.error_message);
    assert_eq!(
        launches[2].review,
        Some(super::super::ReviewTarget::Current)
    );
    assert_eq!(launches[2].harness_options.approval_policy, Some(Auto));
    Ok(())
}
