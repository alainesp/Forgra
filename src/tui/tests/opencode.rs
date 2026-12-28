use super::*;
use uuid::Uuid;

#[tokio::test]
async fn opencode_loading_escape_cancels_reads_and_detaches_forks() {
    use super::super::opencode::View;
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (tx, _) = test_channels();
    let id = Uuid::new_v4();
    let token = CancellationToken::new();
    app.opencode_read = Some(token.clone());
    app.opencode_view = Some(View::Loading(id));
    let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    app.opencode_key(esc, &tx).unwrap();
    assert!(token.is_cancelled());
    app.opencode_result(id, Err(anyhow::anyhow!("stale")));
    assert!(app.error_message.is_none());
    app.opencode_fork = Some((id, tokio::spawn(async { Ok(()) })));
    app.opencode_view = Some(View::Loading(id));
    app.composer.set_prompt("draft".into());
    app.opencode_key(esc, &tx).unwrap();
    assert_eq!(app.opencode_fork.as_ref().unwrap().0, id);
    assert!(app.opencode_view.is_none());
    app.opencode_result(id, Err(anyhow::anyhow!("fork failed")));
    assert_eq!(app.error_message.as_deref(), Some("fork failed"));
    assert_eq!(app.composer.prompt, "draft");
}

#[test]
fn opencode_agent_intent_round_trips_and_plan_command_skips_template() {
    let (_temp, root) = temp_root();
    let mut options = codex_launch_options("/provider inspect");
    options.preset = InteractivePreset::Plan;
    options.provider_command = true;
    for selection in [
        AgentSelection::Inherit,
        AgentSelection::ProviderDefault,
        AgentSelection::Explicit("builder".into()),
    ] {
        options.agent_selection = Some(selection.clone());
        let saved = serde_json::to_value(&options).unwrap();
        let restored: InteractiveLaunchOptions = serde_json::from_value(saved).unwrap();
        assert_eq!(restored.agent_selection, Some(selection));
        let (prepared, _) = catalog_interactive_launch_options(&root, restored).unwrap();
        assert_eq!(prepared.prompt, "/provider inspect");
        assert!(prepared.provider_command);
    }
}
