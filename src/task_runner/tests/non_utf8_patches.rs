use super::*;
use crate::artifacts::{write_atomic_bytes, write_json};
use sha2::{Digest, Sha256};

const LATIN1_BASE: &[u8] = b"#!/bin/sh\n# \xa9 \xab\xbb\n";

#[test]
fn refactor_latin1_to_utf8_gradlew_round_trip() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let repo = GitRepo::require(&target)?;
    fs::write(target.join("gradlew"), LATIN1_BASE)?;
    crate::test_support::commit_all(&target, "base");
    let implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())?
            .with_harness_role(HarnessRole::WorkflowImplement);
    let refactor =
        mutating_step::<ImplementationResult>("refactor", HarnessKind::FakeCodex, Vec::new())?
            .with_harness_role(HarnessRole::Refactor);
    let mut metadata = TaskMetadata::new(
        "test",
        target.clone(),
        Some(workflow_input(&target, "test")),
        TaskKind::Workflow,
        1,
    );
    metadata.steps = vec![
        StepTaskMetadata::pending(&implement),
        StepTaskMetadata::pending(&refactor),
    ];
    let store = ArtifactStore::create(&target, &metadata)?;
    let worktree = repo.create_worktree(metadata.id, TASK_WORKTREE_STEP_ID)?;
    metadata.steps[0].status = StepStatus::Running;
    metadata.steps[0].attempts = 1;
    metadata.steps[0].worktree = Some(worktree.clone());
    metadata.record_step_execution_start("implement", 1, OffsetDateTime::now_utc());
    store.write_runtime_metadata_preserving_user_fields(&mut metadata)?;

    let implemented = "#!/bin/sh\n# © « »\n".as_bytes();
    fs::write(worktree.join("gradlew"), implemented)?;
    let accepted = GitRepo::diff_binary_without_index_mutation(&worktree)?;
    assert!(accepted.contains(&0xa9) && accepted.contains(&0xab) && accepted.contains(&0xbb));
    store.write_final_patch(&accepted)?;

    refactor::prepare(&store, &metadata, &worktree)?;
    let dir = store.latest_execution("implement")?.root();
    assert_eq!(fs::read(dir.join("accepted.patch"))?, accepted);
    assert_eq!(
        fs::read_to_string(dir.join("accepted.head"))?,
        repo.head_sha()?
    );

    let refactored = "#!/bin/sh\n# © « » refactored\n".as_bytes();
    fs::write(worktree.join("gradlew"), refactored)?;
    let cumulative = GitRepo::diff_binary_without_index_mutation(&worktree)?;
    let (delta, _) = refactor::capture(&store, &metadata, &worktree, &cumulative)?;
    assert_eq!(
        delta,
        GitRepo::refactor_delta(&worktree, &dir.join("accepted.patch"))?
    );
    assert_eq!(fs::read(dir.join("refactor-current.patch"))?, cumulative);
    let cumulative_artifact = store
        .latest_execution("refactor")?
        .root()
        .join("cumulative.patch");
    assert_eq!(fs::read(cumulative_artifact)?, cumulative);
    assert!(cumulative.contains(&0xa9));

    let frozen = "#!/bin/sh\n# © « » frozen\n".as_bytes();
    fs::write(worktree.join("gradlew"), frozen)?;
    refactor::freeze_failure(&store, &metadata)?;
    let frozen_patch = GitRepo::diff_binary_without_index_mutation(&worktree)?;
    assert_eq!(fs::read(dir.join("refactor-current.patch"))?, frozen_patch);

    let mut metadata = store.read_metadata()?;
    metadata.steps[0].worktree = Some(worktree.clone());
    refactor::restore(&target, &store, &mut metadata)?;
    assert_eq!(fs::read(worktree.join("gradlew"))?, implemented);
    assert_eq!(fs::read(store.final_patch_path())?, accepted);
    Ok(())
}

