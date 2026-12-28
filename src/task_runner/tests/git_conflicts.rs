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
