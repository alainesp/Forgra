use super::*;

fn open_minimum(app: &mut TuiApp, step: &str) {
    render_to_text(app, 300, 32);
    let hit = composer_workflow_field_hit(app, step, ComposerWorkflowField::Difficulty);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::Difficulty(_))
    ));
}

#[test]
fn difficulty_composer_unresolved_target_cannot_write_preview_defaults() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    let path = crate::harness_config::config_path(&root);
    let original = fs::read(&path).ok();
    {
        let _guard = super::super::guarded_fs::forbid_io();
        open_minimum(&mut app, "replan");
        let buffer = render_to_buffer(&mut app, 160, 30);
        let (x, y) = text_position(&buffer, "Git target settings unavailable").unwrap();
        app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
        assert!(app.composer.popover.is_some());
    }
    app.confirm_difficulty(0);
    let text = render_to_text(&mut app, 160, 30);
    assert!(text.contains("Git target unavailable"));
    assert!(text.contains("> 1+ (all)"));
    assert_eq!(fs::read(&path).ok(), original);
}

fn muse_test_model(
    value: &str,
    efforts: &[&str],
    default_effort: Option<&str>,
    is_default: bool,
) -> HarnessModel {
    let mut model = HarnessModel::plain(value);
    model.efforts = efforts.iter().map(|effort| (*effort).to_owned()).collect();
    model.default_effort = default_effort.map(str::to_owned);
    model.is_default = is_default;
    model
}

fn muse_test_catalog_with_models(
    models: Vec<HarnessModel>,
    discovered_efforts: &[&str],
    fallback_efforts: &[&str],
) -> HarnessCatalog {
    let mut entry = crate::harness_catalog::HarnessCatalogEntry {
        models,
        fallback_efforts: fallback_efforts
            .iter()
            .map(|effort| (*effort).to_owned())
            .collect(),
        ..Default::default()
    };
    entry.discovered_effort_models = discovered_efforts
        .iter()
        .map(|model| (*model).to_owned())
        .collect();
    HarnessCatalog {
        harnesses: BTreeMap::from([(HarnessKind::Muse, entry)]),
    }
}

fn muse_defaults_for(app: &TuiApp, workflow: &str) -> (Option<String>, Option<String>) {
    app.workflow_preview_profiles(workflow)
        .muse_selection_defaults()
}

fn assert_muse_defaults(
    app: &TuiApp,
    workflow: &str,
    expected_model: Option<&str>,
    expected_effort: Option<&str>,
) {
    let (model, effort) = muse_defaults_for(app, workflow);
    assert_eq!(
        (model.as_deref(), effort.as_deref()),
        (expected_model, expected_effort)
    );
}

#[test]
fn muse_selection_defaults_ember_after_other_model_ignores_advertised_defaults() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let workflow = app.composer.workflow_id.clone();
    for ember_first in [false, true] {
        let decoy = muse_test_model("muse-ember-1.1-preview", &["high"], Some("high"), true);
        let other = muse_test_model("muse-wonder-1.0", &["low", "medium"], Some("low"), true);
        let ember = muse_test_model(
            "muse-ember-1.1",
            &["low", "high", "max"],
            Some("low"),
            false,
        );
        let models = if ember_first {
            vec![ember, decoy, other]
        } else {
            vec![decoy, other, ember]
        };
        app.model_catalog = muse_test_catalog_with_models(
            models,
            &[
                "muse-ember-1.1-preview",
                "muse-ember-1.1",
                "muse-wonder-1.0",
            ],
            &[],
        );
        assert_muse_defaults(&app, &workflow, Some("muse-ember-1.1"), Some("max"));
    }
}
