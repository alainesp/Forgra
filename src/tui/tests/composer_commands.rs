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
