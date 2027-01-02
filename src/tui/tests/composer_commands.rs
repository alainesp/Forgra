use super::*;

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

    let mut mention_text_cache = Default::default();
    let candidates = load_file_mention_candidates(&root, &root, &status, &mut mention_text_cache);
    assert!(!mention_text_cache.is_empty());
    let cached_len = mention_text_cache.len();
    let repeated = load_file_mention_candidates(&root, &root, &status, &mut mention_text_cache);
    assert_eq!(repeated, candidates);
    assert_eq!(mention_text_cache.len(), cached_len);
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

    let candidates = load_file_mention_candidates(
        &root,
        &root,
        &GitStatusSnapshot::default(),
        &mut Default::default(),
    );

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

    let candidates = load_file_mention_candidates(
        &nested,
        &root,
        &GitStatusSnapshot::default(),
        &mut Default::default(),
    );

    assert!(
        candidates
            .iter()
            .any(|candidate| candidate.path == "shared-link.rs"),
        "{candidates:?}"
    );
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

fn workflow_submission_app() -> (
    TestTempDir,
    TuiApp,
    mpsc::UnboundedSender<TuiMessage>,
    mpsc::UnboundedSender<TaskEvent>,
) {
    let (temp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    // Keep the prepared task queued instead of spawning a harness worker.
    app.max_active_tasks = 0;
    app.composer.mode = ComposerMode::Workflow;
    app.composer.workflow_id = "plan_implement_review".to_owned();
    app.composer.focus = ComposerFocus::Prompt;
    app.composer.slash_completion = None;
    app.composer.file_completion = None;
    app.focus_pane = FocusPane::Composer;
    (temp, app, tx, logs)
}

fn submit_prompt_with_enter(
    app: &mut TuiApp,
    tx: &mpsc::UnboundedSender<TuiMessage>,
    logs: &mpsc::UnboundedSender<TaskEvent>,
    prompt: &str,
) -> bool {
    app.composer.set_prompt(prompt.to_owned());
    app.composer.slash_completion = None;
    app.composer.file_completion = None;
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), tx, logs)
        .unwrap()
}

fn prepared_metadata(app: &TuiApp, prompt: &str) -> TaskMetadata {
    let active = app
        .active_tasks
        .values()
        .find(|active| active.prompt.as_deref() == Some(prompt))
        .unwrap_or_else(|| {
            panic!(
                "no prepared task with prompt {prompt:?}; active prompts: {:?}",
                app.active_tasks
                    .values()
                    .map(|active| active.prompt.clone())
                    .collect::<Vec<_>>()
            )
        });
    let task_id = active.task_id.unwrap();
    ArtifactStore::find_from(&app.state_dir, task_id)
        .unwrap()
        .read_metadata()
        .unwrap()
}

#[test]
fn workflow_prompt_with_apostrophe_submits_on_enter() {
    let (_temp, mut app, tx, logs) = workflow_submission_app();
    let prompt = "don't change the Dashboard provider usage warnings";

    let should_quit = submit_prompt_with_enter(&mut app, &tx, &logs, prompt);

    assert!(!should_quit);
    assert_eq!(app.error_message, None);
    let metadata = prepared_metadata(&app, prompt);
    assert_eq!(metadata.input.as_ref().unwrap().user_prompt, prompt);
    assert!(metadata.depends_on.is_empty());
    assert!(app.composer.prompt.is_empty());
}

#[test]
fn workflow_prompt_with_leading_dependency_and_apostrophe_submits_on_enter() {
    let (_temp, mut app, tx, logs) = workflow_submission_app();
    assert!(!submit_prompt_with_enter(
        &mut app,
        &tx,
        &logs,
        "prepare predecessor task"
    ));
    assert_eq!(app.error_message, None);
    let dependency = prepared_metadata(&app, "prepare predecessor task").id;
    let task_prompt = "don't stop believing";
    let prompt = format!("--depends-on {dependency} {task_prompt}");

    let should_quit = submit_prompt_with_enter(&mut app, &tx, &logs, &prompt);

    assert!(!should_quit);
    assert_eq!(app.error_message, None);
    let metadata = prepared_metadata(&app, task_prompt);
    assert_eq!(metadata.input.as_ref().unwrap().user_prompt, task_prompt);
    assert_eq!(metadata.depends_on, vec![dependency]);
}

#[test]
fn serial_prompt_with_apostrophe_submits_on_enter() {
    let (_temp, mut app, tx, logs) = workflow_submission_app();
    let task_prompt = "don't stop believing";
    let prompt = format!("/serial {task_prompt}");

    let should_quit = submit_prompt_with_enter(&mut app, &tx, &logs, &prompt);

    assert!(!should_quit);
    assert_eq!(app.error_message, None);
    let metadata = prepared_metadata(&app, task_prompt);
    assert_eq!(metadata.input.as_ref().unwrap().user_prompt, task_prompt);
}

