use super::*;

#[test]
fn passive_composer_git_and_backlog_slashes_do_not_mutate_storage() {
    let (_temp, root) = temp_git_root();
    let owner = test_app(root.clone());
    assert!(owner.owns_workspace());
    let (app_tx, log_tx) = test_channels();
    let mut passive = test_app(root.clone());
    assert!(!passive.owns_workspace());

    passive.composer.prompt = "/git status".to_owned();
    passive
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(
        QueueStore::new(root.clone())
            .list_items()
            .unwrap()
            .is_empty()
    );
    assert_eq!(passive.composer.prompt, "/git status");
    assert_passive_error(&passive);

    passive.error_message = None;
    passive.composer.mode = ComposerMode::Workflow;
    passive.composer.workflow_id = "ask".to_owned();
    passive.composer.prompt = "/backlog add from passive".to_owned();
    passive
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(load_backlog_items(&root).unwrap().is_empty());
    assert_eq!(task_metadata_count(&root), 0);
    assert_eq!(passive.composer.prompt, "/backlog add from passive");
    assert_passive_error(&passive);
}

#[test]
fn passive_hidden_composer_slashes_do_not_prepare_tasks() {
    let (_temp, root) = temp_git_root();
    let owner = test_app(root.clone());
    assert!(owner.owns_workspace());
    let (app_tx, log_tx) = test_channels();

    for prompt in [
        "/suggest-features git panel polish",
        "/audit-codebase queue apply",
        "/for-each --from-prompt 'List modules' --do 'Review {{item}}'",
    ] {
        let mut passive = test_app(root.clone());
        assert!(!passive.owns_workspace());
        passive.composer.mode = ComposerMode::Workflow;
        passive.composer.workflow_id = "ask".to_owned();
        passive.composer.prompt = prompt.to_owned();

        passive
            .handle_key(
                KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                &app_tx,
                &log_tx,
            )
            .unwrap();

        assert_eq!(task_metadata_count(&root), 0, "{prompt}");
        assert!(passive.active_tasks.is_empty(), "{prompt}");
        assert_eq!(passive.composer.prompt, prompt, "{prompt}");
        assert_passive_error(&passive);
    }
}

#[test]
fn composer_paste_shortcut_uses_published_file_mention_index() {
    set_test_clipboard_image(None);
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    set_clipboard_text("@src").unwrap();

    app.handle_key(ctrl_key('v'), &app_tx, &log_tx).unwrap();

    assert_eq!(app.composer.prompt, "@src");
    assert!(app.file_mention_candidate_refresh_pending.is_none());
    assert!(app.repository_index_projection.is_loaded());
    take_test_clipboard_text();
}

#[test]
fn composer_slash_commands_reject_images_for_unsupported_commands() {
    assert!(slash_command_rejects_image_attachments("/audit-codebase"));
    assert!(slash_command_rejects_image_attachments("/for-each"));
    assert!(slash_command_rejects_image_attachments("/git"));
    assert!(slash_command_rejects_image_attachments("/suggest-features"));
    assert!(slash_command_rejects_image_attachments("/terminal"));
    assert!(!slash_command_rejects_image_attachments("/backlog"));
    assert!(!slash_command_rejects_image_attachments("/serial"));
    assert!(!slash_command_rejects_image_attachments("/grill-me"));

    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.add_composer_png_attachment(composer_png_attachment("image.png", 2, 1, 8))
        .unwrap();
    app.composer.prompt = "/git status".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(
        app.error_message.as_deref(),
        Some("/git does not accept image attachments")
    );
    assert_eq!(app.composer.image_attachments.len(), 1);

    app.error_message = None;
    app.composer.prompt = "/audit-codebase".to_owned();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(
        app.error_message.as_deref(),
        Some("/audit-codebase does not accept image attachments")
    );
    assert_eq!(app.composer.image_attachments.len(), 1);

    app.error_message = None;
    app.composer.prompt = "/suggest-features".to_owned();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(
        app.error_message.as_deref(),
        Some("/suggest-features does not accept image attachments")
    );
    assert_eq!(app.composer.image_attachments.len(), 1);
}

