use super::*;

#[test]
fn task_delivery_in_scope_unusual_path_queue_test_mutation_passes_scope_validation() {
    let (_temp, root) = temp_git_repo();
    let path = "dir/a b/file name.txt";
    let patch = fast_new_file_patch(&root, path, "after check mutation\n");
    let touched_paths = GitRepo::patch_touched_paths_from_bytes(patch.as_bytes());
    assert!(touched_paths.contains(path));

    fs::create_dir_all(root.join("dir/a b")).unwrap();
    fs::write(root.join(path), "after check mutation\n").unwrap();
    GitRepo::validate_changed_paths_in_scope(&root, &touched_paths).unwrap();
    fs::write(root.join("outside.txt"), "outside patch").unwrap();
    let error = GitRepo::validate_changed_paths_in_scope(&root, &touched_paths).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("outside original patch scope: outside.txt")
    );
}

#[test]
fn queue_test_failure_classifies_missing_nextest_as_infrastructure() {
    let tests = failed_queue_tests(
        vec!["cargo", "nextest", "run"],
        Some(101),
        "",
        "error: no such command: `nextest`\n\nhelp: a command with a similar name exists: `test`",
    );

    match classify_queue_test_failure(&tests) {
        Some(QueueTestFailureClassification::Infrastructure { reason }) => {
            assert!(reason.contains("nextest"), "{reason}");
        }
        other => panic!("expected infrastructure classification, got {other:?}"),
    }
}

#[test]
fn queue_test_failure_classifies_timeout_as_infrastructure() {
    let tests = failed_queue_tests(
        vec!["cargo", "nextest", "run"],
        None,
        "",
        "queue tests timed out after 1 seconds",
    );

    match classify_queue_test_failure(&tests) {
        Some(QueueTestFailureClassification::Infrastructure { reason }) => {
            assert!(reason.contains("timed out"), "{reason}");
        }
        other => panic!("expected infrastructure classification, got {other:?}"),
    }
}

#[test]
fn queue_test_failure_classifies_launch_failure_as_infrastructure() {
    let tests = failed_queue_tests(
        vec!["missing-check-binary"],
        None,
        "",
        "failed to launch queue test 'missing-check-binary': program not found",
    );

    assert!(matches!(
        classify_queue_test_failure(&tests),
        Some(QueueTestFailureClassification::Infrastructure { .. })
    ));
}

#[test]
fn queue_test_failure_classifies_validation_failures_as_code() {
    let cases = [
        failed_queue_tests(
            vec!["cargo", "fmt", "--check"],
            Some(1),
            "Diff in src/lib.rs:1:\n",
            "",
        ),
        failed_queue_tests(
            vec!["cargo", "clippy", "--all-targets", "--", "-D", "warnings"],
            Some(101),
            "",
            "error: this lint should be fixed\n",
        ),
        failed_queue_tests(
            vec!["cargo", "nextest", "run"],
            Some(100),
            "test failing_test ... FAILED\n",
            "",
        ),
    ];

    for tests in cases {
        assert_eq!(
            classify_queue_test_failure(&tests),
            Some(QueueTestFailureClassification::Code)
        );
    }
}

#[tokio::test]
async fn queue_test_launch_failure_is_failed_test_result() {
    let (_temp, root) = temp_git_repo();
    let command = vec!["forgra-definitely-missing-queue-check".to_owned()];
    let config = ForgraConfig {
        queue: crate::harness_config::QueueConfig {
            tests: vec![command.clone()],
            test_timeout_seconds: 30,
        },
        ..ForgraConfig::default()
    };
    let executor = QueueExecutor::new(root.clone(), HarnessAdapterMap::new());
    let mut item = QueueItem::new(
        QueueItemKind::GitCommand {
            args: vec!["status".to_owned()],
            queue_commit: false,
            stage_all: false,
        },
        QueueItemSource::User {
            label: "test".to_owned(),
        },
    );

    let tests = executor
        .run_queue_tests_collect(&mut item, &root, &config)
        .await
        .unwrap();

    assert!(!tests.passed);
    assert_eq!(tests.commands.len(), 1);
    assert_eq!(tests.commands[0].command, command);
    assert_eq!(tests.commands[0].status_code, None);
    assert!(tests.commands[0].stderr.contains("failed to launch"));
    assert!(matches!(
        classify_queue_test_failure(&tests),
        Some(QueueTestFailureClassification::Infrastructure { .. })
    ));
}
