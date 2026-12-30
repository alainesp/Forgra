use super::*;

#[test]
fn composer_mode_metadata_round_trips_in_popover_order() {
    let modes = ComposerMode::all().collect::<Vec<_>>();
    assert_eq!(
        modes,
        vec![ComposerMode::Workflow, ComposerMode::Interactive]
    );
    for (mode, id, label) in [
        (ComposerMode::Workflow, "workflow", "Workflow"),
        (ComposerMode::Interactive, "interactive", "Interactive"),
    ] {
        assert_eq!(ComposerMode::from_id(id), Some(mode));
        assert_eq!(mode.id(), id);
        assert_eq!(mode.label(), label);
    }
    assert_eq!(ComposerMode::from_id("missing"), None);
}

#[test]
fn composer_focus_cycles_by_mode_order() {
    assert_eq!(
        next_composer_focus_for_mode(ComposerFocus::Target, ComposerMode::Interactive),
        ComposerFocus::Model
    );
    assert_eq!(
        previous_composer_focus_for_mode(ComposerFocus::Prompt, ComposerMode::Interactive),
        ComposerFocus::Speed
    );
    let order = [
        ComposerFocus::Prompt,
        ComposerFocus::Mode,
        ComposerFocus::Target,
        ComposerFocus::ReplanDifficulty,
        ComposerFocus::Implement,
        ComposerFocus::RefactorDifficulty,
        ComposerFocus::Review,
        ComposerFocus::Prompt,
    ];
    for pair in order.windows(2) {
        assert_eq!(
            next_composer_focus_for_mode(pair[0], ComposerMode::Workflow),
            pair[1]
        );
        assert_eq!(
            previous_composer_focus_for_mode(pair[1], ComposerMode::Workflow),
            pair[0]
        );
    }
    assert_eq!(
        next_composer_focus_for_mode(ComposerFocus::Model, ComposerMode::Workflow),
        ComposerFocus::Prompt
    );
    assert_eq!(
        previous_composer_focus_for_mode(ComposerFocus::Effort, ComposerMode::Workflow),
        ComposerFocus::Review
    );
}

#[test]
fn stale_composer_aliases_are_rejected() {
    assert!(
        parse_tui_config(
            r#"{
            "composer": {
                "selected_workflow": "ask",
                "selected_interactive_harness": "antigravity"
            }
        }"#,
        )
        .is_err()
    );

    assert!(
        parse_tui_config(
            r#"{
            "composer": {
                "workflow": "ask",
                "selected_workflow": "plan_implement_review",
                "interactive_harness": "antigravity",
                "selected_interactive_harness": "antigravity"
            }
        }"#,
        )
        .is_err()
    );
}

#[test]
fn composer_caret_blink_is_deterministic() {
    let epoch = Instant::now();

    assert!(composer_caret_visible(epoch, epoch));
    assert!(composer_caret_visible(
        epoch,
        epoch + Duration::from_millis(499)
    ));
    assert!(!composer_caret_visible(
        epoch,
        epoch + Duration::from_millis(500)
    ));
    assert!(!composer_caret_visible(
        epoch,
        epoch + Duration::from_millis(999)
    ));
    assert!(composer_caret_visible(
        epoch,
        epoch + Duration::from_millis(1000)
    ));
}

#[test]
fn interactive_composer_plan_and_review_presets_use_read_only_intent() {
    let (_temp, root) = temp_root();
    let (plan, _) = catalog_interactive_launch_options(
        &root,
        InteractiveLaunchOptions {
            skill_source: None,
            opencode_approval: None,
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
            prompt: "inspect changes".to_owned(),
            skill: None,
            preset: InteractivePreset::Plan,
            harness_options: HarnessOptions {
                opencode_agent: None,
                model: Some("model-a".to_owned()),
                effort: Some("high".to_owned()),
                codex_service_tier: None,
                codex_sandbox: None,
                approval_policy: None,
            },
            image_attachments: Vec::new(),
        },
    )
    .unwrap();
    let (review, _) = catalog_interactive_launch_options(
        &root,
        InteractiveLaunchOptions {
            skill_source: None,
            opencode_approval: None,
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
            preset: InteractivePreset::Review,
            harness_options: HarnessOptions::default(),
            image_attachments: Vec::new(),
        },
    )
    .unwrap();

    assert!(plan.preset.read_only_intent());
    assert!(review.preset.read_only_intent());
    assert!(
        review
            .prompt
            .starts_with("## Objective\nReview the requested repository surface")
    );
    assert_eq!(
        crate::acp::command_args(plan.preset.read_only_intent(), &plan.harness_options),
        ["acp", "--sandbox"]
    );
    assert_eq!(
        crate::acp::command_args(review.preset.read_only_intent(), &review.harness_options),
        ["acp", "--sandbox"]
    );

    let mut full = review;
    full.harness_options.approval_policy = Some(ApprovalPolicy::FullAccess);
    let (prepared, _) = catalog_interactive_launch_options(&root, full).unwrap();
    assert_eq!(
        crate::acp::command_args(false, &prepared.harness_options),
        ["acp", "--dangerously-skip-permissions"]
    );
    assert_eq!(
        codex_session_thread_start_params(&root, &prepared, &prepared.turn_approval(false).0)["sandbox"],
        "danger-full-access"
    );
    let turn = codex_session_turn_start_params(
        &root,
        &prepared,
        "thread_fake",
        &prepared.turn_approval(false).0,
    )
    .unwrap();
    assert_eq!(turn["sandboxPolicy"]["type"], "dangerFullAccess");
}