#[test]
fn composer_slash_commands_filter_and_complete() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);

    app.handle_key(
        KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let matches = slash_command_matches(&app.composer.prompt, &app.workflows);
    let workflow_slash_count = app.workflows.len();
    assert_eq!(matches[0].name, format!("/{}", app.workflows[0].id));
    assert!(!app.workflows.iter().any(|workflow| workflow.id == "triage"));
    assert!(!matches.iter().any(|command| command.name == "/triage"));
    let ask = matches
        .iter()
        .find(|command| command.name == "/ask")
        .expect("ask workflow slash command");
    assert!(matches!(
        &ask.kind,
        SlashCommandKind::WorkflowSelector { workflow_id } if workflow_id == "ask"
    ));
    assert!(!matches.iter().any(|command| command.name == "/research"));
    let mut commands = matches[workflow_slash_count..].iter();
    for (name, harness) in [
        ("codex", InteractiveHarness::Codex),
        ("antigravity", InteractiveHarness::Antigravity),
        ("agy", InteractiveHarness::Antigravity),
        ("opencode", InteractiveHarness::OpenCode),
        ("muse", InteractiveHarness::Muse),
        ("claude", InteractiveHarness::Claude),
    ] {
        for (suffix, preset) in [
            ("", InteractivePreset::Default),
            ("-plan", InteractivePreset::Plan),
            ("-review", InteractivePreset::Review),
        ] {
            let command = commands.next().expect("interactive shortcut");
            assert_eq!(command.name, format!("/{name}{suffix}"));
            assert_eq!(
                command.kind,
                SlashCommandKind::InteractiveSelector { harness, preset }
            );
        }
    }
    let utilities = commands.as_slice();
    assert_eq!(utilities.len(), 10);
    assert_eq!(utilities[0].name, "/audit-codebase");
    assert!(matches!(utilities[0].kind, SlashCommandKind::AuditCodebase));
    assert_eq!(utilities[1].name, "/backlog");
    assert_eq!(utilities[2].name, "/exit");
    assert_eq!(utilities[3].name, "/for-each --items");
    assert!(matches!(
        &utilities[3].kind,
        SlashCommandKind::ForEachTemplate {
            template: ForEachTemplateKind::Items
        }
    ));
    assert_eq!(utilities[4].name, "/for-each --from-prompt");
    assert!(matches!(
        &utilities[4].kind,
        SlashCommandKind::ForEachTemplate {
            template: ForEachTemplateKind::FromPrompt
        }
    ));
    assert!(!matches.iter().any(|command| command.name == "/for-each"));
    assert_eq!(utilities[5].name, "/git");
    assert!(
        !matches
            .iter()
            .any(|command| command.name == "/plan-subtasks")
    );
    assert_eq!(utilities[6].name, "/quit");
    assert_eq!(utilities[7].name, "/serial");
    assert_eq!(utilities[8].name, "/suggest-features");
    assert!(matches!(
        utilities[8].kind,
        SlashCommandKind::SuggestFeatures
    ));
    assert_eq!(utilities[9].name, "/terminal");
    assert_eq!(
        app.composer.slash_completion,
        Some(SlashCommandCompletion { selected: 0 })
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let matches = slash_command_matches(&app.composer.prompt, &app.workflows);
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].name, "/git");

    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "/git ");
    assert!(app.composer.slash_completion.is_none());
}

#[test]
fn composer_slash_command_history_replaces_generic_hint() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.prompt_history = vec!["/git --queue-commit status".to_owned()];
    open_slash_completion_for_test(&mut app, "/g", 0);

    let buffer = render_to_buffer(&mut app, 160, 20);
    let git_row = row_containing(&buffer, "/git").expect("git row");
    let row = buffer_row_text(&buffer, git_row, 0, buffer.area.width);

    assert!(row.contains("last: --queue-commit"));
    assert!(!row.contains("<git args>"));
}

#[test]
fn composer_slash_command_for_each_history_matches_template_row() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.prompt_history = vec![
        "/for-each --items [one] --do 'Do {{item}}' --parallel".to_owned(),
        "/for-each --from-prompt 'List modules' --do 'Do {{item}}' --max-items 3".to_owned(),
    ];
    open_slash_completion_for_test(&mut app, "/for", 0);

    let buffer = render_to_buffer(&mut app, 160, 20);
    let items_row = row_containing(&buffer, "/for-each --items").expect("items row");
    let from_prompt_row =
        row_containing(&buffer, "/for-each --from-prompt").expect("from-prompt row");
    let items_text = buffer_row_text(&buffer, items_row, 0, buffer.area.width);
    let from_prompt_text = buffer_row_text(&buffer, from_prompt_row, 0, buffer.area.width);

    assert!(!items_text.contains("last: --items [one]"));
    assert!(!items_text.contains("--parallel"));
    assert!(!items_text.contains("--from-prompt"));
    assert!(from_prompt_text.contains("last: --from-prompt"));
    assert!(!from_prompt_text.contains("--items [one]"));
}

