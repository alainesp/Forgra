use super::*;
use crate::harness_catalog::{antigravity::OBSERVED_MODELS, parse_antigravity_models};

const NEON: &str = "Gemini 4 Neon";
const ARGON: &str = "Gemini 4 Argon";

#[derive(Clone, Copy, Debug)]
enum Picker {
    Role,
    Step,
    Composer,
}

impl Picker {
    fn choose(self, app: &mut TuiApp, model: bool, index: usize) {
        self.commit(app, model, "", Some(index));
    }

    fn commit(self, app: &mut TuiApp, model: bool, value: &str, selected: Option<usize>) {
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        if matches!(self, Self::Role) {
            app.settings.popover = Some(if model {
                SettingsPopover::Model {
                    value: value.into(),
                    selected_entry: selected,
                }
            } else {
                SettingsPopover::Effort {
                    value: value.into(),
                    selected_entry: selected,
                }
            });
            app.handle_settings_popover_key(enter);
            return;
        }
        app.composer.popover = Some(match (self, model) {
            (Self::Step, true) => ComposerPopover::WorkflowModel {
                step_id: "ask".into(),
                value: value.into(),
                selected_entry: selected,
            },
            (Self::Step, false) => ComposerPopover::WorkflowEffort {
                step_id: "ask".into(),
                value: value.into(),
                selected_entry: selected,
            },
            (_, true) => ComposerPopover::Model {
                value: value.into(),
                selected_preset: selected,
            },
            (_, false) => ComposerPopover::Effort {
                value: value.into(),
                selected_entry: selected,
            },
        });
        app.handle_composer_popover_key(enter);
    }

    fn options(self, app: &TuiApp) -> HarnessOptions {
        match self {
            Self::Role => app
                .effective_role_profile(app.selected_settings_role())
                .harness_options(),
            Self::Step => {
                let graph = app.workflow_graph_for_id("ask").unwrap();
                let step = graph.step("ask").unwrap();
                let configured = app
                    .workflow_step_launch_profile("ask", step)
                    .harness_options();
                let (_, launched) = crate::task_runner::resolved_step_harness_options(
                    step,
                    &app.workflow_options("ask"),
                    &app.forgra_config,
                    &app.model_catalog,
                );
                assert_eq!(configured, launched);
                launched
            }
            Self::Composer => app.interactive_harness_options(
                InteractiveHarness::Antigravity,
                InteractivePreset::Default,
            ),
        }
    }
}

#[test]
fn antigravity_model_switches_across_role_step_and_composer_pickers() {
    for picker in [Picker::Role, Picker::Step, Picker::Composer] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root);
        app.model_catalog.harnesses.insert(
            HarnessKind::Antigravity,
            parse_antigravity_models(OBSERVED_MODELS).unwrap(),
        );
        match picker {
            Picker::Role => {
                let role = app.selected_settings_role();
                let mut profile = app.effective_role_profile(role);
                profile.harness = HarnessKind::Antigravity;
                profile.model = None;
                profile.effort = None;
                app.set_role_profile(role, profile);
            }
            Picker::Step => {
                app.composer.workflow_id = "ask".into();
                app.update_workflow_node_override("ask", "ask", |o| {
                    o.harness = Some(HarnessKind::Antigravity)
                });
            }
            Picker::Composer => {
                app.composer.mode = ComposerMode::Interactive;
                app.composer.interactive_harness = InteractiveHarness::Antigravity;
            }
        }
        for (model, index, expected_name, expected_effort) in [
            (true, 1, NEON, None),
            (false, 1, NEON, Some("Low")),
            (true, 2, ARGON, Some("Low")),
            (true, 1, NEON, Some("Low")),
            (false, 4, NEON, Some("XHigh")),
            (true, 2, ARGON, Some("High")),
            (true, 4, "Orchestrator (Argon)", None),
        ] {
            picker.choose(&mut app, model, index);
            let options = picker.options(&app);
            assert_eq!(options.model.as_deref(), Some(expected_name), "{picker:?}");
            assert_eq!(options.effort.as_deref(), expected_effort, "{picker:?}");
        }
        picker.choose(&mut app, true, 1);
        picker.choose(&mut app, false, 1);
        picker.commit(&mut app, true, "gemini-4-argon", None);
        let options = picker.options(&app);
        assert_eq!(options.model.as_deref(), Some(ARGON), "{picker:?}");
        assert_eq!(options.effort.as_deref(), Some("Low"), "{picker:?}");
    }
}