#[test]
fn read_only_guard_and_durable_task_patch_restore_keep_non_utf8_bytes() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let repo = GitRepo::require(&target)?;
    fs::write(target.join("legacy.txt"), LATIN1_BASE)?;
    crate::test_support::commit_all(&target, "base");
    let changed = b"changed \xa9 \xab \xbb\n";
    fs::write(target.join("legacy.txt"), changed)?;
    let guard = ReadOnlyWorktreeGuard::capture(&target)?;
    fs::write(target.join("legacy.txt"), b"dirty\n")?;
    guard.restore_baseline()?;
    assert_eq!(fs::read(target.join("legacy.txt"))?, changed);

    let implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())?;
    let mut metadata = TaskMetadata::new(
        "test",
        target.clone(),
        Some(workflow_input(&target, "test")),
        TaskKind::Workflow,
        1,
    );
    metadata.steps = vec![StepTaskMetadata::pending(&implement)];
    let store = ArtifactStore::create(&target, &metadata)?;
    let worktree = repo.create_worktree(metadata.id, TASK_WORKTREE_STEP_ID)?;
    let durable = b"durable \xa9 \xab \xbb\n";
    fs::write(worktree.join("legacy.txt"), durable)?;
    let patch = GitRepo::diff_binary_without_index_mutation(&worktree)?;
    assert!(patch.contains(&0xa9) && patch.contains(&0xab) && patch.contains(&0xbb));
    store.write_final_patch(&patch)?;
    let graph = WorkflowGraph::new(vec![implement])?;
    let head = GitRepo::head_sha_at(&worktree)?;
    GitRepo::reset_worktree_to(&worktree, &head)?;
    let options = GraphExecutionOptions {
        storage_base: store.storage_base()?,
        fix_only: false,
        catalog_root: target.clone(),
        retry_step: None,
        recover_original_patch_step: None,
        run_options: TaskOptions::default(),
        harness_config: ForgraConfig::default(),
        model_catalog: HarnessCatalog::default(),
        worktrees: WorktreeConfig::default(),
        project_environment: ProjectCommandEnvironment::default(),
        codex_process_owner: None,
        label_definitions: Vec::new(),
    };
    restore_durable_task_patch(&store, &metadata, &graph, &worktree, &worktree, &options)?;
    assert_eq!(fs::read(worktree.join("legacy.txt"))?, durable);
    Ok(())
}

#[test]
fn pending_patch_conflict_persists_verifies_resumes_and_cleans_non_utf8_bytes() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let repo = GitRepo::require(&target)?;
    fs::write(target.join("legacy.txt"), b"base \xa9\n")?;
    crate::test_support::commit_all(&target, "base");
    let base = repo.head_sha()?;
    fs::write(target.join("legacy.txt"), b"branch \xab\n")?;
    let patch = crate::git::run_git_bytes_at(&target, ["diff", "--binary", base.as_str(), "--"])?;
    assert!(patch.contains(&0xa9) && patch.contains(&0xab));
    GitRepo::reset_worktree_to(&target, &base)?;
    fs::write(target.join("legacy.txt"), b"target \xbb\n")?;
    crate::test_support::commit_all(&target, "target");
    let target_head = repo.head_sha()?;
    let worktree = repo.create_worktree(Uuid::new_v4(), "replay")?;

    let step =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())?;
    let mut metadata = TaskMetadata::new(
        "test",
        target.clone(),
        Some(workflow_input(&target, "test")),
        TaskKind::Workflow,
        1,
    );
    metadata.steps = vec![StepTaskMetadata::pending(&step)];
    let store = ArtifactStore::create(&target, &metadata)?;
    metadata.record_step_execution_start("implement", 1, OffsetDateTime::now_utc());
    store.write_runtime_metadata_preserving_user_fields(&mut metadata)?;
    let mut replay = PatchReplay::load(&store, &metadata, &step, &worktree)?;
    let touched = GitRepo::patch_touched_paths_from_bytes(&patch);
    let (_apply, conflicts) = replay.apply(
        &worktree,
        &target_head,
        ReplayPatch::Bytes(&patch),
        &touched,
    )?;
    assert_eq!(conflicts, vec!["legacy.txt".to_owned()]);
    let phase_file = replay.phase_file.clone();
    let dir = phase_file.parent().unwrap();
    let patch_file = dir.join(PENDING_CONFLICT_PATCH);
    assert_eq!(fs::read(&patch_file)?, patch);
    let saved: PendingPatchConflict = read_json(&phase_file)?;
    assert_eq!(
        saved.original_patch_sha256.as_deref(),
        Some(crate::hashing::sha256_hex(&patch).as_str())
    );
    assert_eq!(saved.read_original_patch(&phase_file)?, Some(patch.clone()));
    fs::write(&patch_file, b"tampered \xff")?;
    assert!(
        saved
            .read_original_patch(&phase_file)
            .unwrap_err()
            .to_string()
            .contains("Pending conflict patch changed")
    );
    fs::write(&patch_file, &patch)?;

    let mut loaded = PatchReplay::load(&store, &metadata, &step, &worktree)?;
    let pending = loaded.pending.as_ref().context("pending conflict")?;
    assert_eq!(
        pending.read_original_patch(&loaded.phase_file)?,
        Some(patch.clone())
    );
    let (_apply, conflicts) = loaded.apply(
        &worktree,
        &target_head,
        ReplayPatch::Bytes(b"ignored"),
        &touched,
    )?;
    assert_eq!(conflicts, vec!["legacy.txt".to_owned()]);
    remove_pending_conflict_files(dir)?;
    assert!(!phase_file.exists());
    assert!(!patch_file.exists());
    Ok(())
}

