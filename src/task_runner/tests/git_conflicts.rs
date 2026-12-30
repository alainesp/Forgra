use super::*;

#[test]
fn blocked_git_conflict_recovery_accepts_existing_resume_path() {
    let (_temp, target) = temp_git_repo();
    let store = create_blocked_git_conflict_checkpoint(&target);
    fs::remove_file(latest_step_execution_file(
        &store,
        "git",
        GIT_CONFLICT_RESULT_FILE,
    ))
    .unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata
        .update_step("git", |step| {
            step.auxiliary_artifacts
                .push(crate::artifacts::StepAuxiliaryArtifact {
                    label: "conflict_resolution_output.json".to_owned(),
                    path: "artifacts/git-conflict_resolution_output.json".to_owned(),
                    kind: StepAuxiliaryArtifactKind::Output,
                });
        })
        .unwrap();
    store.replace_metadata(&metadata).unwrap();

    let outcome = accept_plan_approval(&target, store.task_id(), "git").unwrap();
    let metadata = store.read_metadata().unwrap();

    assert_eq!(outcome.status, TaskStatus::Stopped);
    assert_eq!(metadata.step("git").unwrap().status, StepStatus::Blocked);
    assert!(!latest_step_execution_file(&store, "git", GIT_CONFLICT_CONTINUATION_FILE).exists());
}

#[test]
fn git_conflict_recovery_recognizes_canonical_and_legacy_resolver_artifacts() {
    let prepare = |target: &Utf8Path| {
        let store = create_blocked_git_conflict_checkpoint(target);
        let mut metadata = store.read_metadata().unwrap();
        let graph = metadata.graph.clone().unwrap();
        metadata
            .update_step("git", |step| {
                step.error = Some("resolver stopped before completion".to_owned());
                step.auxiliary_artifacts.clear();
            })
            .unwrap();
        (store, metadata, graph)
    };
    for canonical in [false, true] {
        let (_temp, target) = temp_git_repo();
        let (store, mut metadata, graph) = prepare(&target);
        if canonical {
            let (_, _, sequence) =
                begin_conflict_resolution_execution(&store, &mut metadata, "git").unwrap();
            record_conflict_resolution_output_artifact(
                &store,
                &mut metadata,
                "git",
                sequence,
                &json!({"resolved": false}),
            )
            .unwrap();
        } else {
            metadata
                .ensure_step_auxiliary_artifact(
                    "git",
                    "conflict_resolution_output.json",
                    "artifacts/git-conflict_resolution_output.json",
                    StepAuxiliaryArtifactKind::Output,
                )
                .unwrap();
        }
        store
            .write_runtime_metadata_preserving_user_fields(&mut metadata)
            .unwrap();
        assert_eq!(
            git_conflict_recovery_step(&store, &metadata, &graph).as_deref(),
            Some("git"),
            "canonical={canonical}"
        );
    }

    let (_temp, target) = temp_git_repo();
    let (store, mut metadata, graph) = prepare(&target);
    let parent = store.latest_execution("git").unwrap();
    for (file_name, kind) in [
        (
            CONFLICT_RESOLUTION_PROMPT_FILE,
            StepAuxiliaryArtifactKind::Prompt,
        ),
        (
            CONFLICT_RESOLUTION_OUTPUT_FILE,
            StepAuxiliaryArtifactKind::Output,
        ),
    ] {
        metadata
            .ensure_step_auxiliary_artifact(
                "git",
                file_name,
                format!("{}/{file_name}", parent.record().execution_dir),
                kind,
            )
            .unwrap();
    }
    store
        .write_runtime_metadata_preserving_user_fields(&mut metadata)
        .unwrap();
    assert_eq!(git_conflict_recovery_step(&store, &metadata, &graph), None);
}