#[test]
fn antigravity_reopens_legacy_role_step_and_composer_selections() {
    let (_temp, root) = temp_root();
    let saved = "gemini-4-neon-xhigh\tGemini 4 Neon";
    let profile = json!({"harness":"agy", "model":saved});
    write_forgra_config(
        &root,
        &json!({"roles":{"git":"git"}, "harness_profiles":{"git":profile}}).to_string(),
    );
    write_tui_config(&root, &json!({
        "composer":{"mode":"interactive","interactive_harness":"agy","targets":{"agy":{"model":saved}}},
        "workflow_overrides":{"ask":{"ask":{"harness":"agy","model":saved,"effort":"Low"}}}
    }).to_string());
    let mut app = test_app(root);
    app.settings.selection = SettingsSelection::Role(0);
    for (picker, effort) in [
        (Picker::Role, "XHigh"),
        (Picker::Step, "Low"),
        (Picker::Composer, "XHigh"),
    ] {
        let options = picker.options(&app);
        assert_eq!(options.model.as_deref(), Some(NEON), "{picker:?}");
        assert_eq!(options.effort.as_deref(), Some(effort), "{picker:?}");
    }
    app.composer.mode = ComposerMode::Workflow;
    app.composer.workflow_id = "ask".into();
    app.model_catalog.harnesses.insert(
        HarnessKind::Antigravity,
        parse_antigravity_models("Other model (High)").unwrap(),
    );
    render_to_text(&mut app, 260, 30);
    let hit = composer_workflow_field_hit(&app, "ask", ComposerWorkflowField::Model);
    app.handle_composer_mouse_down(hit.area.x, hit.area.y);
    assert!(matches!(
        &app.composer.popover,
        Some(ComposerPopover::WorkflowModel { value, selected_entry: Some(_), .. }) if value == NEON
    ));
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let saved = app.workflow_node_override("ask", "ask").unwrap();
    assert_eq!(saved.model.as_deref(), Some(NEON));
    assert_eq!(saved.effort.as_deref(), Some("Low"));
}

fn check_effort_picker(app: &mut TuiApp, efforts: &[&str], selected: Option<usize>) {
    app.composer.focus = ComposerFocus::Effort;
    app.handle_composer_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &mpsc::unbounded_channel().0,
        &mpsc::unbounded_channel().0,
    )
    .unwrap();
    assert!(
        matches!(&app.composer.popover, Some(ComposerPopover::Effort { selected_entry, .. }) if *selected_entry == selected)
    );
    let text = render_to_text(app, 140, 32);
    let hits = app
        .layout
        .popover_hits
        .iter()
        .filter(|hit| matches!(hit.kind, PopoverHitKind::ComposerEffortEntry(_)));
    assert_eq!(hits.count(), efforts.len());
    for effort in efforts {
        assert!(text.contains(effort), "missing {effort}");
    }
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
}

#[test]
fn antigravity_composer_offers_efforts_for_the_preset_role_model() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        &json!({
            "roles": {"plan":"agy"}, "harness_profiles": {"agy":{"harness":"agy","model":NEON}}
        })
        .to_string(),
    );
    let mut app = test_app(root);
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Antigravity;
    app.composer.interactive_preset = InteractivePreset::Plan;
    // A cache from before Neon was advertised can still be present at startup.
    app.model_catalog.harnesses.insert(
        HarnessKind::Antigravity,
        parse_antigravity_models("Other model (High)").unwrap(),
    );
    check_effort_picker(
        &mut app,
        &["Automatic", "Low", "Medium", "High", "XHigh"],
        Some(0),
    );
    Picker::Composer.choose(&mut app, false, 4);
    let options =
        app.interactive_harness_options(InteractiveHarness::Antigravity, InteractivePreset::Plan);
    assert_eq!(options.model.as_deref(), Some(NEON));
    assert_eq!(options.effort.as_deref(), Some("XHigh"));
}

#[test]
fn antigravity_open_chat_switches_using_the_pending_models_efforts() {
    let (_temp, root) = temp_root();
    write_tui_config(&root, &json!({
        "composer":{"mode":"interactive","interactive_harness":"agy","targets":{"agy":{"effort":"low"}}}
    }).to_string());
    let mut app = test_app(root.clone());
    // The cache predates discovery of Argon. ACP only lists the current model's levels.
    app.model_catalog.harnesses.insert(
        HarnessKind::Antigravity,
        parse_antigravity_models("Other model (High)").unwrap(),
    );
    let mut chat = codex_session_stub("AGY");
    chat.harness = InteractiveHarness::Antigravity;
    chat.acp_settings = Some(crate::acp::Session {
        cwd: root,
        session_id: "s".into(),
        config: json!([
            {"id":"model", "currentValue":"gemini-4-neon", "options":[
                {"name":NEON, "value":"gemini-4-neon"}, {"name":ARGON,"value":"gemini-4-argon"},
                {"name":"Orchestrator (Neon)", "value":"gemini-pro-orchestrator-neon"}]},
            {"id":"thought_level","currentValue":"xhigh","options":[{"name":"Low","value":"low"},
                {"name":"Medium","value":"medium"},{"name":"High","value":"high"},{"name":"Extra","value":"xhigh"}]}
        ]),
        commands: Default::default(),
        images: None,
    });
    app.push_tab(MainTabKind::CodexSession(Box::new(chat)));
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Antigravity;
    assert!(render_to_text(&mut app, 160, 30).contains("Gemini 4 Neon / XHigh"));
    check_effort_picker(
        &mut app,
        &["Automatic", "Low", "Medium", "High", "XHigh"],
        Some(4),
    );
    Picker::Composer.choose(&mut app, true, 2);
    let options = &app.focused_acp_session().unwrap().acp_edits;
    assert_eq!(options.model.as_deref(), Some(ARGON));
    assert_eq!(options.effort.as_deref(), Some("High"));
    check_effort_picker(&mut app, &["Automatic", "Low", "Medium", "High"], Some(3));
    Picker::Composer.choose(&mut app, false, 2);
    assert_eq!(
        app.focused_acp_session()
            .unwrap()
            .acp_edits
            .effort
            .as_deref(),
        Some("Medium")
    );
    Picker::Composer.choose(&mut app, true, 3);
    assert_eq!(app.focused_acp_session().unwrap().acp_edits.effort, None);
}