#[test]
fn mark_step_running_carries_pending_conflict_patch_bytes_into_retry_evidence() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let repo = GitRepo::require(&target)?;
    let step =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())?
            .with_harness_role(HarnessRole::WorkflowImplement);
    let mut metadata = TaskMetadata::new(
        "test",
        target.clone(),
        Some(workflow_input(&target, "test")),
        TaskKind::Workflow,
        1,
    );
    metadata.steps = vec![StepTaskMetadata::pending(&step)];
    metadata.steps[0].status = StepStatus::Running;
    metadata.steps[0].attempts = 1;
    let store = ArtifactStore::create(&target, &metadata)?;
    metadata.record_step_execution_start("implement", 1, OffsetDateTime::now_utc());
    store.write_runtime_metadata_preserving_user_fields(&mut metadata)?;
    let previous = store.latest_execution("implement")?.root();
    fs::create_dir_all(&previous)?;
    let patch = b"diff --git a/legacy b/legacy\n-\xa9\n+\xab\n";
    write_atomic_bytes(previous.join(PENDING_CONFLICT_PATCH), patch)?;
    let head = repo.head_sha()?;
    write_json(
        previous.join(PENDING_CONFLICT),
        &PendingPatchConflict {
            worktree: target.clone(),
            target_head: head,
            conflicts: vec!["legacy".to_owned()],
            apply: crate::git::GitCommandOutput {
                status_code: Some(1),
                stdout: String::new(),
                stderr: "conflict".to_owned(),
                success: false,
            },
            original_patch_sha256: Some(crate::hashing::sha256_hex(patch)),
        },
    )?;
    mark_step_running(&store, &mut metadata, &step, &target, None)?;
    let latest = store.latest_execution("implement")?.root();
    assert_eq!(fs::read(latest.join(RETRY_PREFLIGHT_PATCH))?, patch);
    Ok(())
}

#[test]
fn conflict_scope_round_trips_scope_input_and_approves_resolution() -> Result<()> {
    let ConflictScopeFixture {
        _temp,
        target,
        store,
        metadata,
        step,
        original,
        conflict_seq,
        head,
    } = conflict_scope_fixture()?;
    let mut metadata = metadata;
    assert!(conflict_scope::propose(
        &store,
        &mut metadata,
        &step,
        &target,
        conflict_scope::Phase::Refresh,
        &head,
        &original,
        &["allowed.txt".to_owned()],
        "resolved extra change",
        conflict_seq,
    )?);
    let dir = store.root().join(
        &store
            .read_metadata()?
            .execution(conflict_seq)
            .context("conflict execution")?
            .execution_dir,
    );
    assert_eq!(fs::read(dir.join("scope-input.patch"))?, original);
    let mut metadata = store.read_metadata()?;
    let pending_dir = store.latest_execution("implement")?.root();
    fs::create_dir_all(&pending_dir)?;
    write_atomic_bytes(pending_dir.join(PENDING_CONFLICT_PATCH), b"pending \xa9")?;
    write_json(
        pending_dir.join(PENDING_CONFLICT),
        &PendingPatchConflict {
            worktree: target.clone(),
            target_head: head.clone(),
            conflicts: vec!["allowed.txt".to_owned()],
            apply: crate::git::GitCommandOutput {
                status_code: Some(1),
                stdout: String::new(),
                stderr: "conflict".to_owned(),
                success: false,
            },
            original_patch_sha256: Some(crate::hashing::sha256_hex(b"pending \xa9")),
        },
    )?;

    conflict_scope::decide(&store, &mut metadata, &step, None)?;
    assert!(!pending_dir.join(PENDING_CONFLICT).exists());
    assert!(!pending_dir.join(PENDING_CONFLICT_PATCH).exists());
    assert_eq!(
        metadata
            .step("implement")
            .context("step")?
            .retry_state
            .conflict_review
            .context("review")?
            .decision,
        crate::artifacts::ConflictReviewDecision::Approved
    );
    let repo = GitRepo::require(&target)?;
    let continuation = conflict_scope::continuation(
        &store,
        &mut metadata,
        &step,
        &target,
        &repo,
        conflict_scope::Phase::Refresh,
    )?;
    assert!(matches!(
        continuation,
        conflict_scope::Continuation::Approved
    ));
    Ok(())
}