#[test]
fn git_conflict_recovery_rejects_unrelated_and_noncanonical_resolver_artifacts() {
    let prepare = |target: &Utf8Path| {
        let store = create_blocked_git_conflict_checkpoint(target);
        let mut metadata = store.read_metadata().unwrap();
        let graph = metadata.graph.clone().unwrap();
        metadata
            .update_step("git", |step| {
                step.error = Some("resolver stopped before completion".to_owned());
                step.auxiliary_artifacts.clear();
            })
            .unwrap();
        (store, metadata, graph)
    };

    let (_temp, target) = temp_git_repo();
    let (store, mut metadata, graph) = prepare(&target);
    let (_, _, sequence) =
        begin_conflict_resolution_execution(&store, &mut metadata, "other").unwrap();
    record_conflict_resolution_output_artifact(
        &store,
        &mut metadata,
        "git",
        sequence,
        &json!({"resolved": false}),
    )
    .unwrap();
    assert_eq!(git_conflict_recovery_step(&store, &metadata, &graph), None);

    let (_temp, target) = temp_git_repo();
    let (store, mut metadata, graph) = prepare(&target);
    let (_, _, sequence) =
        begin_conflict_resolution_execution(&store, &mut metadata, "git").unwrap();
    let execution_dir = metadata.execution(sequence).unwrap().execution_dir.clone();
    metadata
        .ensure_step_auxiliary_artifact(
            "git",
            CONFLICT_RESOLUTION_OUTPUT_FILE,
            format!("{execution_dir}/nested/{CONFLICT_RESOLUTION_OUTPUT_FILE}"),
            StepAuxiliaryArtifactKind::Output,
        )
        .unwrap();
    store
        .write_runtime_metadata_preserving_user_fields(&mut metadata)
        .unwrap();
    assert_eq!(git_conflict_recovery_step(&store, &metadata, &graph), None);

    metadata
        .ensure_step_auxiliary_artifact(
            "git",
            CONFLICT_RESOLUTION_OUTPUT_FILE,
            format!("{execution_dir}/{CONFLICT_RESOLUTION_OUTPUT_FILE}"),
            StepAuxiliaryArtifactKind::Output,
        )
        .unwrap();
    store
        .write_runtime_metadata_preserving_user_fields(&mut metadata)
        .unwrap();
    assert_eq!(
        git_conflict_recovery_step(&store, &metadata, &graph).as_deref(),
        Some("git")
    );
}

#[test]
fn git_conflict_resolution_checkpoint_records_empty_stats_for_clean_worktree() {
    let (_temp, target) = temp_git_repo();
    GitRepo::require(&target)
        .unwrap()
        .ensure_forgra_excluded()
        .unwrap();
    let checkpoint = record_conflict_checkpoint_for_test(&target);
    assert_eq!(checkpoint.status_porcelain, "");
    assert_eq!(checkpoint.file_line_stats, Some(Vec::new()));
}

#[test]
fn git_conflict_resolution_checkpoint_records_none_when_stats_collection_fails() {
    let (_temp, target) = temp_git_repo();
    GitRepo::require(&target)
        .unwrap()
        .ensure_forgra_excluded()
        .unwrap();
    let store = create_blocked_git_conflict_checkpoint(&target);
    let mut metadata = store.read_metadata().unwrap();
    let step = metadata
        .graph
        .as_ref()
        .unwrap()
        .step("git")
        .unwrap()
        .clone();
    record_git_conflict_resolution_checkpoint_with_collector(
        &store,
        &mut metadata,
        &step,
        &target,
        &ConflictResolutionResult {
            resolved: true,
            summary: "resolved README".to_owned(),
            remaining_paths: Vec::new(),
            blocker: None,
        },
        &["README.md".to_owned()],
        |_, _| Err(anyhow!("stats collection failed")),
    )
    .unwrap();
    let checkpoint: GitConflictResolutionCheckpoint = read_json(latest_step_execution_file(
        &store,
        "git",
        GIT_CONFLICT_RESULT_FILE,
    ))
    .unwrap();
    assert_eq!(checkpoint.summary, "resolved README");
    assert_eq!(checkpoint.file_line_stats, None);
}

