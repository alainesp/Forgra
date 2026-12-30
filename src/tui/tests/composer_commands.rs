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