#[test]
fn git_command_with_unterminated_quote_shows_inline_error_and_keeps_draft() {
    let (_temp, mut app, tx, logs) = workflow_submission_app();
    let prompt = "/git commit -m \"unterminated";

    let should_quit = submit_prompt_with_enter(&mut app, &tx, &logs, prompt);

    assert!(!should_quit);
    let error = app.error_message.as_deref().unwrap_or_else(|| {
        panic!(
            "expected git parse error, prompt: {:?}",
            app.composer.prompt
        )
    });
    assert!(error.contains("git command parse failed"), "{error}");
    assert_eq!(app.composer.prompt, prompt);
    assert!(
        QueueStore::new(app.state_dir.clone())
            .list_items()
            .unwrap()
            .is_empty()
    );
    assert!(app.queue_items.is_empty());
}

#[test]
fn for_each_quote_free_prompt_submits_on_enter() {
    let (_temp, mut app, tx, logs) = workflow_submission_app();
    let prompt = r#"/for-each --items [auth, billing] --do Update {{item}}'s docs and don't break "v1" APIs"#;

    let should_quit = submit_prompt_with_enter(&mut app, &tx, &logs, prompt);

    assert!(!should_quit);
    assert_eq!(app.error_message, None);
    assert!(app.composer.prompt.is_empty());
    for (item, expected_prompt) in [
        ("auth", r#"Update auth's docs and don't break "v1" APIs"#),
        (
            "billing",
            r#"Update billing's docs and don't break "v1" APIs"#,
        ),
    ] {
        let metadata = prepared_metadata(&app, expected_prompt);
        let input = metadata.input.as_ref().unwrap();
        assert_eq!(input.user_prompt, expected_prompt);
        let for_each = &input.input.as_ref().unwrap()["for_each"];
        assert_eq!(for_each["item"].as_str(), Some(item));
        assert_eq!(
            for_each["prompt_template"].as_str(),
            Some(r#"Update {{item}}'s docs and don't break "v1" APIs"#)
        );
        assert!(metadata.depends_on.is_empty());
    }
    assert_eq!(app.active_tasks.len(), 2);
}

#[test]
fn for_each_quote_free_prompt_with_leading_dependency_submits_on_enter() {
    let (_temp, mut app, tx, logs) = workflow_submission_app();
    assert!(!submit_prompt_with_enter(
        &mut app,
        &tx,
        &logs,
        "prepare predecessor task"
    ));
    assert_eq!(app.error_message, None);
    let dependency = prepared_metadata(&app, "prepare predecessor task").id;
    let prompt = format!(
        "/for-each --depends-on {dependency} --items [auth, billing] --do Update {{{{item}}}}'s docs and don't break \"v1\" APIs"
    );

    let should_quit = submit_prompt_with_enter(&mut app, &tx, &logs, &prompt);

    assert!(!should_quit);
    assert_eq!(app.error_message, None);
    assert!(app.composer.prompt.is_empty());
    for (item, expected_prompt) in [
        ("auth", r#"Update auth's docs and don't break "v1" APIs"#),
        (
            "billing",
            r#"Update billing's docs and don't break "v1" APIs"#,
        ),
    ] {
        let metadata = prepared_metadata(&app, expected_prompt);
        let input = metadata.input.as_ref().unwrap();
        assert_eq!(input.user_prompt, expected_prompt);
        let for_each = &input.input.as_ref().unwrap()["for_each"];
        assert_eq!(for_each["item"].as_str(), Some(item));
        assert_eq!(
            for_each["prompt_template"].as_str(),
            Some(r#"Update {{item}}'s docs and don't break "v1" APIs"#)
        );
        assert_eq!(metadata.depends_on, vec![dependency]);
    }
}

#[test]
fn invalid_for_each_input_shows_inline_error_and_keeps_draft() {
    let (_temp, mut app, tx, logs) = workflow_submission_app();
    for (prompt, expected_error) in [
        (
            "/for-each --from-prompt  --do Do {{item}}",
            "--from-prompt requires a prompt",
        ),
        (
            "/for-each --items [a] --do Do {{item}} --max-items 5 --max-items 3",
            "provided more than once",
        ),
    ] {
        let should_quit = submit_prompt_with_enter(&mut app, &tx, &logs, prompt);

        assert!(!should_quit);
        let error = app
            .error_message
            .as_deref()
            .unwrap_or_else(|| panic!("expected /for-each error for {prompt:?}"));
        assert!(error.contains(expected_error), "{prompt:?}: {error}");
        assert_eq!(app.composer.prompt, prompt);
        assert!(app.active_tasks.is_empty());
        assert!(
            QueueStore::new(app.state_dir.clone())
                .list_items()
                .unwrap()
                .is_empty()
        );
        assert!(app.queue_items.is_empty());
        app.error_message = None;
    }
}

#[test]
fn typing_quote_free_for_each_and_rendering_slash_hints_performs_no_ui_thread_io() {
    let (_temp, mut app, tx, logs) = workflow_submission_app();
    app.composer.prompt_history = vec![
        r#"/for-each --items [auth, billing] --do Update {{item}}'s docs and don't break "v1" APIs"#
            .to_owned(),
    ];
    let typed = "/for-each --from-prompt List `--serial` flags --do -- Update {{item}}'s \"quoted\" APIs --serial";

    let guard = super::super::guarded_fs::forbid_io();
    for ch in typed.chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        let _ = render_to_buffer(&mut app, 160, 36);
    }
    let _ = render_to_buffer(&mut app, 160, 36);
    assert_eq!(app.composer.prompt, typed);

    app.composer.set_prompt("/for-each".to_owned());
    app.composer.cursor = app.composer.prompt.len();
    app.refresh_slash_completion(false);
    let screen = render_to_text(&mut app, 200, 40);
    assert!(screen.contains("/for-each --items"), "{screen}");
    assert!(
        screen.contains("last: --items [auth, billing] --do"),
        "{screen}"
    );
    drop(guard);

    let guard = super::super::guarded_fs::forbid_io();
    let screen = render_to_text(&mut app, 200, 40);
    assert!(
        screen.contains("last: --items [auth, billing] --do"),
        "{screen}"
    );
    drop(guard);
}

#[test]
fn non_git_workspace_discovers_claude_skills_for_default_chat_autocomplete() {
    let (_temp, root) = temp_root();
    let skill_dir = root.join(".claude").join("skills").join("non-git-skill");
    fs::create_dir_all(&skill_dir).unwrap();
    fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: non-git-skill\ndescription: Works outside Git\n---\nBody\n",
    )
    .unwrap();

    let mut app = test_app(root.clone());
    assert!(app.repo_context.is_none());
    let needs = ProjectRefreshNeeds {
        status: false,
        history: false,
        stashes: false,
        config: false,
        skills: true,
        worktree_sizes: false,
    };
    let snapshot = crate::tui::shell::load_project_refresh_snapshot_with_context(
        &app.base_dir,
        &app.state_dir,
        app.git_base_dir(),
        &app.explorer.root,
        &app.explorer.expanded,
        None,
        needs,
        &ProjectRefreshFingerprints::default(),
        None,
        None,
        false,
    );
    let claude_skills = snapshot.claude_skills.expect("claude skills discovered");
    assert!(
        claude_skills.iter().any(|name| name == "non-git-skill"),
        "{claude_skills:?}"
    );
    app.cached_claude_skills = claude_skills;

    let tab_id = app.next_tab_id;
    app.next_tab_id += 1;
    let tab = app.new_chat_draft(tab_id, InteractiveHarness::Claude, root);
    app.push_tab_with_id_dashboard_pane(tab_id, MainTabKind::CodexSession(Box::new(tab)));
    app.activate_tab_by_id(tab_id);
    app.composer.interactive_harness = InteractiveHarness::Claude;
    app.composer.interactive_preset = InteractivePreset::Default;
    app.composer.set_prompt("/non-git".to_owned());
    app.composer.cursor = app.composer.prompt.len();
    let matches = app.composer_slash_command_matches();
    assert!(
        matches.iter().any(|cmd| cmd.name == "/non-git-skill"),
        "{matches:?}"
    );
}

#[test]
fn for_each_autocomplete_inserts_two_line_templates_via_tab_enter_and_click_and_submits() {
    let (_temp, mut app, tx, logs) = workflow_submission_app();

    // 1. Tab completion on /for-each --items inserts 2-line template, renders across 2 rows,
    //    navigates from line 1 to line 2 with Down, and submits cleanly.
    for ch in "/for".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
    }
    assert!(app.composer.slash_completion.is_some());
    app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    assert_eq!(
        app.composer.prompt,
        "/for-each --items []\n--do Do {{item}}"
    );
    assert_eq!(app.composer.cursor, "/for-each --items [".len());
    assert!(app.composer.slash_completion.is_none());

    let screen = render_to_text(&mut app, 120, 32);
    let line1_row = screen
        .lines()
        .position(|line| line.contains("/for-each --items []"))
        .unwrap_or_else(|| panic!("missing line 1 in:\n{screen}"));
    let line2_row = screen
        .lines()
        .position(|line| line.contains("--do Do {{item}}"))
        .unwrap_or_else(|| panic!("missing line 2 in:\n{screen}"));
    assert_eq!(
        line2_row,
        line1_row + 1,
        "expected adjacent rows:\n{screen}"
    );

    for ch in "auth, billing".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
    }
    app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    assert!(
        app.composer.cursor > app.composer.prompt.find('\n').unwrap(),
        "Down should move caret onto line 2, cursor={}",
        app.composer.cursor
    );
    app.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    for ch in " docs".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    assert_eq!(app.error_message, None);
    assert!(app.composer.prompt.is_empty());
    assert_eq!(app.active_tasks.len(), 2);
    assert_eq!(
        prepared_metadata(&app, "Do auth docs")
            .input
            .as_ref()
            .unwrap()
            .user_prompt,
        "Do auth docs"
    );
    assert_eq!(
        prepared_metadata(&app, "Do billing docs")
            .input
            .as_ref()
            .unwrap()
            .user_prompt,
        "Do billing docs"
    );

    // 2. Enter completion on /for-each --from-prompt inserts 2-line template with caret on line 1.
    for ch in "/for".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
    }
    app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    assert_eq!(
        app.composer.prompt,
        "/for-each --from-prompt \n--do Do {{item}}"
    );
    assert_eq!(app.composer.cursor, "/for-each --from-prompt ".len());
    assert!(app.composer.slash_completion.is_none());

    // 3. Clicking either /for-each template in the slash menu inserts the 2-line template.
    app.composer.clear_prompt();
    for ch in "/for".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
    }
    let _ = render_to_buffer(&mut app, 120, 32);
    let items_hit = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerSlashCommand(0))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        items_hit.area.x,
        items_hit.area.y,
    ));
    assert_eq!(
        app.composer.prompt,
        "/for-each --items []\n--do Do {{item}}"
    );
    assert_eq!(app.composer.cursor, "/for-each --items [".len());

    app.composer.clear_prompt();
    for ch in "/for".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
    }
    let _ = render_to_buffer(&mut app, 120, 32);
    let from_prompt_hit = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerSlashCommand(1))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        from_prompt_hit.area.x,
        from_prompt_hit.area.y,
    ));
    assert_eq!(
        app.composer.prompt,
        "/for-each --from-prompt \n--do Do {{item}}"
    );
    assert_eq!(app.composer.cursor, "/for-each --from-prompt ".len());
}