#[test]
fn git_conflict_recovery_and_checkpoint_do_not_bleed_across_rework_or_completed_git() {
    let (_temp, target) = temp_git_repo();
    let store = create_blocked_git_conflict_checkpoint(&target);
    let mut metadata = store.read_metadata().unwrap();
    let graph = metadata.graph.clone().unwrap();
    let git_step_def = graph.step("git").unwrap().clone();

    // Round 1 produced original.patch, conflict_resolution_result.json, a
    // canonical resolver artifact, and a legacy undated artifact.
    let (_, _, resolver_seq) =
        begin_conflict_resolution_execution(&store, &mut metadata, "git").unwrap();
    record_conflict_resolution_output_artifact(
        &store,
        &mut metadata,
        "git",
        resolver_seq,
        &json!({"resolved": true}),
    )
    .unwrap();
    metadata
        .ensure_step_auxiliary_artifact(
            "git",
            "conflict_resolution_output.json",
            "artifacts/git-conflict_resolution_output.json",
            StepAuxiliaryArtifactKind::Output,
        )
        .unwrap();
    store
        .write_runtime_metadata_preserving_user_fields(&mut metadata)
        .unwrap();

    // Rework round 2 runs `rework-1`, then `git` blocks on capture failure
    // before writing a round-2 original.patch or conflict_resolution_result.json.
    let now = OffsetDateTime::now_utc();
    let mut rework_step = StepTaskMetadata::pending(graph.step("tests").unwrap());
    rework_step.id = "rework-1".to_owned();
    rework_step.mode = StepMode::Mutating;
    rework_step.status = StepStatus::Completed;
    rework_step.attempts = 1;
    rework_step.retry_state.rework = Some(crate::artifacts::ReworkOrigin {
        trigger: crate::artifacts::ReworkTrigger::Tests,
        execution: 1,
    });
    metadata.steps.push(rework_step);
    assert_eq!(metadata.active_implementation(), "rework-1");
    metadata.record_step_execution_start("rework-1", 1, now);
    metadata
        .update_step("git", |step| {
            step.attempts += 1;
            step.status = StepStatus::Blocked;
            step.error = Some("patch capture failed".to_owned());
        })
        .unwrap();
    let round2_git_attempt = metadata.step("git").unwrap().attempts;
    metadata.record_step_execution_start("git", round2_git_attempt, now);
    store
        .write_runtime_metadata_preserving_user_fields(&mut metadata)
        .unwrap();

    let git_meta = metadata.step("git").unwrap();
    assert!(!git_step_original_patch_path_for_metadata(&store, git_meta).exists());
    assert!(!git_conflict_resolution_result_path(&store, "git").exists());
    assert!(!git_step_has_conflict_recovery_evidence(
        &metadata, git_meta
    ));
    assert_eq!(git_conflict_recovery_step(&store, &metadata, &graph), None);
    assert!(matches!(
        blocked_checkpoint_step(&store, &metadata, &graph, &git_step_def).unwrap(),
        Some(WaitingCheckpointStep::Failure { .. })
    ));

    // Same-round completed Git execution followed by a later Git failure
    // before writing original.patch must also stay isolated.
    let (_temp2, target2) = temp_git_repo();
    let store2 = create_blocked_git_conflict_checkpoint(&target2);
    let mut meta2 = store2.read_metadata().unwrap();
    let graph2 = meta2.graph.clone().unwrap();
    let git_def2 = graph2.step("git").unwrap().clone();
    let round1_git_seq = meta2.latest_step_execution("git").unwrap().sequence;
    let _ = begin_conflict_resolution_execution(&store2, &mut meta2, "git").unwrap();
    meta2
        .step_executions
        .iter_mut()
        .find(|execution| execution.sequence == round1_git_seq)
        .unwrap()
        .outcome = Some(StepStatus::Completed);
    meta2
        .update_step("git", |step| {
            step.attempts += 1;
            step.status = StepStatus::Blocked;
            step.error = Some("commit message generation failed".to_owned());
        })
        .unwrap();
    let retry_attempt = meta2.step("git").unwrap().attempts;
    meta2.record_step_execution_start("git", retry_attempt, now);
    store2
        .write_runtime_metadata_preserving_user_fields(&mut meta2)
        .unwrap();

    let git_meta2 = meta2.step("git").unwrap();
    assert!(!git_step_original_patch_path_for_metadata(&store2, git_meta2).exists());
    assert!(!git_conflict_resolution_result_path(&store2, "git").exists());
    assert!(!git_step_has_conflict_recovery_evidence(&meta2, git_meta2));
    assert_eq!(git_conflict_recovery_step(&store2, &meta2, &graph2), None);
    assert!(matches!(
        blocked_checkpoint_step(&store2, &meta2, &graph2, &git_def2).unwrap(),
        Some(WaitingCheckpointStep::Failure { .. })
    ));
}