#[test]
fn composer_slash_command_non_option_history_falls_back_to_generic_hint() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.prompt_history = vec!["/git status".to_owned(), "/git ".to_owned()];
    open_slash_completion_for_test(&mut app, "/g", 0);

    let buffer = render_to_buffer(&mut app, 160, 20);
    let git_row = row_containing(&buffer, "/git").expect("git row");
    let row = buffer_row_text(&buffer, git_row, 0, buffer.area.width);

    assert!(row.contains("[--queue-commit]"));
    assert!(!row.contains("last:"));
}

#[test]
fn composer_for_each_slash_completion_inserts_template_and_places_cursor_in_items() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);

    for ch in "/for".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(
        app.composer.prompt,
        "/for-each --items [] --do 'Do {{item}}' "
    );
    assert_eq!(app.composer.cursor, "/for-each --items [".len());
    assert!(app.composer.slash_completion.is_none());
}

#[test]
fn composer_for_each_slash_completion_inserts_from_prompt_template_and_places_cursor_in_quotes() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);

    for ch in "/for".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(
        app.composer.prompt,
        "/for-each --from-prompt '' --do 'Do {{item}}' "
    );
    assert_eq!(app.composer.cursor, "/for-each --from-prompt '".len());
    assert!(app.composer.slash_completion.is_none());
}

#[test]
fn composer_exit_slash_exits_immediately_without_live_state() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);

    for ch in "/exit".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(should_quit);
    assert_eq!(app.composer.prompt, "");
    assert_eq!(
        app.composer.prompt_history.last().map(String::as_str),
        Some("/exit")
    );
    assert!(app.composer.slash_completion.is_none());
    assert!(app.confirmation.is_none());
}

#[test]
fn composer_quit_slash_ignores_trailing_text_and_exits() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.set_prompt("/quit trailing text".to_owned());

    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(should_quit);
    assert_eq!(app.composer.prompt, "");
    assert_eq!(
        app.composer.prompt_history.last().map(String::as_str),
        Some("/quit trailing text")
    );
    assert!(app.confirmation.is_none());
}

#[test]
fn composer_exit_slash_with_active_task_prompts_abort_all_and_clears_prompt() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    seed_active_task_tab(&mut app, "active task");
    app.handle_key(ctrl_key('i'), &app_tx, &log_tx).unwrap();
    app.composer.focus = ComposerFocus::Prompt;
    app.composer.set_prompt("/exit".to_owned());

    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(!should_quit);
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::QuitAfterAbortAllTasks)
    ));
    assert!(
        app.confirmation
            .as_ref()
            .is_some_and(|(message, _)| message.contains("and quit"))
    );
    assert_eq!(app.composer.prompt, "");
    assert_eq!(
        app.composer.prompt_history.last().map(String::as_str),
        Some("/exit")
    );
}

#[test]
fn composer_quit_slash_prompts_for_live_terminal_and_interactive_sessions() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.push_tab(MainTabKind::Process(Box::new(process_stub(
        &root, "terminal",
    ))));
    app.handle_key(ctrl_key('i'), &app_tx, &log_tx).unwrap();
    app.composer.focus = ComposerFocus::Prompt;
    app.composer.set_prompt("/quit".to_owned());

    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(!should_quit);
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::QuitWithLiveTerminals)
    ));
    assert_eq!(app.composer.prompt, "");
    assert_eq!(
        app.composer.prompt_history.last().map(String::as_str),
        Some("/quit")
    );

    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    app.composer.set_prompt("/qu".to_owned());
    app.refresh_slash_completion(false);

    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(!should_quit);
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::QuitWithLiveInteractive)
    ));
    assert_eq!(app.composer.prompt, "");
    assert_eq!(
        app.composer.prompt_history.last().map(String::as_str),
        Some("/quit")
    );
}

#[test]
fn composer_file_mention_token_detection_is_cursor_aware() {
    assert_eq!(
        file_mention_token_at("@src/main.rs", "@src".len()),
        Some(FileMentionToken {
            start: 0,
            end: "@src/main.rs".len(),
            query: "src".to_owned(),
        })
    );
    assert_eq!(
        file_mention_token_at("open @src/main.rs please", "open @src/main".len()),
        Some(FileMentionToken {
            start: "open ".len(),
            end: "open @src/main.rs".len(),
            query: "src/main".to_owned(),
        })
    );
    assert_eq!(
        file_mention_token_at("open @\"docs/My File.md\" please", "open @\"docs/My".len()),
        Some(FileMentionToken {
            start: "open ".len(),
            end: "open @\"docs/My File.md\"".len(),
            query: "docs/My".to_owned(),
        })
    );
    assert!(file_mention_token_at("email me@example.com", "email me@".len()).is_none());
    assert!(file_mention_token_at("foo@bar", "foo@bar".len()).is_none());
    assert!(file_mention_token_at("@{model}", "@{".len()).is_none());
}

