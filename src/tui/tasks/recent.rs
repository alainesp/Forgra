use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct RecentTaskMetadataSignature {
    pub(in crate::tui) len: u64,
    pub(in crate::tui) modified: Option<SystemTime>,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct RecentTaskCacheEntry {
    pub(in crate::tui) signature: RecentTaskMetadataSignature,
    pub(in crate::tui) task: RecentTask,
}

#[derive(Debug, Default, Clone)]
pub(in crate::tui) struct RecentTaskCache {
    pub(in crate::tui) entries: BTreeMap<Utf8PathBuf, RecentTaskCacheEntry>,
    pub(in crate::tui) target_quota_models:
        BTreeMap<Uuid, Vec<crate::tui::harness_limits::StepQuota>>,
}

#[cfg(test)]
pub(in crate::tui) fn load_recent_tasks(base: &Utf8Path) -> Result<Vec<RecentTask>> {
    let mut cache = RecentTaskCache::default();
    load_recent_tasks_cached(base, &mut cache)
}

pub(in crate::tui) fn scan_startup_tasks_for_restore(
    base: &Utf8Path,
    tabs: &[WorkspaceTabState],
) -> Result<(Vec<RecentTask>, RecentTaskCache)> {
    let mut restored_ask = std::collections::HashMap::<Uuid, Vec<u32>>::new();
    for tab in tabs {
        if let WorkspaceTabKindState::Ask {
            task_id, sequence, ..
        } = tab.kind
        {
            restored_ask.entry(task_id).or_default().push(sequence);
        }
    }
    if restored_ask.is_empty() {
        let mut cache = RecentTaskCache::default();
        let tasks = load_recent_tasks_cached(base, &mut cache)?;
        return Ok((tasks, cache));
    }

    let tasks_dir = tasks_root(base);
    let mut cache = RecentTaskCache::default();
    if !tasks_dir.exists() {
        return Ok((Vec::new(), cache));
    }
    let has_unfinished_transcript = |task: &TaskMetadata| {
        task.step_executions
            .iter()
            .flat_map(|e| &e.transcripts)
            .any(|t| t.status == crate::artifacts::TranscriptStatus::Running)
    };
    let mut tasks = Vec::new();
    let mut skipped = Vec::new();
    for entry in fs::read_dir(&tasks_dir).with_context(|| format!("reading {tasks_dir}"))? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let task_dir = utf8_path_buf(entry.path(), "task path")?;
        let metadata_path = task_metadata_path(&task_dir);
        if !metadata_path.exists() {
            continue;
        }
        // A restored Ask with no other recovery work is validated by the history worker.
        if let Some(id) = task_dir
            .file_name()
            .and_then(|name| Uuid::parse_str(name).ok())
            && let Some(sequences) = restored_ask.get(&id)
            && let Ok(preview) = ArtifactStore::preview_task(base, id)
            && let Ok(metadata) = preview.read_metadata()
            && metadata.is_user_ask()
            && crate::diagnostic::origin(&metadata).is_none()
            && metadata.status != TaskStatus::Running
            && !has_unfinished_transcript(&metadata)
            && ask_executions(&metadata).all(|key| sequences.contains(&key.sequence))
        {
            tasks.push(RecentTask { metadata, task_dir });
            continue;
        }
        if let Some(task) =
            load_recent_task_at_path_cached(task_dir, metadata_path.clone(), &mut cache)?
        {
            tasks.push(task);
        } else {
            skipped.push(metadata_path);
        }
    }
    if !skipped.is_empty() {
        tracing::warn!("skipped {} task records: {skipped:?}", skipped.len());
    }
    tasks.sort_by_key(|run| std::cmp::Reverse(run.metadata.updated_at));
    Ok((tasks, cache))
}

pub(in crate::tui) fn update_scanned_task_metadata(
    task: &mut RecentTask,
    metadata: TaskMetadata,
    cache: &mut RecentTaskCache,
) {
    task.metadata = metadata;
    let metadata_path = task_metadata_path(&task.task_dir);
    if let Ok(signature) = recent_task_metadata_signature(&metadata_path) {
        cache.entries.insert(
            metadata_path,
            RecentTaskCacheEntry {
                signature,
                task: task.clone(),
            },
        );
    }
}