#[test]
fn submitting_unedited_two_line_for_each_from_prompt_keeps_draft_and_reports_error() {
    let (_temp, mut app, tx, logs) = workflow_submission_app();
    for ch in "/for".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
    }
    app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    let expected = "/for-each --from-prompt \n--do Do {{item}}";
    assert_eq!(app.composer.prompt, expected);

    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
    assert!(!should_quit);
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|err| err.contains("--from-prompt requires a prompt")),
        "{:?}",
        app.error_message
    );
    assert_eq!(app.composer.prompt, expected);
    assert!(app.active_tasks.is_empty());
    assert!(
        QueueStore::new(app.state_dir.clone())
            .list_items()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn for_each_autocomplete_vertical_navigation_and_multiline_history_perform_no_ui_thread_io() {
    let (_temp, mut app, tx, logs) = workflow_submission_app();
    app.composer.prompt_history = vec![
        "/for-each --items [one, two]\n--do First {{item}}".to_owned(),
        "/for-each --from-prompt List crates\n--do Second {{item}}".to_owned(),
    ];
    let _ = render_to_buffer(&mut app, 120, 32);

    let guard = super::super::guarded_fs::forbid_io();
    for ch in "/for".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
    }
    app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    assert_eq!(
        app.composer.prompt,
        "/for-each --items []\n--do Do {{item}}"
    );
    let _ = render_to_buffer(&mut app, 120, 32);

    app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    assert!(app.composer.cursor > app.composer.prompt.find('\n').unwrap());
    app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    assert_eq!(app.composer.cursor, "/for-each --items [".len());

    // Pressing Up on row 0 recalls multiline history with cursor on row 0.
    app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    assert_eq!(
        app.composer.prompt,
        "/for-each --from-prompt List crates\n--do Second {{item}}"
    );
    assert_eq!(
        app.composer.cursor,
        "/for-each --from-prompt List crates".len()
    );

    // Immediate Up steps to older multiline entry without getting trapped line-by-line.
    app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    assert_eq!(
        app.composer.prompt,
        "/for-each --items [one, two]\n--do First {{item}}"
    );
    assert_eq!(app.composer.cursor, "/for-each --items [one, two]".len());

    // Down enters line 2, then next Down steps forward through history.
    app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    assert_eq!(app.composer.cursor, app.composer.prompt.len());
    app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    assert_eq!(
        app.composer.prompt,
        "/for-each --from-prompt List crates\n--do Second {{item}}"
    );
    assert_eq!(app.composer.cursor, app.composer.prompt.len());
    let _ = render_to_buffer(&mut app, 120, 32);
    drop(guard);
}
