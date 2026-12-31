use super::*;

#[test]
fn codex_session_start_params_default_to_implement_effort() {
    let (_temp, root) = temp_root();
    let options = InteractiveLaunchOptions {
        question_auto_answer: crate::harness_config::ModelQuestionMode::WaitForUser,
        skill_source: None,
        permissions: None,
        agent_selection: None,
        provider_command: false,
        text_files: vec![],
        review: None,
        compact: false,
        selections: None,
        native_thread: None,
        display_prompt: None,
        submitted: None,
        prompt: String::new(),
        skill: None,
        preset: InteractivePreset::Default,
        harness_options: HarnessOptions::default(),
        image_attachments: Vec::new(),
    };

    let thread_params =
        codex_session_thread_start_params(&root, &options, &options.turn_approval().0);
    let turn_params =
        codex_session_turn_start_params(&root, &options, "thread_fake", &options.turn_approval().0)
            .unwrap();

    assert_eq!(
        thread_params["config"]["model_reasoning_effort"],
        turn_params["effort"]
    );
    assert!(thread_params.get("reasoningEffort").is_none());
    assert!(turn_params.get("reasoningEffort").is_none());
    assert_eq!(turn_params["effort"], "medium");
    assert_eq!(turn_params["collaborationMode"]["mode"], "default");
    assert_eq!(
        turn_params["collaborationMode"]["settings"]["reasoning_effort"],
        "medium"
    );
}

#[test]
fn codex_session_service_tier_params_override_global_defaults() {
    let (_temp, root) = temp_root();
    for (tier, expected) in [
        (None, Some(serde_json::Value::Null)),
        (
            Some(CodexServiceTierOverride::UltraFast),
            Some(serde_json::json!("ultrafast")),
        ),
        (Some(CodexServiceTierOverride::Standard), Some(json!(null))),
        (Some(CodexServiceTierOverride::Fast), Some(json!("fast"))),
    ] {
        let options = InteractiveLaunchOptions {
            question_auto_answer: crate::harness_config::ModelQuestionMode::WaitForUser,
            skill_source: None,
            permissions: None,
            agent_selection: None,
            provider_command: false,
            text_files: vec![],
            review: None,
            compact: false,
            selections: None,
            native_thread: None,
            display_prompt: None,
            submitted: None,
            prompt: String::new(),
            skill: None,
            preset: InteractivePreset::Default,
            harness_options: HarnessOptions {
                codex_service_tier: tier,
                ..HarnessOptions::default()
            },
            image_attachments: Vec::new(),
        };

        let thread_params =
            codex_session_thread_start_params(&root, &options, &options.turn_approval().0);
        let turn_params = codex_session_turn_start_params(
            &root,
            &options,
            "thread_fake",
            &options.turn_approval().0,
        )
        .unwrap();
        assert_eq!(thread_params.get("serviceTier").cloned(), expected);
        assert_eq!(turn_params.get("serviceTier").cloned(), expected);
    }
}

#[test]
fn codex_session_start_params_infer_plan_and_preserve_explicit_effort() {
    let (_temp, root) = temp_root();
    let plan = InteractiveLaunchOptions {
        question_auto_answer: crate::harness_config::ModelQuestionMode::WaitForUser,
        skill_source: None,
        permissions: None,
        agent_selection: None,
        provider_command: false,
        text_files: vec![],
        review: None,
        compact: false,
        selections: None,
        native_thread: None,
        display_prompt: None,
        submitted: None,
        prompt: String::new(),
        skill: None,
        preset: InteractivePreset::Plan,
        harness_options: HarnessOptions::default(),
        image_attachments: Vec::new(),
    };
    let review = InteractiveLaunchOptions {
        question_auto_answer: crate::harness_config::ModelQuestionMode::WaitForUser,
        permissions: None,
        agent_selection: None,
        provider_command: false,
        text_files: vec![],
        review: None,
        compact: false,
        selections: None,
        native_thread: None,
        display_prompt: None,
        submitted: None,
        preset: InteractivePreset::Review,
        harness_options: HarnessOptions {
            effort: Some("medium".to_owned()),
            ..HarnessOptions::default()
        },
        ..plan.clone()
    };

    let plan_thread = codex_session_thread_start_params(&root, &plan, &plan.turn_approval().0);
    let plan_turn =
        codex_session_turn_start_params(&root, &plan, "thread_fake", &plan.turn_approval().0)
            .unwrap();
    let review_thread =
        codex_session_thread_start_params(&root, &review, &review.turn_approval().0);

    let review_turn =
        codex_session_turn_start_params(&root, &review, "thread_fake", &review.turn_approval().0)
            .unwrap();
    for (thread, turn, mode, effort) in [
        (plan_thread, plan_turn, "plan", "xhigh"),
        (review_thread, review_turn, "default", "medium"),
    ] {
        assert!(thread.get("reasoningEffort").is_none());
        assert_eq!(thread["config"]["model_reasoning_effort"], effort);
        assert_eq!(turn["effort"], effort);
        assert_eq!(turn["collaborationMode"]["mode"], mode);
        assert_eq!(
            turn["collaborationMode"]["settings"]["reasoning_effort"],
            effort
        );
    }
}

#[test]
fn codex_session_turn_input_includes_local_images_after_text() {
    let (_temp, root) = temp_root();
    let image_path = root.join("attachments/image-01.png");
    let options = InteractiveLaunchOptions {
        question_auto_answer: crate::harness_config::ModelQuestionMode::WaitForUser,
        skill_source: None,
        permissions: None,
        agent_selection: None,
        provider_command: false,
        text_files: vec![],
        review: None,
        compact: false,
        selections: None,
        native_thread: None,
        display_prompt: None,
        submitted: None,
        prompt: "inspect".to_owned(),
        skill: None,
        preset: InteractivePreset::Default,
        harness_options: HarnessOptions::default(),
        image_attachments: vec![HarnessImageAttachment {
            name: "image-1.png".to_owned(),
            path: image_path.clone(),
            mime_type: "image/png".to_owned(),
            width: 2,
            height: 1,
            size_bytes: 75,
        }],
    };

    let input = codex_session_turn_input(&root, &options).unwrap();

    assert_eq!(
        input,
        vec![
            json!({
                "type": "text",
                "text": "inspect",
                "text_elements": []
            }),
            json!({
                "type": "localImage",
                "path": image_path.as_str(),
                "detail": null
            })
        ]
    );
}

#[test]
fn codex_session_launch_dir_uses_target_input_and_empty_falls_back_to_base() {
    let (_temp, root) = temp_root();
    let target = root.join("target-dir");
    fs::create_dir_all(&target).unwrap();

    let launch_dir = codex_session_launch_dir(target.as_str(), &root).unwrap();
    assert_same_path(&launch_dir, &target);
    let fallback_dir = codex_session_launch_dir("", &root).unwrap();
    assert_same_path(&fallback_dir, &root);
}

#[test]
fn codex_session_turn_status_failure_surfaces_error() {
    let error = ensure_codex_session_turn_succeeded(&json!({
        "id": "turn",
        "status": "failed",
        "error": {"message": "model request failed"}
    }))
    .unwrap_err();

    assert!(format!("{error:#}").contains("model request failed"));
}