#[test]
fn composer_file_mention_completion_triggers_after_supported_boundaries() {
    for prefix in ["", " ", "[", "(", "{", "<", ",", ":", ";", "=", "'", "\""] {
        let prompt = format!("{prefix}@sr");
        let completion = file_mention_completion(&prompt, prompt.len(), 0, || {
            vec![FileMentionCandidate {
                path: "src/main.rs".to_owned(),
                changed: false,
            }]
        });

        assert!(completion.is_some(), "prefix {prefix:?}");
    }

    for prompt in ["me@example.com", "foo@bar", "@{model}"] {
        let completion = file_mention_completion(prompt, prompt.len(), 0, || {
            vec![FileMentionCandidate {
                path: "src/main.rs".to_owned(),
                changed: false,
            }]
        });

        assert!(completion.is_none(), "{prompt}");
    }
}

#[test]
fn composer_file_mention_candidates_use_git_excludes_and_rank_changed_files() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "changed\n").unwrap();
    fs::create_dir_all(root.join("src/nested")).unwrap();
    fs::write(root.join("src/nested/source.rs"), "fn main() {}\n").unwrap();
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("docs/My File.md"), "# doc\n").unwrap();
    fs::write(root.join("paper.pdf"), [0_u8, 159, 146, 150]).unwrap();
    fs::write(root.join("image.png"), [137_u8, 80, 78, 71]).unwrap();
    fs::write(root.join("binary.bin"), [0_u8, 1, 2, 255]).unwrap();
    fs::write(root.join("archive.zip"), [80_u8, 75, 3, 4]).unwrap();
    fs::write(root.join(".gitignore"), "*.log\n").unwrap();
    fs::write(root.join("ignored.log"), "ignored\n").unwrap();
    let status = parse_git_status_porcelain_z(b"## main\0 M tracked.txt\0");

    let candidates = load_file_mention_candidates(&root, &root, &status);
    let paths = candidates
        .iter()
        .map(|candidate| candidate.path.as_str())
        .collect::<Vec<_>>();

    assert_eq!(paths[0], "tracked.txt");
    assert!(paths.contains(&"src/nested/source.rs"));
    assert!(paths.contains(&"docs/My File.md"));
    assert!(paths.contains(&"paper.pdf"));
    assert!(paths.contains(&"image.png"));
    assert!(!paths.contains(&"binary.bin"));
    assert!(!paths.contains(&"archive.zip"));
    assert!(!paths.contains(&"ignored.log"));
}

#[test]
fn composer_file_mention_candidates_filter_symlink_to_outside_file() {
    let (_temp, root) = temp_git_root();
    let (_outside_temp, outside) = temp_root();
    let outside_file = outside.join("secret.rs");
    fs::write(&outside_file, "fn secret() {}\n").unwrap();
    let link = root.join("secret-link.rs");
    if !create_file_symlink_if_supported(&outside_file, &link) {
        return;
    }

    let candidates = load_file_mention_candidates(&root, &root, &GitStatusSnapshot::default());

    assert!(
        !candidates
            .iter()
            .any(|candidate| candidate.path == "secret-link.rs"),
        "{candidates:?}"
    );
}

#[test]
fn composer_file_mention_candidates_keep_symlink_path_for_inside_git_root() {
    let (_temp, root) = temp_git_root();
    let nested = root.join("nested");
    fs::create_dir_all(&nested).unwrap();
    let target = root.join("shared.rs");
    fs::write(&target, "fn shared() {}\n").unwrap();
    let link = nested.join("shared-link.rs");
    if !create_file_symlink_if_supported(&target, &link) {
        return;
    }

    let candidates = load_file_mention_candidates(&nested, &root, &GitStatusSnapshot::default());

    assert!(
        candidates
            .iter()
            .any(|candidate| candidate.path == "shared-link.rs"),
        "{candidates:?}"
    );
}

#[test]
fn composer_file_mention_completion_filters_published_repository_index() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("live-only.txt"), "exists on disk\n").unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);

    for ch in "@live".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }

    let completion = app.composer.file_completion.as_ref().unwrap();
    assert_eq!(completion.matches.len(), 1);
    assert_eq!(completion.matches[0].path, "live-only.txt");
    assert!(app.file_mention_candidate_refresh_pending.is_none());
}