pub(in crate::tui) fn load_recent_tasks_cached(
    base: &Utf8Path,
    cache: &mut RecentTaskCache,
) -> Result<Vec<RecentTask>> {
    let tasks_dir = tasks_root(base);
    if !tasks_dir.exists() {
        cache.entries.clear();
        return Ok(Vec::new());
    }

    let mut tasks = Vec::new();
    let mut skipped = Vec::new();
    let mut seen_metadata_paths = BTreeSet::new();
    for entry in fs::read_dir(&tasks_dir).with_context(|| format!("reading {tasks_dir}"))? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let task_dir = utf8_path_buf(entry.path(), "task path")?;
        let metadata_path = task_metadata_path(&task_dir);
        if !metadata_path.exists() {
            cache.entries.remove(&metadata_path);
            continue;
        }
        seen_metadata_paths.insert(metadata_path.clone());
        if let Some(task) = load_recent_task_at_path_cached(task_dir, metadata_path.clone(), cache)?
        {
            tasks.push(task);
        } else {
            skipped.push(metadata_path);
        }
    }
    if !skipped.is_empty() {
        tracing::warn!("skipped {} task records: {skipped:?}", skipped.len());
    }
    cache
        .entries
        .retain(|metadata_path, _| seen_metadata_paths.contains(metadata_path));
    tasks.sort_by_key(|run| std::cmp::Reverse(run.metadata.updated_at));
    Ok(tasks)
}

fn load_recent_task_at_path_cached(
    task_dir: Utf8PathBuf,
    metadata_path: Utf8PathBuf,
    cache: &mut RecentTaskCache,
) -> Result<Option<RecentTask>> {
    let signature = recent_task_metadata_signature(&metadata_path)?;
    if let Some(entry) = cache.entries.get(&metadata_path)
        && entry.signature == signature
    {
        return Ok(Some(entry.task.clone()));
    }

    let Some(metadata) =
        read_execution_task_metadata_or_quarantine(&metadata_path, "task metadata")
    else {
        cache.entries.remove(&metadata_path);
        return Ok(None);
    };
    let task = RecentTask { metadata, task_dir };
    cache.entries.insert(
        metadata_path,
        RecentTaskCacheEntry {
            signature,
            task: task.clone(),
        },
    );
    Ok(Some(task))
}

fn recent_task_metadata_signature(path: &Utf8Path) -> Result<RecentTaskMetadataSignature> {
    let metadata = fs::metadata(path).with_context(|| format!("reading metadata for {path}"))?;
    Ok(RecentTaskMetadataSignature {
        len: metadata.len(),
        modified: metadata.modified().ok(),
    })
}

#[cfg(test)]
pub(in crate::tui) fn recover_running_tasks_on_startup(base: &Utf8Path) -> Result<usize> {
    recover_startup_tasks(base, &mut Vec::new(), &[])
}

#[cfg(test)]
pub(in crate::tui) fn recover_startup_tasks(
    base: &Utf8Path,
    finishes: &mut Vec<crate::tui::app::PendingFinish>,
    tabs: &[WorkspaceTabState],
) -> Result<usize> {
    let (mut tasks, mut cache) = scan_startup_tasks_for_restore(base, tabs)?;
    recover_startup_tasks_from_scan(base, &mut tasks, &mut cache, finishes, tabs)
}

