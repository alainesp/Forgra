use super::*;
use crate::artifacts::RequestUsageRecord;
use crate::tui::task_cost::{PricingPeriod, estimate_interactive_turn_cost};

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