#[test]
fn composer_file_mention_index_is_reused_for_later_mention_sessions() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);

    for ch in "@one".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    assert!(app.file_mention_candidate_refresh_pending.is_none());

    app.handle_key(
        KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('@'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.file_mention_candidate_refresh_pending.is_none());
    assert!(app.repository_index_projection.is_loaded());
}

#[test]
fn composer_file_mention_completed_empty_index_does_not_retry() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);

    app.handle_key(
        KeyEvent::new(KeyCode::Char('@'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.file_mention_candidate_refresh_pending.is_none());

    app.handle_key(
        KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.file_mention_candidate_refresh_pending.is_none());
    assert!(app.file_mention_candidates.is_empty());
}

#[test]
fn composer_file_mention_completion_filters_and_quotes_acceptance() {
    let (_temp, root) = temp_git_root();
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("docs/My File.md"), "# doc\n").unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    seed_file_mention_candidates(&mut app, &["docs/My File.md"]);

    for ch in "@my".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }

    let completion = app.composer.file_completion.clone().unwrap();
    assert_eq!(completion.matches.len(), 1);
    assert_eq!(completion.matches[0].path, "docs/My File.md");

    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "@\"docs/My File.md\" ");
    assert_eq!(app.composer.cursor, app.composer.prompt.len());
    assert!(app.composer.file_completion.is_none());
}

#[test]
fn composer_file_mention_completion_selects_with_arrows_and_enter() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("choice-a.txt"), "a\n").unwrap();
    fs::write(root.join("choice-b.txt"), "b\n").unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    seed_file_mention_candidates(&mut app, &["choice-a.txt", "choice-b.txt"]);

    for ch in "@choice".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    assert_eq!(app.composer.file_completion.as_ref().unwrap().selected, 0);

    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "@choice-b.txt ");
    assert_eq!(app.composer.cursor, app.composer.prompt.len());
}

#[test]
fn composer_newline_shortcuts_bypass_file_mention_completion_acceptance() {
    for modifiers in [KeyModifiers::SHIFT, KeyModifiers::ALT] {
        let (_temp, root) = temp_git_root();
        fs::write(root.join("choice-a.txt"), "a\n").unwrap();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        seed_file_mention_candidates(&mut app, &["choice-a.txt"]);

        for ch in "@choice".chars() {
            app.handle_key(
                KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
                &app_tx,
                &log_tx,
            )
            .unwrap();
        }
        assert!(app.composer.file_completion.is_some());

        app.handle_key(KeyEvent::new(KeyCode::Enter, modifiers), &app_tx, &log_tx)
            .unwrap();

        assert_eq!(app.composer.prompt, "@choice\n");
        assert!(app.composer.file_completion.is_none());
    }
}

#[test]
fn composer_file_mention_completion_reuses_existing_separator_before_text() {
    let (_temp, root) = temp_git_root();
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root);
    app.composer.set_prompt("@choice next".to_owned());
    app.composer.cursor = "@choice".len();
    app.composer.file_completion =
        file_mention_completion(&app.composer.prompt, app.composer.cursor, 0, || {
            vec![FileMentionCandidate {
                path: "choice-a.txt".to_owned(),
                changed: false,
            }]
        });

    app.accept_file_mention_completion(0);

    assert_eq!(app.composer.prompt, "@choice-a.txt next");
    assert_eq!(app.composer.cursor, "@choice-a.txt ".len());
    assert!(app.composer.file_completion.is_none());
}

#[test]
fn composer_file_mention_acceptance_preserves_suffix_after_caret() {
    for (prefix, suffix, completed) in [
        ("open @sr", "please", "open @src/main.rs "),
        ("review [@sr", "]", "review [@src/main.rs"),
    ] {
        let (_temp, root) = temp_root();
        let (mut app, _app_tx, _log_tx) = test_app_with_channels(root);
        app.composer.set_prompt(format!("{prefix}{suffix}"));
        app.composer.cursor = prefix.len();
        app.composer.file_completion = Some(FileMentionCompletion {
            selected: 0,
            token_start: 0,
            token_end: app.composer.prompt.len(),
            matches: vec![FileMentionCandidate {
                path: "src/main.rs".to_owned(),
                changed: false,
            }],
        });

        app.accept_file_mention_completion(0);

        assert_eq!(app.composer.prompt, format!("{completed}{suffix}"));
        assert_eq!(app.composer.cursor, completed.len());
        assert!(app.composer.file_completion.is_none());
    }
}