pub(in crate::tui) fn recover_startup_tasks_from_scan(
    base: &Utf8Path,
    tasks: &mut [RecentTask],
    cache: &mut RecentTaskCache,
    finishes: &mut Vec<crate::tui::app::PendingFinish>,
    tabs: &[WorkspaceTabState],
) -> Result<usize> {
    let mut restored = std::collections::HashMap::<_, Vec<_>>::new();
    for tab in tabs {
        if let WorkspaceTabKindState::Ask {
            task_id, sequence, ..
        } = tab.kind
        {
            restored.entry(task_id).or_default().push(sequence);
        }
    }
    let has_unfinished_transcript = |task: &TaskMetadata| {
        task.step_executions
            .iter()
            .flat_map(|e| &e.transcripts)
            .any(|t| t.status == crate::artifacts::TranscriptStatus::Running)
    };

    let mut groups = vec![];
    let mut recovered = 0;
    let mut queue_items = None;
    for task in tasks.iter_mut() {
        let task_dir = task.task_dir.clone();
        // A restored Ask with no other recovery work is validated by the history worker.
        if !restored.is_empty()
            && let Some(id) = task_dir
                .file_name()
                .and_then(|name| Uuid::parse_str(name).ok())
            && let Some(sequences) = restored.get(&id)
            && task.metadata.is_user_ask()
            && crate::diagnostic::origin(&task.metadata).is_none()
            && task.metadata.status != TaskStatus::Running
            && !has_unfinished_transcript(&task.metadata)
            && ask_executions(&task.metadata).all(|key| sequences.contains(&key.sequence))
        {
            continue;
        }
        let metadata = task.metadata.clone();
        let mut mutated = false;
        if metadata.plan_group().is_some() && metadata.status == TaskStatus::WaitingForDependencies
        {
            groups.push(metadata.id);
        }
        match crate::task_runner::fix::reconcile_attempt(base, &metadata) {
            Ok(true) => {
                recovered += 1;
                mutated = true;
                finishes.push(crate::tui::app::PendingFinish {
                    task_id: metadata.id,
                    status: Some(metadata.status),
                    suppress_step_failure_dialog: true,
                });
            }
            Ok(false) => {}
            Err(error) => tracing::warn!("Cannot recover Fix for {task_dir}: {error:#}"),
        }
        for key in ask_executions(&metadata) {
            match key.recover(base) {
                Ok(true) => {
                    recovered += 1;
                    mutated = true;
                }
                Ok(false) => {}
                Err(error) => tracing::warn!("Cannot recover Ask chat for {task_dir}: {error:#}"),
            }
        }
        let unfinished = has_unfinished_transcript(&metadata);
        let mut updated_metadata = None;
        if metadata.status == TaskStatus::Running || unfinished {
            let store = ArtifactStore::open(base, metadata.id)?;
            let Some(_owner) = store.try_acquire_execution_lock()? else {
                continue;
            };
            if unfinished {
                store.mutate_current_metadata(|metadata| {
                    use crate::artifacts::{TranscriptRequest, TranscriptStatus};
                    let mut changed = false;
                    for execution in &mut metadata.step_executions {
                        for index in 0..execution.transcripts.len() {
                            let record = &execution.transcripts[index];
                            if record.status != TranscriptStatus::Running {
                                continue;
                            }
                            let name = match record.request {
                                TranscriptRequest::Explain { .. } => "Explanation",
                                TranscriptRequest::Classification { .. } => "Classification",
                                TranscriptRequest::Labeling { .. } => "Labeling",
                                TranscriptRequest::UiPreview { .. } => "UI Preview",
                            };
                            store.append_auxiliary_event(
                                execution,
                                record.request,
                                &crate::artifacts::TranscriptEvent::agent(format!(
                                    "\n{name} interrupted.\n"
                                )),
                            )?;
                            execution.transcripts[index].status = TranscriptStatus::Interrupted;
                            changed = true;
                        }
                    }
                    Ok(changed)
                })?;
                mutated = true;
            }
            let mut metadata = store.read_metadata()?;
            if metadata.status != TaskStatus::Running {
                if mutated {
                    updated_metadata = Some(metadata);
                }
            } else if metadata.in_plan_group()
                && crate::task_runner::plan_subtasks::recover_completion(&store, &mut metadata)?
            {
                recovered += 1;
                updated_metadata = Some(metadata);
            } else {
                crate::user_questions::reconcile_queued_user_question(&store, &mut metadata)?;
                if metadata.status != TaskStatus::Running {
                    updated_metadata = Some(metadata);
                } else {
                    let items = match &queue_items {
                        Some(items) => items,
                        None => queue_items.insert(
                            crate::queue::QueueStore::new(base.to_owned())
                                .list_items_for_drain()?,
                        ),
                    };
                    crate::checkout_gate::reconcile(base, &metadata, items)?;
                    mark_task_interrupted_on_startup(&mut metadata);
                    store.write_runtime_metadata_preserving_user_fields(&mut metadata)?;
                    preserve_tui_launch_manifest_for_recovered_task(&task_dir)?;
                    recovered += 1;
                    updated_metadata = Some(metadata);
                }
            }
        }
        if updated_metadata.is_none() && mutated {
            updated_metadata = ArtifactStore::open(base, task.metadata.id)
                .and_then(|store| store.read_metadata())
                .ok();
        }
        if let Some(metadata) = updated_metadata {
            update_scanned_task_metadata(task, metadata, cache);
        }
    }
    for id in groups {
        crate::task_runner::plan_subtasks::reconcile(base, id)?;
    }
    Ok(recovered)
}

fn mark_task_interrupted_on_startup(metadata: &mut TaskMetadata) {
    let interrupted_at = OffsetDateTime::now_utc();
    metadata.status = TaskStatus::Stopped;
    metadata.updated_at = interrupted_at;
    for step in &mut metadata.steps {
        if step.status == crate::artifacts::StepStatus::Running {
            step.status = crate::artifacts::StepStatus::Failed;
            step.error = Some(STARTUP_INTERRUPTED_TASK_ERROR.to_owned());
            step.completed_at = Some(interrupted_at);
        }
    }
}

#[cfg(test)]
mod execution_layout_tests {
    use super::*;

    #[test]
    fn recent_task_discovery_silently_skips_unmarked_task_directories() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let metadata = TaskMetadata::new("legacy", root.clone(), None, TaskKind::Workflow, 1);
        let task_dir = task_root(&root, metadata.id);
        fs::create_dir_all(&task_dir).unwrap();
        let mut value = serde_json::to_value(&metadata).unwrap();
        value.as_object_mut().unwrap().remove("storage_layout");
        write_json(task_metadata_path(&task_dir), &value).unwrap();

        assert!(load_recent_tasks(&root).unwrap().is_empty());
        assert!(task_dir.exists());
        assert!(!task_dir.join(".corrupt").exists());
    }
}