#[test]
fn conflict_scope_retry_replays_raw_scope_input() -> Result<()> {
    let ConflictScopeFixture {
        _temp,
        target,
        store,
        metadata,
        step,
        original,
        conflict_seq,
        head,
    } = conflict_scope_fixture()?;
    let mut metadata = metadata;
    assert!(conflict_scope::propose(
        &store,
        &mut metadata,
        &step,
        &target,
        conflict_scope::Phase::Refresh,
        &head,
        &original,
        &["allowed.txt".to_owned()],
        "resolved extra change",
        conflict_seq,
    )?);
    let mut metadata = store.read_metadata()?;
    conflict_scope::decide(&store, &mut metadata, &step, Some("try again"))?;
    let review = metadata
        .step("implement")
        .context("step")?
        .retry_state
        .conflict_review
        .context("review")?;
    assert_eq!(
        review.decision,
        crate::artifacts::ConflictReviewDecision::Retry
    );
    let expected: [u8; 32] = Sha256::digest(&original).into();
    assert_eq!(review.original_sha256, Some(expected));
    let dir = store.root().join(
        &store
            .read_metadata()?
            .execution(conflict_seq)
            .context("conflict execution")?
            .execution_dir,
    );
    assert_eq!(
        fs::read_to_string(dir.join("scope-retry.txt"))?,
        "try again"
    );
    let repo = GitRepo::require(&target)?;
    let continuation = conflict_scope::continuation(
        &store,
        &mut metadata,
        &step,
        &target,
        &repo,
        conflict_scope::Phase::Refresh,
    )?;
    let conflict_scope::Continuation::Replay(replayed) = continuation else {
        panic!("expected retry replay");
    };
    assert_eq!(replayed, original);
    Ok(())
}

struct ConflictScopeFixture {
    _temp: crate::test_support::TestTempDir,
    target: Utf8PathBuf,
    store: ArtifactStore,
    metadata: TaskMetadata,
    step: Step,
    original: Vec<u8>,
    conflict_seq: u32,
    head: String,
}

fn conflict_scope_fixture() -> Result<ConflictScopeFixture> {
    let (_temp, target) = temp_git_repo();
    let repo = GitRepo::require(&target)?;
    repo.ensure_forgra_excluded()?;
    fs::write(target.join("allowed.txt"), "old\n")?;
    fs::write(target.join("extra.txt"), "old\n")?;
    crate::test_support::commit_all(&target, "base");
    let step =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())?;
    let mut metadata = TaskMetadata::new(
        "test",
        target.clone(),
        Some(workflow_input(&target, "test")),
        TaskKind::Workflow,
        1,
    );
    metadata.steps = vec![StepTaskMetadata::pending(&step)];
    let store = ArtifactStore::create(&target, &metadata)?;
    let now = OffsetDateTime::now_utc();
    metadata.update_step("implement", |step| {
        step.status = StepStatus::Running;
        step.attempts = 1;
        step.started_at = Some(now);
    })?;
    metadata.record_step_execution_start("implement", 1, now);
    let conflict_seq = metadata.record_artifact_execution_start(
        "implement_conflict_resolution",
        1,
        Some(HarnessRole::ConflictResolution),
        Some("implement-conflict-resolution".to_owned()),
        Vec::new(),
        now,
    );
    metadata.step_executions.last_mut().unwrap().completed_at = Some(now);
    store.write_runtime_metadata_preserving_user_fields(&mut metadata)?;
    let head = repo.head_sha()?;
    fs::write(target.join("allowed.txt"), "new\n")?;
    fs::write(target.join("extra.txt"), "extra changed\n")?;
    let original = b"diff --git a/allowed.txt b/allowed.txt\n--- a/allowed.txt\n+++ b/allowed.txt\n@@ -1 +1 @@\n-\xff \xa9\n+\xfe \xab\n".to_vec();
    Ok(ConflictScopeFixture {
        _temp,
        target,
        store,
        metadata,
        step,
        original,
        conflict_seq,
        head,
    })
}

