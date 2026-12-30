use super::*;

fn non_utf8_repo() -> (crate::test_support::TestTempDir, Utf8PathBuf, GitRepo) {
    let (temp, root) = temp_git_repo();
    let repo = GitRepo::require(&root).unwrap();
    repo.ensure_forgra_excluded().unwrap();
    fs::write(root.join("legacy.txt"), b"base \xa9\n").unwrap();
    commit_all(&root, "base");
    (temp, root, repo)
}

#[test]
fn dirty_path_fingerprint_distinguishes_distinct_non_utf8_bytes() -> Result<()> {
    let (_temp, root, repo) = non_utf8_repo();
    fs::write(root.join("legacy.txt"), b"x \xa9 y\n")?;
    let status = repo.dirty_status_entries()?;
    let first = dirty_path_fingerprint(&repo, "legacy.txt", &status)?;
    fs::write(root.join("legacy.txt"), b"x \xab y\n")?;
    let second = dirty_path_fingerprint(&repo, "legacy.txt", &status)?;
    assert_ne!(first, second);
    fs::write(root.join("legacy.txt"), b"x \xa9 y\n")?;
    assert_eq!(first, dirty_path_fingerprint(&repo, "legacy.txt", &status)?);
    Ok(())
}

#[tokio::test]
async fn task_delivery_rehearsal_and_clean_target_preserve_non_utf8_patch() -> Result<()> {
    let (_temp, root, repo) = non_utf8_repo();
    let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    let store = ArtifactStore::create(&root, &metadata)?;
    let worktree = repo.create_worktree(metadata.id, "implement")?;
    let delivered = b"delivered \xab\xbb\n";
    fs::write(worktree.join("legacy.txt"), delivered)?;
    let patch = GitRepo::diff_binary(&worktree)?;
    assert!(patch.contains(&0xa9) && patch.contains(&0xab) && patch.contains(&0xbb));
    let patch_rel = store.write_patch_artifacts("implement", &patch)?;
    metadata.steps = vec![crate::artifacts::StepTaskMetadata {
        id: "implement".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::Mutating,
        status: crate::artifacts::StepStatus::Completed,
        attempts: 1,
        worktree: None,
        artifact: None,
        patch: patch_rel,
        pending_question: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        request_usage: Vec::new(),
        eta_threshold_reached: false,
        explanation_usage: Vec::new(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    store.replace_metadata(&metadata)?;
    enqueue_task_commit_with_delivery(
        &root,
        metadata.id,
        crate::artifacts::FINAL_PATCH_SELECTOR,
        Some(TaskDeliveryOptions::current_branch(false)),
    )?;
    let report = QueueExecutor::new(
        root.clone(),
        commit_message_adapters("Deliver non-UTF8", None),
    )
    .drain()
    .await?;
    assert!(report.blocked.is_none(), "{report:?}");
    assert_eq!(fs::read(root.join("legacy.txt"))?, delivered);
    repo.ensure_clean()?;
    Ok(())
}

#[test]
fn dirty_started_replay_recovers_non_utf8_patch_bytes() -> Result<()> {
    let (_temp, root, repo) = non_utf8_repo();
    let metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&root, &metadata)?;
    let patch_path = root.join(".forgra/test-dirty.patch");
    let base_head = repo.head_sha()?;
    fs::write(root.join("legacy.txt"), b"dirty \xa9\xab\n")?;
    let patch = GitRepo::diff_binary_without_index_mutation(&root)?;
    crate::artifacts::write_atomic_bytes(&patch_path, &patch)?;
    let head_ref = crate::git::run_git_at(&root, ["rev-parse", "--symbolic-full-name", "HEAD"])?
        .trim()
        .to_owned();
    let executor = QueueExecutor::new(root.clone(), HarnessAdapterMap::new());
    let mut item = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id: metadata.id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        },
        QueueItemSource::Task {
            task_id: metadata.id,
        },
    );
    item.generated_commit_message = Some(QueueCommitMessage {
        subject: "Recover dirty non-UTF8".to_owned(),
        body: None,
    });
    item.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
        base_head: Some(base_head.clone()),
        attempt_count: 1,
        pooled_worktree_path: None,
        rehearsed_patch_path: Some(patch_path),
        failure_reason: None,
        target_head_ref: Some(head_ref),
        target_replay_started: true,
    });
    executor.store.write_item(&item)?;
    assert!(executor.recover_task_delivery_target_replay(&mut item, &repo, &store, &metadata)?);
    assert_eq!(fs::read(root.join("legacy.txt"))?, b"dirty \xa9\xab\n");
    repo.ensure_clean()?;
    assert_ne!(repo.head_sha()?, base_head);
    Ok(())
}

#[test]
fn committed_started_replay_matches_non_utf8_patch_bytes() -> Result<()> {
    let (_temp, root, repo) = non_utf8_repo();
    let metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&root, &metadata)?;
    let base_head = repo.head_sha()?;
    let head_ref = crate::git::run_git_at(&root, ["rev-parse", "--symbolic-full-name", "HEAD"])?
        .trim()
        .to_owned();
    fs::write(root.join("legacy.txt"), b"committed \xa9\xab\xbb\n")?;
    commit_all(&root, "committed");
    let patch = crate::git::run_git_bytes_at(
        &root,
        ["diff", "--binary", base_head.as_str(), "HEAD", "--"],
    )?;
    assert!(patch.contains(&0xa9) && patch.contains(&0xab) && patch.contains(&0xbb));
    let patch_path = root.join(".forgra/test-committed.patch");
    crate::artifacts::write_atomic_bytes(&patch_path, &patch)?;
    let executor = QueueExecutor::new(root.clone(), HarnessAdapterMap::new());
    let mut item = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id: metadata.id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        },
        QueueItemSource::Task {
            task_id: metadata.id,
        },
    );
    item.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
        base_head: Some(base_head),
        attempt_count: 1,
        pooled_worktree_path: None,
        rehearsed_patch_path: Some(patch_path),
        failure_reason: None,
        target_head_ref: Some(head_ref),
        target_replay_started: true,
    });
    executor.store.write_item(&item)?;
    assert!(executor.recover_task_delivery_target_replay(&mut item, &repo, &store, &metadata)?);
    Ok(())
}