#[test]
fn composer_file_mention_backspace_before_at_does_not_panic() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.set_prompt(" @src/main.rs".to_owned());
    app.composer.cursor = 1;

    app.handle_key(
        KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "@src/main.rs");
    assert_eq!(app.composer.cursor, 0);
    assert!(app.composer.file_completion.is_none());
}

#[test]
fn composer_file_mention_completion_dismisses_with_esc_and_preserves_slash_completion() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    seed_file_mention_candidates(&mut app, &["tracked.txt"]);

    app.handle_key(
        KeyEvent::new(KeyCode::Char('@'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.composer.file_completion.is_some());
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.composer.file_completion.is_none());
    assert_eq!(app.focus_pane, FocusPane::Composer);

    app.composer.clear_prompt();
    for ch in "/ter".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    assert!(app.composer.slash_completion.is_some());
    assert!(app.composer.file_completion.is_none());
    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "/terminal ");
}

#[test]
fn composer_prompt_render_cache_invalidates_on_workflows_and_skill_names() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.prompt = "/custom".to_owned();
    app.composer.cursor = app.composer.prompt.len();

    render_to_buffer(&mut app, 100, 20);
    let first_generation = app
        .composer
        .prompt_render_cache
        .as_ref()
        .unwrap()
        .generation();

    app.workflows.push(crate::registry::WorkflowSummary {
        id: "custom".to_owned(),
        description: "custom workflow".to_owned(),
        input_schema: json!({ "type": "object" }),
    });
    render_to_buffer(&mut app, 100, 20);
    let workflow_generation = app
        .composer
        .prompt_render_cache
        .as_ref()
        .unwrap()
        .generation();
    assert!(workflow_generation > first_generation);
    assert!(
        app.composer
            .prompt_render_cache
            .as_ref()
            .unwrap()
            .key()
            .workflow_ids()
            .contains(&"custom".to_owned())
    );

    app.cached_skill_names.push("review-skill".to_owned());
    render_to_buffer(&mut app, 100, 20);
    let skill_generation = app
        .composer
        .prompt_render_cache
        .as_ref()
        .unwrap()
        .generation();
    assert!(skill_generation > workflow_generation);
    assert!(
        app.composer
            .prompt_render_cache
            .as_ref()
            .unwrap()
            .key()
            .skill_names()
            .contains(&"review-skill".to_owned())
    );
}

#[test]
fn composer_prompt_does_not_highlight_normal_prose_or_non_leading_slash_text() {
    let (_temp, root) = temp_root();
    for (prompt, needle) in [
        ("Please run tests", "Please"),
        ("Please run /git commit -m message", "/git"),
    ] {
        let mut app = test_app(root.clone());
        app.composer.prompt = prompt.to_owned();
        app.composer.cursor = app.composer.prompt.len();
        app.focus_pane = FocusPane::Composer;
        app.composer.focus = ComposerFocus::Prompt;

        let buffer = render_to_buffer(&mut app, 100, 20);
        let position = composer_prompt_text_position(&buffer, &app, needle);
        assert_ne!(buffer[position].fg, app.palette.warning);
        assert_ne!(buffer[position].fg, app.palette.accent);
        assert!(!buffer[position].modifier.contains(Modifier::BOLD));
    }
}

#[test]
fn composer_prompt_highlights_cached_skill_slash_commands() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.cached_skill_names = vec!["grill-me".to_owned()];
    app.composer.prompt = "/grill-me stress this plan".to_owned();
    app.composer.cursor = app.composer.prompt.len();
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;

    let buffer = render_to_buffer(&mut app, 100, 20);
    let command = composer_prompt_text_position(&buffer, &app, "/grill-me");

    assert_eq!(buffer[command].fg, app.palette.accent);
    assert!(buffer[command].modifier.contains(Modifier::BOLD));
}

#[test]
fn composer_slash_workflows_do_not_shadow_static_utilities() {
    let workflows = vec![crate::registry::WorkflowSummary {
        id: "git".to_owned(),
        description: "fake git workflow".to_owned(),
        input_schema: serde_json::json!({}),
    }];

    let matches = slash_command_matches("/git", &workflows);

    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].name, "/git");
    assert_eq!(matches[0].description, "Run git in this workspace");
    assert!(matches!(matches[0].kind, SlashCommandKind::Git));
}

#[test]
fn composer_slash_commands_include_discovered_skills_without_shadowing_utilities() {
    let (_temp, root) = temp_root();
    let app = test_app(root);
    let skills = vec!["grill-me".to_owned(), "git".to_owned()];

    let matches = slash_command_matches_with_skills("/", &app.workflows, &skills);
    assert_eq!(matches.last().unwrap().name, "/grill-me");
    let git = matches
        .iter()
        .find(|command| command.name == "/git")
        .unwrap();
    assert!(matches!(git.kind, SlashCommandKind::Git));

    let matches = slash_command_matches_with_skills("/gr", &app.workflows, &skills);
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].name, "/grill-me");
    assert!(matches!(
        &matches[0].kind,
        SlashCommandKind::Skill { skill } if skill == "grill-me"
    ));
}