#[test]
fn blocked_worktree_chat_patch_save_and_release_keeps_non_utf8_bytes() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let repo = GitRepo::require(&target)?;
    let step =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())?
            .with_harness_role(HarnessRole::WorkflowImplement);
    let mut metadata = TaskMetadata::new(
        "test",
        target.clone(),
        Some(workflow_input(&target, "test")),
        TaskKind::Workflow,
        1,
    );
    metadata.steps = vec![StepTaskMetadata::pending(&step)];
    metadata.steps[0].status = StepStatus::Running;
    metadata.steps[0].attempts = 1;
    metadata.steps[0].harness = Some(HarnessKind::FakeCodex);
    let store = ArtifactStore::create(&target, &metadata)?;
    let worktree = repo.create_worktree(metadata.id, TASK_WORKTREE_STEP_ID)?;
    metadata.steps[0].worktree = Some(worktree.clone());
    metadata.record_step_execution_start("implement", 1, OffsetDateTime::now_utc());
    store.write_runtime_metadata_preserving_user_fields(&mut metadata)?;
    let execution_dir = store.latest_execution("implement")?.root();
    fs::create_dir_all(&execution_dir)?;
    write_atomic_bytes(execution_dir.join(PENDING_CONFLICT_PATCH), b"pending \xa9")?;
    write_json(
        execution_dir.join(PENDING_CONFLICT),
        &PendingPatchConflict {
            worktree: worktree.clone(),
            target_head: repo.head_sha()?,
            conflicts: Vec::new(),
            apply: crate::git::GitCommandOutput {
                status_code: Some(0),
                stdout: String::new(),
                stderr: String::new(),
                success: true,
            },
            original_patch_sha256: None,
        },
    )?;
    let base = repo.head_sha()?;
    let chat_patch = b"diff --git a/chat b/chat\n+chat \xa9\xab\xbb\n";
    blocked_worktree::save_snapshot(
        &store,
        &mut metadata,
        &repo,
        None,
        Some((base.as_str(), chat_patch)),
    )?;
    let saved = metadata.worktree_recovery.clone().context("recovery")?;
    let directory = saved.folder.parent().context("snapshot directory")?;
    assert_eq!(fs::read(directory.join("chat.patch"))?, chat_patch);
    blocked_worktree::finish_release(&store, &mut metadata, &repo)?;
    assert_eq!(fs::read(store.final_patch_path())?, chat_patch);
    assert!(!execution_dir.join(PENDING_CONFLICT).exists());
    assert!(!execution_dir.join(PENDING_CONFLICT_PATCH).exists());
    Ok(())
}

#[test]
fn prompt_rendering_redacts_and_bounds_non_utf8_final_patch() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let metadata = TaskMetadata::new(
        "test",
        target.clone(),
        Some(workflow_input(&target, "test")),
        TaskKind::Workflow,
        1,
    );
    let store = ArtifactStore::create(&target, &metadata)?;
    let mut patch = b"diff --git a/legacy b/legacy\n--- a/legacy\n+++ b/legacy\n@@ -1 +1 @@\n-old \xa9\n+new \xab TOKEN=secret-value\n".to_vec();
    patch.extend(std::iter::repeat_n(b'a', 70_000));
    patch.push(0xa9);
    store.write_final_patch(&patch)?;
    let tests = Step::tool::<RunTestsResult>(
        "tests",
        ToolSpec::RunTests { commands: vec![] },
        Vec::new(),
        StepMode::ReadOnly,
    )?;
    let git = Step::git_tool(
        "git",
        "tests",
        Vec::new(),
        "workflow.plan_implement_review.git",
        vec!["tests".to_owned()],
        TEST_STEP_TIMEOUT,
    )?;
    let graph = WorkflowGraph::new(vec![tests, git.clone()])?;
    let prompt = catalog_step_prompt(&git, &graph, &store, false)?;
    assert!(prompt.contains('\u{FFFD}'), "lossy rendering missing");
    assert!(!prompt.contains("secret-value"));
    assert!(prompt.contains("TOKEN=[REDACTED]"));
    assert!(prompt.contains("... <truncated>"));

    let patch_value =
        optional_task_patch_prompt_value(&store)?.context("task patch prompt value")?;
    let expected = String::from_utf8_lossy(&patch).into_owned();
    assert_eq!(patch_value, expected);
    assert!(patch_value.contains('\u{FFFD}'));
    Ok(())
}
