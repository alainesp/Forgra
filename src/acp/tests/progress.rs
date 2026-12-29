use super::*;

fn steps(pairs: &[(&str, &str)]) -> Value {
    json!(
        pairs
            .iter()
            .map(|(title, status)| json!({"title": title, "status": status}))
            .collect::<Vec<_>>()
    )
}

fn update_steps_call(id: &str, prompt_id: Value, title: &str, steps: Value) -> Value {
    json!({
        "sessionUpdate": "tool_call",
        "promptId": prompt_id,
        "toolCallId": id,
        "title": title,
        "rawInput": {"steps": steps},
    })
}

#[tokio::test]
async fn antigravity_update_steps_replaces_checklist_and_ignores_stale_invalid_and_late() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = wires();
    let (mut host, _) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = test_turn(&root, &env, &opts);

    let initial: Vec<(&str, &str)> = vec![
        ("InitialStep1", "done"),
        ("InitialStep2", "in_progress"),
        ("InitialStep3", "pending"),
        ("InitialStep4", "pending"),
        ("InitialStep5", "pending"),
        ("InitialStep6", "pending"),
        ("InitialStep7", "pending"),
        ("InitialStep8", "pending"),
        ("InitialStep9", "pending"),
    ];
    let replacement = steps(&[
        ("ReplacementStep1", "done"),
        ("ReplacementStep2", "done"),
        ("ReplacementStep3", "done"),
    ]);

    let guard = AcpGuard::new(
        "antigravity_update_steps_replaces_checklist_and_ignores_stale_invalid_and_late",
        client.provider,
        turn.read_only,
        server.trace(),
    );
    let script = async {
        boot(&mut server, "session/new").await;
        let prompt = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
        let prompt_id = prompt["id"].clone();
        update(
            &mut server,
            update_steps_call(
                "steps-1",
                prompt_id.clone(),
                "Run update_steps",
                steps(&initial),
            ),
        )
        .await;
        // A stale prompt must not change the checklist.
        update(
            &mut server,
            update_steps_call(
                "steps-stale",
                json!(999999),
                "update_steps",
                steps(&[("StaleStep", "done")]),
            ),
        )
        .await;
        // An invalid status rejects the whole list and preserves the prior one.
        update(
            &mut server,
            update_steps_call(
                "steps-bad",
                prompt_id.clone(),
                "update_steps",
                steps(&[("BadStep", "failed")]),
            ),
        )
        .await;
        update(
            &mut server,
            update_steps_call("steps-2", prompt_id.clone(), "update_steps", replacement),
        )
        .await;
        // A late status-only update for the first call must not replay it.
        update(
            &mut server,
            json!({
                "sessionUpdate": "tool_call_update",
                "promptId": prompt_id,
                "toolCallId": "steps-1",
                "status": "completed",
            }),
        )
        .await;
        finish(&mut server, &prompt, json!({"inputTokens": 1})).await;
    };
    let (result, ()) = guard
        .run(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script,
        )
        .await;
    result.unwrap();

    assert_eq!(host.progress.entries.len(), 3);
    assert!(
        host.progress
            .entries
            .iter()
            .all(|e| e.status == crate::agent_progress::Status::Completed)
    );
    assert_eq!(host.progress.entries[0].text, "ReplacementStep1");
    assert_eq!(host.progress.entries[2].text, "ReplacementStep3");
    assert!(host.progress.agents.is_empty());

    let checklists: Vec<_> = host
        .progress_updates
        .iter()
        .filter_map(|update| match update {
            crate::agent_progress::Update::Checklist(entries) => Some(entries),
            _ => None,
        })
        .collect();
    assert_eq!(checklists.len(), 2);
    assert_eq!(checklists[0].len(), 9);
    assert_eq!(checklists[0][0].text, "InitialStep1");
    assert_eq!(checklists[1].len(), 3);
    assert_eq!(checklists[1][0].text, "ReplacementStep1");

    let transcript = format!("{:?}", host.events);
    for label in [
        "InitialStep",
        "ReplacementStep",
        "StaleStep",
        "BadStep",
        "rawInput",
    ] {
        assert!(!transcript.contains(label), "transcript leaked {label}");
    }
}

#[tokio::test]
async fn opencode_update_steps_is_not_interpreted_as_checklist() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (mut host, _) = test_host();
    host.provider = Provider::OpenCode;
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = opencode_writable_turn(&root, &env, &opts);

    let guard = AcpGuard::new(
        "opencode_update_steps_is_not_interpreted_as_checklist",
        client.provider,
        turn.read_only,
        server.trace(),
    );
    let script = async {
        let prompt = opencode_writable_boot(&mut server).await;
        update(
            &mut server,
            update_steps_call(
                "steps-1",
                prompt["id"].clone(),
                "Run update_steps",
                steps(&[("OpenCodeStep", "done")]),
            ),
        )
        .await;
        finish(&mut server, &prompt, json!({"inputTokens": 1})).await;
    };
    let (result, ()) = guard
        .run(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script,
        )
        .await;
    result.unwrap();

    assert!(host.progress.entries.is_empty());
    assert!(host.progress.agents.is_empty());
    assert!(
        host.progress_updates
            .iter()
            .all(|update| !matches!(update, crate::agent_progress::Update::Checklist(_)))
    );
}