#[test]
fn composer_slash_enter_completes_incomplete_command() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.prompt_history = vec!["previous prompt".to_owned()];

    for ch in "/ter".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "/terminal ");
    assert_eq!(app.composer.prompt_history, vec!["previous prompt"]);
    assert!(
        app.tabs
            .iter()
            .all(|tab| !matches!(tab.kind, MainTabKind::Process(_)))
    );
}

#[test]
fn composer_newline_shortcuts_bypass_slash_completion_acceptance() {
    for modifiers in [KeyModifiers::SHIFT, KeyModifiers::ALT] {
        let (_temp, root) = temp_root();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);

        for ch in ['/', 't'] {
            app.handle_key(
                KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
                &app_tx,
                &log_tx,
            )
            .unwrap();
        }
        assert!(app.composer.slash_completion.is_some());

        app.handle_key(KeyEvent::new(KeyCode::Enter, modifiers), &app_tx, &log_tx)
            .unwrap();

        assert_eq!(app.composer.prompt, "/t\n");
        assert!(app.composer.slash_completion.is_none());
        assert!(app.active_tasks.is_empty());
        assert!(
            app.tabs
                .iter()
                .all(|tab| !matches!(tab.kind, MainTabKind::Process(_)))
        );
    }
}

#[test]
fn composer_slash_selector_tab_completes_but_enter_applies() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.prompt_history = vec!["previous prompt".to_owned()];

    for ch in "/codex-p".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "/codex-plan ");
    assert_eq!(app.composer.mode, ComposerMode::Workflow);
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Default);
    assert_eq!(app.composer.prompt_history, vec!["previous prompt"]);

    app.composer.prompt = "/codex-r".to_owned();
    app.composer.slash_completion =
        slash_command_completion(&app.composer.prompt, 0, &app.workflows);
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.mode, ComposerMode::Interactive);
    assert_eq!(app.composer.interactive_harness, InteractiveHarness::Codex);
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Default);
    assert_eq!(app.composer.prompt, "/review");
    assert!(app.review_picker.is_some());
    assert!(app.composer.slash_completion.is_none());
    assert_eq!(app.composer.prompt_history, vec!["previous prompt"]);
}

#[test]
fn composer_slash_enter_records_fully_typed_selector_command() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);

    for ch in "/codex-review".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.mode, ComposerMode::Interactive);
    assert_eq!(app.composer.interactive_harness, InteractiveHarness::Codex);
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Default);
    assert_eq!(app.composer.prompt, "/review");
    assert!(app.review_picker.is_some());
    assert!(app.composer.prompt_history.is_empty());

    app.captured_chat_launches = Some(vec![]);
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let launches = app.captured_chat_launches.unwrap();
    assert_eq!(launches[0].preset, InteractivePreset::Review);
    assert_eq!(
        launches[0].harness_options.effort.as_deref(),
        Some("medium")
    );
}

#[test]
fn composer_slash_enter_records_fully_typed_utility_command() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());

    for ch in "/exit".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt_history, vec!["/exit"]);
    let (state, warning) = load_tui_state(&root);
    assert!(warning.is_none());
    assert_eq!(state.prompt_history, vec!["/exit"]);
}

#[tokio::test(flavor = "current_thread")]
async fn composer_slash_selectors_apply_and_leave_trailing_prompt_for_next_enter() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let workflow_id = app.workflows[0].id.clone();

    app.composer.prompt = format!("/{workflow_id} implement this");
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.mode, ComposerMode::Workflow);
    assert_eq!(app.composer.workflow_id, workflow_id);
    assert_eq!(app.composer.prompt, "implement this");
    assert!(app.confirmation.is_none());

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.confirmation.is_none());
    assert_eq!(app.active_tasks.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    active.cancellation_token.cancel();
    assert_eq!(app.composer.prompt, "");
}

#[tokio::test(flavor = "current_thread")]
async fn composer_ask_slash_uses_selector_then_launches_on_next_enter() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);

    app.composer.prompt = "/ask explain this module".to_owned();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.mode, ComposerMode::Workflow);
    assert_eq!(app.composer.workflow_id, "ask");
    assert_eq!(app.composer.prompt, "explain this module");
    assert!(app.active_tasks.is_empty());

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.active_tasks.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    assert_eq!(active.workflow_id, "ask");
    assert_single_step_ask(&read_active_task_metadata(active));
    active.cancellation_token.cancel();
    assert_eq!(app.composer.prompt, "");
}

