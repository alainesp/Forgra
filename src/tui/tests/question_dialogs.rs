use super::*;

#[test]
fn explain_saved_questions_require_safe_provider_metadata() {
    for kind in [
        HarnessQuestionKind::AcpQuestion {
            other_index: Some(1),
            multi: false,
        },
        HarnessQuestionKind::AcpOpenCodeQuestion {
            other_index: Some(1),
            multi: false,
        },
        HarnessQuestionKind::CodexAppServerUserInput,
    ] {
        let (_temp, root) = temp_root();
        let run = waiting_question_task_with_id(
            &root,
            None,
            "ask",
            "confirm",
            "Choose",
            UserQuestionPresentation::Question,
            OffsetDateTime::UNIX_EPOCH,
        );
        let path = pending_question_path(&run, "confirm");
        let mut saved: serde_json::Value = read_json(&path).unwrap();
        saved["question_kind"] = json!(kind);
        write_json(&path, &saved).unwrap();
        assert!(
            TuiApp::prepare_question_dialog(&run, "confirm", None)
                .unwrap()
                .explain_id()
                .is_none()
        );
        let mut identity = crate::user_questions::ExplainIdentity::new(false);
        identity.origin = Some((root.clone(), Default::default()));
        for secret in [false, true] {
            identity.secret = secret;
            saved["explain"] = json!(identity);
            write_json(&path, &saved).unwrap();
            let q = TuiApp::prepare_question_dialog(&run, "confirm", None).unwrap();
            assert_eq!(q.explain_id(), (!secret).then_some(identity.id));
        }
    }
}

fn text_only_option(label: &str, description: &str, recommended: bool) -> Vec<UserQuestionOption> {
    vec![UserQuestionOption {
        label: label.to_owned(),
        description: description.to_owned(),
        recommended,
    }]
}

fn text_only_dialog(
    kind: Option<HarnessQuestionKind>,
    options: Vec<UserQuestionOption>,
) -> UserQuestionDialog {
    UserQuestionDialog {
        failed_git: false,
        failed_plan: false,
        finish_without_patch: false,
        explain: None,
        key: UserQuestionKey::question(uuid::Uuid::nil(), "ask"),
        question_path: None,
        task_id: uuid::Uuid::nil(),
        step_id: "ask".to_owned(),
        question: "Choose?".to_owned(),
        presentation: UserQuestionPresentation::Question,
        options,
        checkpoint_body: None,
        live_task_key: None,
        question_kind: kind,
        restored_indices: Vec::new(),
    }
}

#[test]
fn text_only_question_predicate_recognizes_supported_questions_and_preserves_choices() {
    let codex_answer = crate::harness_adapters::codex_user_question_options(&json!({}));
    let codex_none =
        crate::harness_adapters::codex_user_question_options(&json!({"isOther": true}));
    assert!(is_text_only_question(&text_only_dialog(
        Some(HarnessQuestionKind::CodexAppServerUserInput),
        codex_answer,
    )));
    assert!(is_text_only_question(&text_only_dialog(
        Some(HarnessQuestionKind::CodexAppServerUserInput),
        codex_none,
    )));

    for kind in [
        HarnessQuestionKind::AcpQuestion {
            other_index: Some(0),
            multi: false,
        },
        HarnessQuestionKind::AcpOpenCodeQuestion {
            other_index: Some(0),
            multi: false,
        },
        HarnessQuestionKind::AcpFormQuestion {
            other_index: Some(0),
            multi: false,
        },
    ] {
        assert!(is_text_only_question(&text_only_dialog(
            Some(kind),
            text_only_option("Other", "Write a custom answer", false),
        )));
    }
    assert!(is_text_only_question(&text_only_dialog(
        Some(HarnessQuestionKind::AcpForm),
        text_only_option("Submit form", "Enter a JSON object in the notes", false),
    )));
    assert!(is_text_only_question(&text_only_dialog(
        Some(HarnessQuestionKind::AcpForm),
        text_only_option("Enter value", "Use the answer notes", false),
    )));

    let genuine_codex = crate::harness_adapters::codex_user_question_options(&json!({
        "options": [{"label": "Answer", "description": "Choose this"}]
    }));
    assert!(!is_text_only_question(&text_only_dialog(
        Some(HarnessQuestionKind::CodexAppServerUserInput),
        genuine_codex,
    )));
    assert!(!is_text_only_question(&text_only_dialog(
        Some(HarnessQuestionKind::CodexAppServerUserInput),
        text_only_option("Answer", "Choose this", true),
    )));
    assert!(!is_text_only_question(&text_only_dialog(
        Some(HarnessQuestionKind::CodexUpdate),
        text_only_option("None of the above", "Choose another option", false),
    )));
    assert!(!is_text_only_question(&text_only_dialog(
        Some(HarnessQuestionKind::Clarification),
        text_only_option("Answer", "", false),
    )));
    assert!(!is_text_only_question(&text_only_dialog(
        Some(HarnessQuestionKind::AcpQuestion {
            other_index: None,
            multi: false,
        }),
        text_only_option("Answer", "Choose this", false),
    )));
    assert!(!is_text_only_question(&text_only_dialog(
        Some(HarnessQuestionKind::AcpForm),
        text_only_option("Decline", "Decline the form", false),
    )));
    assert!(!is_text_only_question(&text_only_dialog(
        Some(HarnessQuestionKind::AcpOpenCodeQuestion {
            other_index: Some(0),
            multi: false,
        }),
        vec![
            UserQuestionOption {
                label: "Other".into(),
                description: "Write a custom answer".into(),
                recommended: false,
            },
            UserQuestionOption {
                label: "Choice".into(),
                description: String::new(),
                recommended: false,
            },
        ],
    )));
}
