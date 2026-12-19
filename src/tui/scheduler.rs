use super::*;
#[cfg(test)]
#[allow(unused_imports)]
pub(super) use crate::launch_manifest::execute_tui_launch_manifest;
pub(super) use crate::launch_manifest::{
    TuiLaunchManifest, execute_tui_launch_manifest_with_predecessors,
    preserve_tui_launch_manifest_for_recovered_task, read_tui_launch_manifest,
    remove_tui_launch_manifest, task_base_from_task_dir, tui_launch_manifest_path,
    write_tui_launch_manifest,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ActiveTaskPhase {
    Queued,
    Running,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartQueuedRunResult {
    Started,
    WaitingForLimitConfirmation,
}

#[derive(Debug, Clone)]
struct QueuedRunSnapshot {
    task_key: TaskKey,
    task_id: Uuid,
    task_dir: Utf8PathBuf,
    workflow_id: String,
    base: Utf8PathBuf,
    metadata: TaskMetadata,
    serial_predecessors: Vec<Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct QueuedTaskOrder {
    created_at: OffsetDateTime,
    task_id: Uuid,
    task_key: TaskKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QueuedTaskHydrationMode {
    Live,
    StartupRestore,
}

#[derive(Debug, Clone)]
struct QueuedTaskRegistration<'a> {
    task_key: TaskKey,
    task_id: Uuid,
    task_dir: Utf8PathBuf,
    workflow_id: String,
    prompt: Option<String>,
    source_tab_id: Option<u64>,
    should_open_output: bool,
    detached: bool,
    serial_predecessors: Vec<Uuid>,
    manifest: &'a TuiLaunchManifest,
}

#[derive(Debug, Clone)]
struct QueuedTaskHydrationOverrides {
    task_id: Uuid,
    workflow_id: String,
    prompt: Option<String>,
    source_tab_id: Option<u64>,
    should_open_output: bool,
    detached: bool,
}

impl TuiApp {
    fn projected_manifest_present(&self, task: &RecentTask) -> bool {
        self.dashboard_task_projections
            .get(&task.metadata.id)
            .is_some_and(|projection| projection.manifest.is_some())
    }

    pub(super) fn try_start_queued_tasks(&mut self, app_tx: &mpsc::UnboundedSender<TuiMessage>) {
        if !self.ensure_workspace_owner("start queued tasks") {
            return;
        }
        let blocked = self
            .active_tasks
            .iter()
            .filter_map(|(&key, active)| {
                let id = active.task_id?;
                ((active.worker_exited
                    || (active.phase == ActiveTaskPhase::Queued
                        && active.live_answer_sender.is_none()))
                    && self
                        .recent_task(id)
                        .is_some_and(|task| task.metadata.status == TaskStatus::Blocked))
                .then_some((key, id))
            })
            .collect::<Vec<_>>();
        for (key, id) in blocked {
            self.detach_blocked_task(key, id);
        }
        // A changed projection can make an already hydrated row ineligible.
        // Return it to the durable FIFO so recovery can use the bounded window.
        let waiting = self
            .active_tasks
            .iter()
            .filter_map(|(&key, active)| {
                let id = active.task_id?;
                (active.phase == ActiveTaskPhase::Queued
                    && active.live_answer_sender.is_none()
                    && self
                        .dashboard_task_projections
                        .get(&id)
                        .is_some_and(|p| p.git_wait.is_some()))
                .then_some((key, id))
            })
            .collect::<Vec<_>>();
        for (key, id) in waiting {
            self.replace_active_task_tab(key, id);
            self.active_tasks.remove(&key);
        }
        if !self.dependency_snapshot_ready() {
            return;
        }
        if let Err(error) = self.hydrate_queued_task_window() {
            self.error_message = Some(format!("{error:#}"));
            return;
        }
        self.try_start_hydrated_queued_tasks(app_tx);
    }

    fn try_start_hydrated_queued_tasks(&mut self, app_tx: &mpsc::UnboundedSender<TuiMessage>) {
        if self.display_unavailable() {
            return;
        }
        loop {
            let used_slots = self.active_task_slot_count();
            if used_slots >= self.max_active_tasks {
                break;
            }
            if self.has_running_serial_run() {
                break;
            }
            let Some(task_key) = self.next_queued_task_key() else {
                break;
            };
            let queued_is_serial = self.active_task_is_serial(task_key);
            if queued_is_serial && used_slots > 0 {
                break;
            }
            if queued_is_serial
                && self.runtime_tx.is_some()
                && self
                    .active_tasks
                    .get(&task_key)
                    .and_then(|active| active.task_id)
                    .and_then(|id| self.dashboard_task_projections.get(&id))
                    .is_none_or(|projection| !projection.serial_ready)
            {
                break;
            }
            if self.active_task_has_pending_limit_confirmation(task_key) {
                self.show_pending_limit_confirmation(task_key);
                break;
            }
            if queued_is_serial && !self.serial_predecessor_gate_satisfied(task_key, app_tx) {
                break;
            }
            match self.start_queued_run(task_key, app_tx) {
                Ok(StartQueuedRunResult::Started) => {}
                Ok(StartQueuedRunResult::WaitingForLimitConfirmation) => break,
                Err(error) => {
                    self.stop_queued_run_after_error(task_key);
                    self.error_message = Some(format!("{error:#}"));
                }
            }
            if queued_is_serial {
                break;
            }
        }
    }

    pub(super) fn restore_queued_tasks(&mut self, app_tx: &mpsc::UnboundedSender<TuiMessage>) {
        if !self.ensure_workspace_owner("restore queued tasks") {
            return;
        }
        if !self.dependency_snapshot_ready() {
            return;
        }
        let restored = match self.hydrate_queued_task_window_for_startup_restore() {
            Ok(restored) => restored,
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
                return;
            }
        };
        if restored > 0 {
            self.status_message = Some(format!("restored {restored} queued task(s)"));
            self.try_start_hydrated_queued_tasks(app_tx);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn enqueue_prepared_task(
        &mut self,
        outcome: TaskOutcome,
        workflow_id: String,
        prompt: Option<String>,
        source_tab_id: Option<u64>,
        should_open_output: bool,
        detached: bool,
        manifest: &TuiLaunchManifest,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<Option<TaskKey>> {
        if !self.ensure_workspace_owner("enqueue prepared tasks") {
            bail!("passive TUI cannot enqueue prepared tasks");
        }
        let task_key = self.enqueue_prepared_task_pending(
            outcome,
            workflow_id,
            prompt,
            source_tab_id,
            should_open_output,
            detached,
            manifest,
        )?;
        self.try_start_queued_tasks(app_tx);
        Ok(task_key)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn enqueue_prepared_task_pending(
        &mut self,
        outcome: TaskOutcome,
        workflow_id: String,
        prompt: Option<String>,
        source_tab_id: Option<u64>,
        should_open_output: bool,
        detached: bool,
        manifest: &TuiLaunchManifest,
    ) -> Result<Option<TaskKey>> {
        if !self.ensure_workspace_owner("enqueue prepared tasks") {
            bail!("passive TUI cannot enqueue prepared tasks");
        }
        let task_id = outcome.task_id;
        let manifest = manifest
            .clone()
            .with_prepared_minimum(&self.state_dir, task_id)?;
        write_tui_launch_manifest(&outcome.task_dir, &manifest)?;
        self.refresh_tasks();
        self.hydrate_queued_task_window_with_overrides(QueuedTaskHydrationOverrides {
            task_id,
            workflow_id,
            prompt,
            source_tab_id,
            should_open_output,
            detached,
        })?;
        let task_key = self.active_task_key_for_task_id(task_id);
        self.selected_task_card = Some(task_key.map_or(
            TaskCardSelection::Recent(task_id),
            TaskCardSelection::Active,
        ));
        Ok(task_key)
    }

    fn hydrate_queued_task_window(&mut self) -> Result<usize> {
        self.hydrate_queued_task_window_inner(QueuedTaskHydrationMode::Live, None)
    }

    fn hydrate_queued_task_window_for_startup_restore(&mut self) -> Result<usize> {
        self.hydrate_queued_task_window_inner(QueuedTaskHydrationMode::StartupRestore, None)
    }

    fn hydrate_queued_task_window_with_overrides(
        &mut self,
        overrides: QueuedTaskHydrationOverrides,
    ) -> Result<usize> {
        self.hydrate_queued_task_window_inner(QueuedTaskHydrationMode::Live, Some(overrides))
    }

    fn hydrate_queued_task_window_inner(
        &mut self,
        mode: QueuedTaskHydrationMode,
        overrides: Option<QueuedTaskHydrationOverrides>,
    ) -> Result<usize> {
        let limit = self.active_task_window_limit();
        let tasks = self.durable_queued_launch_tasks_by_order(mode);
        let mut hydrated = 0;
        'hydrate: for task in tasks {
            while self
                .active_tasks
                .values()
                .filter(|a| !a.worker_exited)
                .count()
                >= limit
            {
                if task.metadata.status != TaskStatus::Queued
                    || !self.evict_dependency_waiting_task_for_hydration()?
                {
                    break 'hydrate;
                }
            }
            if self.active_task_key_for_task_id(task.metadata.id).is_some() {
                continue;
            }
            let Some(manifest) = self
                .dashboard_task_projections
                .get(&task.metadata.id)
                .and_then(|projection| projection.manifest.as_ref())
            else {
                continue;
            };
            let mut manifest = if task.metadata.serial {
                // Hydrating a serial task may extend its durable predecessor list.
                read_tui_launch_manifest(&task.task_dir)?
            } else {
                manifest
                    .as_ref()
                    .map_err(|error| anyhow!("{error}"))?
                    .as_ref()
                    .clone()
            };
            if self.block_on_unsupported_serial_predecessor(&task, &manifest)? {
                continue;
            }
            let serial_predecessors =
                self.serial_predecessors_for_hydrated_run(&task.metadata, &manifest)?;
            if manifest.serial_predecessors() != serial_predecessors.as_slice() {
                manifest = manifest.with_serial_predecessors(serial_predecessors.clone());
                write_tui_launch_manifest(&task.task_dir, &manifest)?;
            }
            let task_overrides = overrides
                .as_ref()
                .filter(|overrides| overrides.task_id == task.metadata.id);
            let task_key = self.allocate_task_key();
            let workflow_id = task_overrides
                .map(|overrides| overrides.workflow_id.clone())
                .unwrap_or_else(|| task.metadata.workflow_id.clone());
            let prompt = task_overrides
                .and_then(|overrides| overrides.prompt.clone())
                .or_else(|| {
                    task.metadata
                        .input
                        .as_ref()
                        .map(|input| input.user_prompt.clone())
                });
            let source_tab_id = task_overrides.and_then(|overrides| overrides.source_tab_id);
            let should_open_output = task_overrides
                .map(|overrides| overrides.should_open_output)
                .unwrap_or(false);
            let detached = task_overrides
                .map(|overrides| overrides.detached)
                .unwrap_or(true);
            self.register_queued_task(QueuedTaskRegistration {
                task_key,
                task_id: task.metadata.id,
                task_dir: task.task_dir.clone(),
                workflow_id,
                prompt,
                source_tab_id,
                should_open_output,
                detached,
                serial_predecessors,
                manifest: &manifest,
            });
            hydrated += 1;
        }
        Ok(hydrated)
    }

    fn register_queued_task(&mut self, registration: QueuedTaskRegistration<'_>) {
        let workflow_id = registration.workflow_id;
        let active_tab_id = registration.should_open_output.then(|| {
            self.attach_active_task_tab(
                registration.task_key,
                registration.source_tab_id,
                workflow_id.clone(),
            )
        });
        self.set_active_task_tab_task_id(active_tab_id, registration.task_id);
        let terminal_size = self.active_task_terminal_size_for_launch(active_tab_id);
        let mut active = ActiveTask::queued(
            registration.task_id,
            registration.task_dir,
            workflow_id.clone(),
            registration.prompt,
            active_tab_id,
            terminal_size,
            registration.detached,
        );
        active.diagnostic = registration
            .manifest
            .workflow_options()
            .is_some_and(|options| options.diagnostic.is_some());
        active.serial_predecessors = registration.serial_predecessors;
        self.active_tasks.insert(registration.task_key, active);
        self.register_pending_launch_requests(
            registration.task_id,
            &workflow_id,
            registration.manifest,
        );
    }

    fn active_task_window_limit(&self) -> usize {
        if self.max_active_tasks == 0 {
            usize::MAX
        } else {
            self.max_active_tasks
        }
    }

    pub(super) fn active_task_key_for_task_id(&self, task_id: Uuid) -> Option<TaskKey> {
        self.active_tasks
            .iter()
            .find_map(|(task_key, active)| (active.task_id == Some(task_id)).then_some(*task_key))
    }

    fn durable_queued_launch_tasks_by_order(
        &self,
        mode: QueuedTaskHydrationMode,
    ) -> Vec<RecentTask> {
        let mut tasks = self
            .recent_tasks
            .iter()
            .filter(|task| {
                matches!(
                    task.metadata.status,
                    TaskStatus::Queued | TaskStatus::WaitingForDependencies
                ) && (mode == QueuedTaskHydrationMode::Live
                    || task.metadata.automation_source.is_none())
                    && self.projected_manifest_present(task)
                    && self.dashboard_task_projections.get(&task.metadata.id).is_none_or(|p| p.git_wait.is_none())
                    // A worker can exit before its last queued snapshot is replaced.
                    && !self.pending_finishes.iter().any(|finish| finish.task_id == task.metadata.id)
                    && self.active_task_key_for_task_id(task.metadata.id).is_none()
            })
            .cloned()
            .collect::<Vec<_>>();
        tasks.sort_by_key(|task| {
            (
                durable_launch_status_priority(task.metadata.status),
                task.metadata.created_at,
                task.metadata.id,
            )
        });
        tasks
    }

    fn evict_dependency_waiting_task_for_hydration(&mut self) -> Result<bool> {
        let mut candidates = Vec::new();
        for (task_key, active) in &self.active_tasks {
            if active.phase != ActiveTaskPhase::Queued {
                continue;
            }
            let Some(task_id) = active.task_id else {
                continue;
            };
            let Some(metadata) = self.active_task_recent_metadata(*task_key) else {
                continue;
            };
            if metadata.status == TaskStatus::WaitingForDependencies {
                candidates.push((metadata.created_at, metadata.id, *task_key, task_id));
            }
        }
        candidates.sort_by_key(|(created_at, metadata_id, task_key, _)| {
            (*created_at, *metadata_id, *task_key)
        });
        let mut changed = false;
        for (_, _, task_key, task_id) in candidates.into_iter().rev() {
            let Some(run) = self
                .active_tasks
                .get(&task_key)
                .map(|active| self.queued_run_snapshot_for_scan(task_key, active))
                .transpose()?
                .flatten()
            else {
                continue;
            };
            let store = ArtifactStore::open(&run.base, run.task_id)?;
            let Some(_lock) = store.try_acquire_execution_lock()? else {
                continue;
            };
            let mut metadata = store.read_metadata()?;
            if metadata.status != TaskStatus::WaitingForDependencies {
                changed |= metadata.status == TaskStatus::Queued;
                continue;
            }
            let evaluation = evaluate_task_dependencies(&run.base, &metadata);
            if let Some(problem) = evaluation.problem_message() {
                metadata.dependency_blocker = Some(problem);
                store.set_task_status(&mut metadata, TaskStatus::Blocked)?;
                self.detach_blocked_task(task_key, task_id);
                self.refresh_tasks();
                return Ok(true);
            }
            if evaluation.is_satisfied() {
                store.set_task_status(&mut metadata, TaskStatus::Queued)?;
                changed = true;
                continue;
            }
            self.replace_active_task_tab(task_key, task_id);
            if self.selected_task_card == Some(TaskCardSelection::Active(task_key)) {
                self.selected_task_card = Some(TaskCardSelection::Recent(task_id));
            }
            self.active_tasks.remove(&task_key);
            self.clear_pending_launch_requests(task_id);
            if changed {
                self.refresh_tasks();
            }
            return Ok(true);
        }
        if changed {
            self.refresh_tasks();
        }
        Ok(false)
    }

    fn set_active_task_tab_task_id(&mut self, tab_id: Option<u64>, task_id: Uuid) {
        if let Some(tab_id) = tab_id
            && let Some(tab) = self.tab_mut_by_id(tab_id)
            && let MainTabKind::ActiveTask(tab) = &mut tab.kind
        {
            tab.task_id = Some(task_id);
        }
    }

    fn register_pending_launch_requests(
        &mut self,
        task_id: Uuid,
        workflow_id: &str,
        manifest: &TuiLaunchManifest,
    ) {
        if let Some(request) = audit_codebase_request_for_workflow(workflow_id, manifest) {
            self.pending_audit_codebase_extractors
                .insert(task_id, request);
        }
    }

    pub(super) fn clear_pending_launch_requests(&mut self, task_id: Uuid) {
        self.pending_audit_codebase_extractors.remove(&task_id);
    }

    pub(super) fn stop_queued_run(&mut self, task_key: TaskKey) -> Result<()> {
        if !self.ensure_workspace_owner("stop queued tasks") {
            bail!("passive TUI cannot stop queued tasks");
        }
        let Some(mut active) = self.active_tasks.remove(&task_key) else {
            bail!("task is no longer active");
        };
        if active.phase == ActiveTaskPhase::Running || active.live_answer_sender.is_some() {
            active.stop_requested = true;
            active.cancel();
            self.active_tasks.insert(task_key, active);
            return Ok(());
        }
        let task_id = active
            .task_id
            .ok_or_else(|| anyhow!("queued task has no metadata id"))?;
        self.clear_pending_launch_requests(task_id);
        let task_dir = active
            .task_dir
            .as_ref()
            .ok_or_else(|| anyhow!("queued task has no task directory"))?;
        let base = task_base_from_task_dir(task_dir, task_id)?;
        let store = ArtifactStore::open(&base, task_id)?;
        let mut metadata = store.read_metadata()?;
        store.set_task_status(&mut metadata, TaskStatus::Stopped)?;
        remove_tui_launch_manifest(store.root())?;
        crate::checkout_gate::stop_if_owner(&base, task_id)?;
        self.status_message = Some("queued task stopped".to_owned());
        self.refresh_tasks();
        Ok(())
    }

    pub(super) fn active_task_slot_count(&self) -> usize {
        self.active_tasks
            .values()
            .filter(|active| {
                !active.worker_exited
                    && (active.phase != ActiveTaskPhase::Queued
                        || active.live_answer_sender.is_some())
            })
            .count()
    }

    pub(super) fn has_running_serial_run(&self) -> bool {
        self.active_tasks.iter().any(|(task_key, active)| {
            !active.worker_exited
                && (active.phase != ActiveTaskPhase::Queued || active.live_answer_sender.is_some())
                && self.active_task_is_serial(*task_key)
        })
    }

    pub(super) fn active_task_is_serial(&self, task_key: TaskKey) -> bool {
        self.active_task_recent_metadata(task_key)
            .is_some_and(|metadata| metadata.serial)
    }

    pub(super) fn next_queued_task_key(&self) -> Option<TaskKey> {
        self.queued_task_keys_by_order().into_iter().find(|key| {
            self.active_tasks.get(key).is_some_and(|active| {
                active.live_answer_sender.is_none()
                    && active
                        .task_id
                        .and_then(|id| self.dashboard_task_projections.get(&id))
                        .is_none_or(|p| p.git_wait.is_none())
            })
        })
    }

    fn active_task_recent_metadata(&self, task_key: TaskKey) -> Option<&TaskMetadata> {
        self.active_tasks
            .get(&task_key)
            .and_then(|active| active.task_id)
            .and_then(|task_id| self.recent_task(task_id))
            .map(|run| &run.metadata)
    }

    fn queued_task_order(&self, task_key: TaskKey, active: &ActiveTask) -> Option<QueuedTaskOrder> {
        if active.phase != ActiveTaskPhase::Queued {
            return None;
        }
        let task_id = active.task_id?;
        let run = self.recent_task(task_id)?;
        (run.metadata.status == TaskStatus::Queued).then_some(QueuedTaskOrder {
            created_at: run.metadata.created_at,
            task_id,
            task_key,
        })
    }

    fn queued_task_keys_by_order(&self) -> Vec<TaskKey> {
        let mut ordered = self
            .active_tasks
            .iter()
            .filter_map(|(task_key, active)| self.queued_task_order(*task_key, active))
            .collect::<Vec<_>>();
        ordered.sort_by_key(|order| (order.created_at, order.task_id));
        ordered.into_iter().map(|order| order.task_key).collect()
    }

    fn queued_run_snapshot(&self, task_key: TaskKey) -> Result<QueuedRunSnapshot> {
        let active = self
            .active_tasks
            .get(&task_key)
            .ok_or_else(|| anyhow!("queued task is no longer active"))?;
        self.queued_run_snapshot_from_active(task_key, active, true)?
            .ok_or_else(|| anyhow!("queued task is no longer queued"))
    }

    fn queued_run_snapshot_for_scan(
        &self,
        task_key: TaskKey,
        active: &ActiveTask,
    ) -> Result<Option<QueuedRunSnapshot>> {
        self.queued_run_snapshot_from_active(task_key, active, false)
    }

    fn queued_run_snapshot_from_active(
        &self,
        task_key: TaskKey,
        active: &ActiveTask,
        strict: bool,
    ) -> Result<Option<QueuedRunSnapshot>> {
        if active.phase != ActiveTaskPhase::Queued {
            return Ok(None);
        }
        let Some(task_id) = active.task_id else {
            return if strict {
                Err(anyhow!("queued task has no metadata id"))
            } else {
                Ok(None)
            };
        };
        let Some(task_dir) = active.task_dir.clone() else {
            return if strict {
                Err(anyhow!("queued task has no task directory"))
            } else {
                Ok(None)
            };
        };
        let base = task_base_from_task_dir(&task_dir, task_id)?;
        let store = ArtifactStore::open(&base, task_id)?;
        let metadata = store.read_metadata()?;
        Ok(Some(QueuedRunSnapshot {
            task_key,
            task_id,
            task_dir,
            workflow_id: active.workflow_id.clone(),
            base,
            metadata,
            serial_predecessors: active.serial_predecessors.clone(),
        }))
    }

    fn serial_predecessor_gate_satisfied(
        &mut self,
        task_key: TaskKey,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        match self.evaluate_serial_predecessors(task_key) {
            Ok(true) => true,
            Ok(false) => {
                self.start_queue_worker_if_needed(app_tx);
                false
            }
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
                false
            }
        }
    }

    fn evaluate_serial_predecessors(&self, task_key: TaskKey) -> Result<bool> {
        let run = self.queued_run_snapshot(task_key)?;
        if run.serial_predecessors.is_empty() {
            return Ok(true);
        }
        let mut metadata = run.metadata;
        metadata.depends_on = run.serial_predecessors;
        Ok(evaluate_task_dependencies(&run.base, &metadata).is_satisfied())
    }

    fn block_on_unsupported_serial_predecessor(
        &self,
        task: &RecentTask,
        manifest: &TuiLaunchManifest,
    ) -> Result<bool> {
        if !task.metadata.serial || manifest.serial_predecessors().is_empty() {
            return Ok(false);
        }
        let base = task_base_from_task_dir(&task.task_dir, task.metadata.id)?;
        for &id in manifest.serial_predecessors() {
            if self.recent_task(id).is_some() {
                continue;
            }
            let Err(error) = crate::artifacts::read_task_dependency_metadata(&base, id) else {
                continue;
            };
            if !error.is::<crate::artifacts::UnsupportedRecord>() {
                continue;
            }
            let store = ArtifactStore::open(&base, task.metadata.id)?;
            if let Some(_lock) = store.try_acquire_execution_lock()? {
                let mut metadata = store.read_metadata()?;
                if matches!(
                    metadata.status,
                    TaskStatus::Queued | TaskStatus::WaitingForDependencies
                ) {
                    metadata.dependency_blocker =
                        Some(format!("serial predecessor {id} requires an {error}"));
                    store.set_task_status(&mut metadata, TaskStatus::Blocked)?;
                }
            }
            return Ok(true);
        }
        Ok(false)
    }

    fn serial_predecessors_for_hydrated_run(
        &self,
        new_metadata: &TaskMetadata,
        manifest: &TuiLaunchManifest,
    ) -> Result<Vec<Uuid>> {
        if !new_metadata.serial {
            return Ok(Vec::new());
        }

        let new_order = (new_metadata.created_at, new_metadata.id);
        let new_for_each_batch_id = serial_for_each_batch_id(new_metadata);
        let mut predecessors = Vec::new();
        for active in self.active_tasks.values() {
            let Some(active_task_id) = active.task_id else {
                continue;
            };
            if active_task_id == new_metadata.id {
                continue;
            }
            let Some(active_metadata) = active_task_metadata(active)? else {
                continue;
            };
            let active_order = (active_metadata.created_at, active_task_id);
            let is_ahead = active.phase == ActiveTaskPhase::Running
                || (matches!(
                    active_metadata.status,
                    TaskStatus::Queued | TaskStatus::WaitingForDependencies
                ) && active_order < new_order);
            if is_ahead {
                predecessors.push((active_order, active_task_id));
            }
        }
        if let Some(batch_id) = new_for_each_batch_id {
            for task in &self.recent_tasks {
                if task.metadata.id == new_metadata.id {
                    continue;
                }
                if serial_for_each_batch_id(&task.metadata) != Some(batch_id) {
                    continue;
                }
                let task_order = (task.metadata.created_at, task.metadata.id);
                if task_order < new_order {
                    predecessors.push((task_order, task.metadata.id));
                }
            }
        }
        for task_id in manifest.serial_predecessors() {
            if *task_id == new_metadata.id {
                continue;
            }
            let order = self
                .recent_task(*task_id)
                .map(|task| (task.metadata.created_at, task.metadata.id))
                .unwrap_or((new_metadata.created_at, *task_id));
            predecessors.push((order, *task_id));
        }
        predecessors.sort_by_key(|(order, task_id)| (*order, *task_id));
        predecessors.dedup_by_key(|(_, task_id)| *task_id);
        Ok(predecessors
            .into_iter()
            .map(|(_, task_id)| task_id)
            .collect())
    }

    fn start_queued_run(
        &mut self,
        task_key: TaskKey,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<StartQueuedRunResult> {
        let run = self.queued_run_snapshot(task_key)?;
        let manifest = read_tui_launch_manifest(&run.task_dir)?;
        if let Some(risk) = self.queued_run_limit_risk(&run)? {
            let message = risk.confirmation_message(run.task_id, &run.workflow_id);
            if let Some(active) = self.active_tasks.get_mut(&task_key) {
                active
                    .pending_limit_risk_confirmation
                    .get_or_insert(message);
            }
            self.show_pending_limit_confirmation(task_key);
            return Ok(StartQueuedRunResult::WaitingForLimitConfirmation);
        }
        self.capture_run_quota_models(&run.metadata);
        let token = CancellationToken::new();

        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let event_forwarder = self.spawn_task_event_forwarder(task_key, event_rx, app_tx);
        let (live_answer_sender, live_answer_receiver) = mpsc::unbounded_channel();
        if let Some(active) = self.active_tasks.get_mut(&task_key) {
            active.cancellation_token = token.clone();
            active.live_answer_sender = Some(live_answer_sender);
        }
        let control = TaskControl {
            tui_owned: true,
            live_acp_usage: Some(self.live_acp_usage.clone()),
            cancellation_token: token,
            event_sender: Some(event_tx),
            live_answer_receiver: Some(Arc::new(tokio::sync::Mutex::new(live_answer_receiver))),
        };
        let tx = app_tx.clone();
        let base = run.base;
        let task_id = run.task_id;
        let serial_predecessors = run.serial_predecessors;
        tokio::spawn(async move {
            let result = execute_tui_launch_manifest_with_predecessors(
                base,
                task_id,
                manifest,
                control,
                &serial_predecessors,
            )
            .await;
            let _ = event_forwarder.await;
            if let Err(error) = &result
                && let Some(reason) = error.downcast_ref::<crate::checkout_gate::Deferred>()
            {
                let _ = tx.send(TuiMessage::Task(TuiTaskMessage::Deferred {
                    task_key,
                    reason: reason.to_string(),
                }));
                return;
            }
            let result = result.map_err(|error| format!("{error:#}"));
            let _ = tx.send(TuiMessage::Task(TuiTaskMessage::Finished {
                task_key,
                result,
            }));
        });
        self.status_message = Some(format!("checking task {}", run.task_id));
        Ok(StartQueuedRunResult::Started)
    }

    fn active_task_has_pending_limit_confirmation(&self, task_key: TaskKey) -> bool {
        self.active_tasks
            .get(&task_key)
            .is_some_and(|active| active.pending_limit_risk_confirmation.is_some())
    }

    pub(super) fn show_next_pending_limit_confirmation(&mut self) {
        if self.confirmation.is_some() {
            return;
        }
        let Some(task_key) = self.next_pending_limit_confirmation_task_key() else {
            return;
        };
        self.show_pending_limit_confirmation(task_key);
    }

    fn next_pending_limit_confirmation_task_key(&self) -> Option<TaskKey> {
        self.queued_task_keys_by_order()
            .into_iter()
            .find(|task_key| {
                self.active_tasks
                    .get(task_key)
                    .is_some_and(|active| active.pending_limit_risk_confirmation.is_some())
            })
    }

    fn show_pending_limit_confirmation(&mut self, task_key: TaskKey) {
        let Some((task_id, message)) = self.active_tasks.get(&task_key).and_then(|active| {
            active
                .pending_limit_risk_confirmation
                .as_ref()
                .map(|message| (active.task_id, message.clone()))
        }) else {
            return;
        };
        if self.confirmation.is_none() {
            self.confirmation = Some((message, ConfirmAction::ContinueLimitRisk { task_key }));
        }
        self.status_message = Some(task_id.map_or_else(
            || "task waiting for limit confirmation".to_owned(),
            |task_id| format!("task {task_id} waiting for limit confirmation"),
        ));
    }

    fn queued_run_limit_risk(
        &mut self,
        run: &QueuedRunSnapshot,
    ) -> Result<Option<LimitRiskAssessment>> {
        if self
            .active_tasks
            .get(&run.task_key)
            .is_some_and(|active| active.limit_risk_accepted)
        {
            return Ok(None);
        }
        let Some(snapshot) = &self.usage_limit_estimate_snapshot else {
            return Ok(None);
        };
        if !snapshot.has_valid_window(OffsetDateTime::now_utc()) {
            return Ok(None);
        }
        let Some(candidate) = load_task_cost_forecast_input(&run.task_dir, run.task_id)? else {
            return Ok(None);
        };
        let active_tasks = self.active_limit_forecast_inputs(run.task_key, run.task_id)?;
        let now = OffsetDateTime::now_utc();
        let updates = active_tasks
            .iter()
            .chain([&candidate])
            .map(TaskCostForecastInput::limit_task);
        Ok(self.with_limit_estimates(updates, now, |tasks, estimates| {
            assess_limit_risk(tasks, &estimates, &active_tasks, &candidate, now)
        }))
    }

    fn active_limit_forecast_inputs(
        &self,
        candidate_task_key: TaskKey,
        candidate_task_id: Uuid,
    ) -> Result<Vec<TaskCostForecastInput>> {
        let mut inputs = Vec::new();
        for (active_key, active) in &self.active_tasks {
            if *active_key == candidate_task_key
                || active.worker_exited
                || (active.phase == ActiveTaskPhase::Queued && active.live_answer_sender.is_none())
            {
                continue;
            }
            let (Some(active_task_id), Some(active_task_dir)) =
                (active.task_id, active.task_dir.as_ref())
            else {
                continue;
            };
            if active_task_id == candidate_task_id {
                continue;
            }
            if let Some(input) = load_task_cost_forecast_input(active_task_dir, active_task_id)? {
                inputs.push(input);
            }
        }
        Ok(inputs)
    }

    fn stop_queued_run_after_error(&mut self, task_key: TaskKey) {
        let Some(active) = self.active_tasks.remove(&task_key) else {
            return;
        };
        if let Some(task_id) = active.task_id {
            self.clear_pending_launch_requests(task_id);
        }
        if let (Some(task_id), Some(task_dir)) = (active.task_id, active.task_dir)
            && let Ok(base) = task_base_from_task_dir(&task_dir, task_id)
            && let Ok(store) = ArtifactStore::open(&base, task_id)
            && let Ok(mut metadata) = store.read_metadata()
        {
            metadata.set_status(TaskStatus::Stopped);
            let _ = store.write_runtime_metadata_preserving_user_fields(&mut metadata);
            let _ = remove_tui_launch_manifest(store.root());
        }
        self.refresh_tasks();
    }

    pub(super) fn detach_blocked_task(&mut self, task_key: TaskKey, task_id: Uuid) {
        self.replace_active_task_tab(task_key, task_id);
        if self.selected_task_card == Some(TaskCardSelection::Active(task_key)) {
            self.selected_task_card = Some(TaskCardSelection::Recent(task_id));
        }
        self.active_tasks.remove(&task_key);
        self.clear_pending_launch_requests(task_id);
    }

    fn dependency_snapshot_ready(&mut self) -> bool {
        if self.awaiting_dependency_refresh {
            return false;
        }
        match self.refresh_dependency_waiting_tasks() {
            Ok(false) => true,
            Ok(true) => {
                // A newly runnable task can precede every other candidate. Wait for
                // its new status before choosing the next task in FIFO order.
                self.awaiting_dependency_refresh = self.runtime_tx.is_some();
                self.request_workflow_refresh(false);
                !self.awaiting_dependency_refresh
            }
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
                false
            }
        }
    }

    fn refresh_dependency_waiting_tasks(&mut self) -> Result<bool> {
        let mut runs = Vec::new();
        let mut changed = false;
        for task in &self.recent_tasks {
            if task.metadata.status != TaskStatus::WaitingForDependencies {
                continue;
            }
            let task_id = task.metadata.id;
            if self.runtime_tx.is_some()
                && !self
                    .dashboard_task_projections
                    .get(&task_id)
                    .is_some_and(|projection| projection.dependency_transition)
            {
                continue;
            }
            let key = self.active_task_key_for_task_id(task_id);
            if key.is_none() && !self.projected_manifest_present(task) {
                continue;
            }
            let base = task_base_from_task_dir(&task.task_dir, task_id)?;
            runs.push((key, task_id, base));
        }
        for (task_key, task_id, base) in runs {
            let store = ArtifactStore::open(&base, task_id)?;
            let Some(_lock) = store.try_acquire_execution_lock()? else {
                continue;
            };
            let mut metadata = store.read_metadata()?;
            if metadata.status != TaskStatus::WaitingForDependencies {
                continue;
            }
            let evaluation = evaluate_task_dependencies(&base, &metadata);
            if let Some(problem) = evaluation.problem_message() {
                metadata.dependency_blocker = Some(problem);
                store.set_task_status(&mut metadata, TaskStatus::Blocked)?;
                if let Some(task_key) = task_key {
                    self.detach_blocked_task(task_key, task_id);
                }
                changed = true;
            } else if evaluation.is_satisfied() {
                store.set_task_status(&mut metadata, TaskStatus::Queued)?;
                changed = true;
            }
        }
        Ok(changed)
    }
}

pub(super) fn active_task_metadata(active: &ActiveTask) -> Result<Option<TaskMetadata>> {
    let (Some(task_id), Some(task_dir)) = (active.task_id, active.task_dir.as_ref()) else {
        return Ok(None);
    };
    let base = task_base_from_task_dir(task_dir, task_id)?;
    let store = ArtifactStore::open(&base, task_id)?;
    Ok(Some(store.read_metadata()?))
}

fn metadata_input_value(metadata: &TaskMetadata) -> Option<&serde_json::Value> {
    metadata
        .input
        .as_ref()
        .and_then(|input| input.input.as_ref())
}

fn durable_launch_status_priority(status: TaskStatus) -> u8 {
    match status {
        TaskStatus::Queued => 0,
        TaskStatus::WaitingForDependencies => 1,
        _ => 2,
    }
}

fn serial_for_each_batch_id(metadata: &TaskMetadata) -> Option<&str> {
    if !metadata.serial {
        return None;
    }
    let for_each = metadata_input_value(metadata)?.get("for_each")?;
    if !for_each
        .get("serial")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        return None;
    }
    for_each.get("batch_id").and_then(serde_json::Value::as_str)
}

fn load_task_cost_forecast_input(
    task_dir: &Utf8Path,
    task_id: Uuid,
) -> Result<Option<TaskCostForecastInput>> {
    let base = task_base_from_task_dir(task_dir, task_id)?;
    let store = ArtifactStore::open(&base, task_id)?;
    let metadata = store.read_metadata()?;
    if !matches!(metadata.kind, TaskKind::Workflow) {
        return Ok(None);
    }
    let options = metadata.runtime_options.clone().unwrap_or_default();
    let (harness_config, model_catalog) = load_limit_forecast_harness_settings(&base, &metadata)?;
    let mut input = TaskCostForecastInput::new(metadata, options, harness_config, model_catalog);
    input.load_prior_calls(&store);
    Ok(Some(input))
}

pub(super) fn load_limit_forecast_harness_settings(
    base: &Utf8Path,
    metadata: &TaskMetadata,
) -> Result<(crate::harness_config::ForgraConfig, HarnessCatalog)> {
    let config_base = GitRepo::discover(&metadata.target)
        .ok()
        .flatten()
        .map(|repo| repo.root)
        .unwrap_or_else(|| base.to_path_buf());
    load_harness_settings(&config_base)
}

pub(super) fn load_harness_settings(
    config_base: &Utf8Path,
) -> Result<(crate::harness_config::ForgraConfig, HarnessCatalog)> {
    let harness_config = load_validated_forgra_config(config_base)?;
    let (model_catalog, _warning) = load_tui_model_catalog(config_base);
    Ok((harness_config, model_catalog))
}