#[test]
fn composer_selection_clears_on_single_click_focus_change_clear_and_dismisses_completions() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);

    for ch in "/pla".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    assert!(app.composer.slash_completion.is_some());

    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    assert!(composer_selection_bounds(&app).is_some());
    assert!(app.composer.slash_completion.is_none());

    let buffer = render_to_buffer(&mut app, 100, 20);
    let slash = text_position(&buffer, "/pla").expect("prompt text");
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), slash.0, slash.1),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Up(MouseButton::Left), slash.0, slash.1),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.composer.selection.is_none());

    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    assert!(composer_selection_bounds(&app).is_some());
    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.focus, ComposerFocus::Mode);
    assert!(app.composer.selection.is_none());

    app.composer.clear_prompt();
    assert!(app.composer.selection.is_none());
}

#[test]
fn composer_slash_completion_up_down_precedes_prompt_history() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.prompt_history = vec!["history".to_owned()];

    app.handle_key(
        KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.composer.slash_completion,
        Some(SlashCommandCompletion { selected: 0 })
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "/");
    assert_eq!(
        app.composer.slash_completion,
        Some(SlashCommandCompletion { selected: 1 })
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "/");
    assert_eq!(
        app.composer.slash_completion,
        Some(SlashCommandCompletion { selected: 0 })
    );
}

#[test]
fn composer_git_command_uses_priority_enqueue() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.composer.prompt = "/git status".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let store = QueueStore::new(root);
    let state = store.read_state().unwrap();
    assert_eq!(state.priority_groups.len(), 1);
    assert!(state.priority_episode.is_some());
    let git_id = state.priority_groups[0].git_command_id;
    assert_eq!(
        store.read_item(git_id).unwrap().status,
        QueueItemStatus::Pending
    );
    assert_eq!(app.queue_items.first().map(|item| item.id), Some(git_id));
}

#[tokio::test(flavor = "current_thread")]
async fn composer_git_starts_worker_through_blocked_head_and_pause() {
    let (_temp, root) = temp_git_root();
    let store = QueueStore::new(root.clone());
    let mut head = test_queue_item("blocked-head");
    head.status = QueueItemStatus::Blocked;
    store.write_item(&head).unwrap();
    store.set_paused(true).unwrap();

    let (mut app, _app_tx, log_tx) = test_app_with_channels(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.composer.prompt = "/git status".to_owned();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.queue_worker_active);

    let git_id = store.read_state().unwrap().priority_groups[0].git_command_id;
    loop {
        let message = rx.recv().await.expect("queue worker message");
        app.handle_tui_message(message);
        if !app.queue_worker_active {
            break;
        }
    }
    assert_eq!(
        store.read_item(git_id).unwrap().status,
        QueueItemStatus::Succeeded
    );
    assert_eq!(
        store.read_item(head.id).unwrap().status,
        QueueItemStatus::Blocked
    );
    let episode = store
        .read_state()
        .unwrap()
        .priority_episode
        .expect("retry deferred while paused");
    assert!(episode.bypassed_item_ids.contains(&head.id));
}

#[tokio::test(flavor = "current_thread")]
async fn queue_worker_starts_for_store_priority_with_stale_blocked_cache() {
    let (_temp, root) = temp_git_root();
    let store = QueueStore::new(root.clone());
    let mut head = test_queue_item("blocked-head");
    head.status = QueueItemStatus::Blocked;
    store.write_item(&head).unwrap();
    enqueue_priority_git_command(&root, vec!["status".to_owned()], false).unwrap();
    store.set_paused(true).unwrap();

    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.queue_items = vec![head.clone()];
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.start_queue_worker_if_needed(&tx);
    assert!(app.queue_worker_active);

    loop {
        let message = rx.recv().await.expect("queue worker message");
        app.handle_tui_message(message);
        if !app.queue_worker_active {
            break;
        }
    }
    let state = store.read_state().unwrap();
    let git_id = state.priority_groups[0].git_command_id;
    assert_eq!(
        store.read_item(git_id).unwrap().status,
        QueueItemStatus::Succeeded
    );
    assert_eq!(
        store.read_item(head.id).unwrap().status,
        QueueItemStatus::Blocked
    );
    assert!(
        state
            .priority_episode
            .expect("retry deferred while paused")
            .bypassed_item_ids
            .contains(&head.id)
    );
}
