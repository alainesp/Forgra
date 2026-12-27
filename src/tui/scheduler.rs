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
    LaunchChanged,
}

// Keep only the non-durable parts of an evicted launch outside the window.
pub(super) struct ParkedLaunch {
    launch_id: Option<Uuid>,
    tab_id: Option<u64>,
    limit_risk_accepted: bool,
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

#[derive(Debug, Clone, Copy)]
pub(super) enum ResumeReason {
    Recovery,
    Answer { reserved: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum LaunchPriority {
    Reserved(u64),
    Promoted(usize),
    Answer(u64),
    Ordinary,
}

impl LaunchPriority {
    fn new(order: Option<u64>, reserved: bool, rank: usize) -> Self {
        match order {
            Some(order) if reserved => Self::Reserved(order),
            _ if rank != usize::MAX => Self::Promoted(rank),
            Some(order) => Self::Answer(order),
            None => Self::Ordinary,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QueuedTaskHydrationMode {
    Live,
    StartupRestore,
}

#[derive(Debug, Clone)]
struct QueuedTaskRegistration<'a> {
    reserved: bool,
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
    pub(super) fn answer_resume_reason(&self, task_id: Uuid) -> ResumeReason {
        let reserved = self
            .active_task_key_for_task_id(task_id)
            .is_some_and(|key| self.active_tasks[&key].occupies_slot());
        ResumeReason::Answer { reserved }
    }

    fn projected_answer_order(&self, id: Uuid) -> Option<u64> {
        self.projected_manifest(id)?.answer_order
    }

    pub(super) fn projected_launch_priority(&self, id: Uuid, reserved: bool) -> LaunchPriority {
        LaunchPriority::new(
            self.projected_answer_order(id),
            reserved,
            self.queue_rank(id),
        )
    }

    pub(super) fn allocate_answer_order(&mut self) -> Result<u64> {
        // Include durable launches outside the hydration window on restart.
        let last = self
            .dashboard_task_projections
            .values()
            .filter_map(|p| p.manifest.as_ref()?.as_ref().ok()?.answer_order)
            .fold(self.last_answer_order, u64::max);
        self.last_answer_order = last.checked_add(1).context("answer order exhausted")?;
        Ok(self.last_answer_order)
    }

    fn projected_manifest_present(&self, task: &RecentTask) -> bool {
        self.dashboard_task_projections
            .get(&task.metadata.id)
            .is_some_and(|projection| projection.manifest.is_some())
    }

    // Called under the task's execution lock. Blocking withdraws the queued
    // reply but keeps the operation, options and prerequisites for recovery.
    pub(super) fn block_scheduled_task(
        &self,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
    ) -> Result<()> {
        store.set_task_status(metadata, TaskStatus::Blocked)?;
        if self.projected_answer_order(metadata.id).is_some() {
            let mut manifest = read_tui_launch_manifest(store.root())?;
            manifest.answer_order = None;
            write_tui_launch_manifest(store.root(), &manifest)?;
        }
        Ok(())
    }

    pub(super) fn try_start_queued_tasks(&mut self, app_tx: &mpsc::UnboundedSender<TuiMessage>) {
        if !self.ensure_workspace_owner("start queued tasks") {
            return;
        }
        // Only retire idle rows. Admission and execution both own a worker
        // even when a projection already shows its next status.
        let inactive = self
            .active_tasks
            .iter()
            .filter_map(|(&key, active)| {
                let id = active.task_id?;
                if active.has_worker()
                    || matches!(active.reservation, Some(SlotReservation::Handoff(generation))
                        if generation == self.task_dashboard_projection.published_generation())
                {
                    return None;
                }
                let Some(task) = self.recent_task(id) else {
                    return active.worker_exited.then_some((key, id, true));
                };
                let terminal = matches!(
                    task.metadata.status,
                    TaskStatus::Blocked
                        | TaskStatus::Stopped
                        | TaskStatus::Failed
                        | TaskStatus::Completed
                        | TaskStatus::CompletedPendingDelivery
                );
                // A handoff deliberately replaces the old launch in its reserved slot.
                let replaced = !active.worker_exited
                    && active.launch_id.is_some()
                    && self
                        .projected_manifest(id)
                        .is_some_and(|m| m.launch_id != active.launch_id);
                let waiting = active.phase == ActiveTaskPhase::Queued
                    && active.pending_limit_risk_confirmation.is_none()
                    && (self.launch_waiting(task) || replaced);
                (terminal || waiting).then_some((key, id, terminal))
            })
            .collect::<Vec<_>>();
        for (key, id, terminal) in inactive {
            if terminal {
                self.detach_scheduled_task(key, id);
            } else {
                self.release_queued_slot(key, id);
            }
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
        while let Some(task_key) = self.next_queued_task_key() {
            let queued_is_serial = self.active_task_is_serial(task_key);
            // A reserved continuation replaces its own slot, including when
            // that slot is the sole exclusive serial owner.
            let reserved = self.active_tasks[&task_key].slot_reserved();
            let others = self
                .active_task_slot_count()
                .saturating_sub(usize::from(reserved));
            if others >= self.max_active_tasks
                || (queued_is_serial && others > 0)
                || (!queued_is_serial && self.has_running_serial_run())
            {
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
                Ok(
                    StartQueuedRunResult::WaitingForLimitConfirmation
                    | StartQueuedRunResult::LaunchChanged,
                ) => break,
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
        self.hydrate_prepared_task(
            task_id,
            workflow_id,
            prompt,
            source_tab_id,
            should_open_output,
            detached,
        )
    }

    pub(super) fn hydrate_prepared_task(
        &mut self,
        task_id: Uuid,
        workflow_id: String,
        prompt: Option<String>,
        source_tab_id: Option<u64>,
        should_open_output: bool,
        detached: bool,
    ) -> Result<Option<TaskKey>> {
        self.refresh_tasks();
        self.hydrate_queued_task_window_inner(
            QueuedTaskHydrationMode::Live,
            Some(QueuedTaskHydrationOverrides {
                task_id,
                workflow_id,
                prompt,
                source_tab_id,
                should_open_output,
                detached,
            }),
        )?;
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

    fn hydrate_queued_task_window_inner(
        &mut self,
        mode: QueuedTaskHydrationMode,
        overrides: Option<QueuedTaskHydrationOverrides>,
    ) -> Result<usize> {
        let limit = self.active_task_window_limit();
        let tasks = self.durable_queued_launch_tasks_by_order(mode);
        let mut hydrated = 0;
        'hydrate: for (priority, task, replacing) in tasks {
            // A waiting answer still needs its batch predecessors recorded,
            // but must not displace the launches it is waiting for.
            let mut waiting = self.launch_waiting(&task);
            // A handoff already occupies one entry in the window.
            while !waiting
                && replacing.is_none()
                && self
                    .active_tasks
                    .values()
                    .filter(|a| !a.worker_exited || a.slot_reserved())
                    .count()
                    >= limit
            {
                if self.make_room_for_priority(&task.metadata, priority) {
                    continue;
                }
                if task.metadata.status != TaskStatus::Queued
                    || self.promoted_waiting(&task.metadata)
                    || !self.evict_dependency_waiting_task_for_hydration()?
                {
                    break 'hydrate;
                }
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
                let saved = read_tui_launch_manifest(&task.task_dir)?;
                if manifest
                    .as_ref()
                    .is_ok_and(|m| m.launch_id != saved.launch_id)
                {
                    self.request_workflow_refresh(false);
                    bail!(
                        "serial launch {} changed during scheduling",
                        task.metadata.id
                    );
                }
                saved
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
                if let Some(projection) = self.dashboard_task_projections.get_mut(&task.metadata.id)
                {
                    projection.manifest = Some(Ok(Arc::new(manifest.clone())));
                }
                // A restored batch can have earlier items outside the window.
                // Keep their place available until the new gate is satisfied.
                if !waiting && manifest.answer_order.is_some() {
                    let mut gate = task.metadata.clone();
                    gate.depends_on.clone_from(&serial_predecessors);
                    waiting = !evaluate_task_dependencies(&self.state_dir, &gate).is_satisfied();
                }
            }
            if waiting {
                if let Some(key) = replacing {
                    self.detach_scheduled_task(key, task.metadata.id);
                }
                continue;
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
            if let Some(key) = replacing {
                self.active_tasks.remove(&key);
            }
            self.register_queued_task(QueuedTaskRegistration {
                reserved: replacing.is_some(),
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
        let parked = self
            .parked_launches
            .remove(&registration.task_id)
            .filter(|state| state.launch_id == registration.manifest.launch_id);
        let mut active_tab_id = registration.should_open_output.then(|| {
            self.attach_active_task_tab(
                registration.task_key,
                registration.source_tab_id,
                workflow_id.clone(),
            )
        });
        if active_tab_id.is_none()
            && let Some(tab_id) = parked.as_ref().and_then(|state| state.tab_id)
            && let Some(tab) = self.tab_mut_by_id(tab_id)
            && let MainTabKind::Task(view) = &tab.kind
            && view.task_id == registration.task_id
        {
            let mut restored = active_task_tab(
                Some(registration.task_key),
                workflow_id.clone(),
                Some(view.task_id),
            );
            restored.output = view.output.clone();
            tab.kind = MainTabKind::ActiveTask(restored);
            active_tab_id = Some(tab_id);
        }
        self.set_active_task_tab_task_id(active_tab_id, registration.task_id);
        let terminal_size = self.active_task_terminal_size_for_launch(active_tab_id);
        let mut active = ActiveTask::queued(
            registration.task_id,
            registration.task_dir,
            workflow_id.clone(),
            registration.prompt,
            active_tab_id,
            terminal_size,
            registration.detached && active_tab_id.is_none(),
        );
        active.launch_id = registration.manifest.launch_id;
        active.limit_risk_accepted = parked.is_some_and(|state| state.limit_risk_accepted);
        active.diagnostic = registration
            .manifest
            .workflow_options()
            .is_some_and(|options| options.diagnostic.is_some());
        active.serial_predecessors = registration.serial_predecessors;
        active.answer_order = registration.manifest.answer_order;
        active.reservation = registration.reserved.then_some(SlotReservation::Reserved);
        if self.selected_task_card == Some(TaskCardSelection::Recent(registration.task_id)) {
            self.selected_task_card = Some(TaskCardSelection::Active(registration.task_key));
        }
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

    fn launch_waiting(&self, task: &RecentTask) -> bool {
        let id = task.metadata.id;
        self.dashboard_task_projections.get(&id).is_some_and(|p| {
            p.git_wait.is_some()
                || (self.projected_answer_order(id).is_some()
                    && (task.metadata.status == TaskStatus::WaitingForDependencies
                        || (p.dependency_wait && self.queue_rank(id) != usize::MAX)
                        || (task.metadata.serial && !p.serial_ready)))
        })
    }

    // Promoted launches yield to ready work at a serial barrier. Ordinary
    // serial launches retain the existing FIFO behavior.
    fn promoted_waiting(&self, metadata: &TaskMetadata) -> bool {
        self.queue_rank(metadata.id) != usize::MAX
            && self
                .dashboard_task_projections
                .get(&metadata.id)
                .is_some_and(|p| p.dependency_wait || (metadata.serial && !p.serial_ready))
    }

    fn hydration_order(
        &self,
        metadata: &TaskMetadata,
        priority: LaunchPriority,
    ) -> (bool, LaunchPriority, OffsetDateTime, Uuid) {
        (
            metadata.status != TaskStatus::Queued || self.promoted_waiting(metadata),
            priority,
            metadata.created_at,
            metadata
                .parent_subtask
                .as_ref()
                .filter(|p| p.workflow.is_some() && metadata.serial)
                .map_or(metadata.id, |p| p.parent_task_id),
        )
    }

    fn durable_queued_launch_tasks_by_order(
        &self,
        mode: QueuedTaskHydrationMode,
    ) -> Vec<(LaunchPriority, RecentTask, Option<TaskKey>)> {
        let mut tasks = self
            .recent_tasks
            .iter()
            .filter(|task| {
                matches!(
                    task.metadata.status,
                    TaskStatus::Queued | TaskStatus::WaitingForDependencies
                ) && (mode == QueuedTaskHydrationMode::Live
                    || task.metadata.automation_source.is_none()
                    || task.metadata.automatic_split_recovery().is_some()
                    || task.metadata.plan_group().is_some())
                    && (!task.metadata.in_plan_group()
                        || (task.metadata.status == TaskStatus::Queued
                            && self.dashboard_task_projections.get(&task.metadata.id).is_none_or(|p| !p.dependency_wait)))
                    && self.projected_manifest_present(task)
                    && self.dashboard_task_projections.get(&task.metadata.id).is_none_or(|p| p.git_wait.is_none())
                    // A worker can exit before its last queued snapshot is replaced.
                    && !self.pending_finishes.iter().any(|finish| finish.task_id == task.metadata.id)
            })
            .filter_map(|task| {
                let id = task.metadata.id;
                let replacing = self.active_task_key_for_task_id(id);
                if let Some(key) = replacing {
                    let Some(SlotReservation::Handoff(generation)) = self.active_tasks[&key].reservation else {
                        return None;
                    };
                    if generation == self.task_dashboard_projection.published_generation() {
                        return None;
                    }
                }
                let priority = self.projected_launch_priority(id, replacing.is_some());
                Some((priority, task.clone(), replacing))
            })
            .collect::<Vec<_>>();
        tasks.sort_by_key(|(priority, task, _)| self.hydration_order(&task.metadata, *priority));
        tasks
    }

    fn make_room_for_priority(
        &mut self,
        incoming: &TaskMetadata,
        priority: LaunchPriority,
    ) -> bool {
        let incoming_order = self.hydration_order(incoming, priority);
        let candidate = self
            .active_tasks
            .iter()
            .filter_map(|(&key, active)| {
                if active.phase != ActiveTaskPhase::Queued
                    || active.worker_exited
                    || active.occupies_slot()
                    || active.stop_requested
                    || active.pending_limit_risk_confirmation.is_some()
                {
                    return None;
                }
                let metadata = self.active_task_recent_metadata(key)?;
                if !matches!(
                    metadata.status,
                    TaskStatus::Queued | TaskStatus::WaitingForDependencies
                ) {
                    return None;
                }
                let current =
                    LaunchPriority::new(active.answer_order, false, self.queue_rank(metadata.id));
                if current == LaunchPriority::Ordinary && priority == LaunchPriority::Ordinary {
                    return None;
                }
                let order = self.hydration_order(metadata, current);
                (order > incoming_order).then_some((order, key, metadata.id))
            })
            .max();
        let Some((_, key, id)) = candidate else {
            return false;
        };
        self.release_queued_slot(key, id);
        true
    }

    pub(super) fn release_queued_slot(&mut self, key: TaskKey, id: Uuid) {
        self.replace_active_task_tab(key, id);
        if self.selected_task_card == Some(TaskCardSelection::Active(key)) {
            self.selected_task_card = Some(TaskCardSelection::Recent(id));
        }
        if let Some(active) = self.active_tasks.remove(&key)
            && (active.tab_id.is_some() || active.limit_risk_accepted)
        {
            self.parked_launches.insert(
                id,
                ParkedLaunch {
                    launch_id: active.launch_id,
                    tab_id: active.tab_id,
                    limit_risk_accepted: active.limit_risk_accepted,
                },
            );
        }
    }

    fn evict_dependency_waiting_task_for_hydration(&mut self) -> Result<bool> {
        let mut candidates = Vec::new();
        for (task_key, active) in &self.active_tasks {
            if active.phase != ActiveTaskPhase::Queued
                || active.occupies_slot()
                || active.stop_requested
                || active.pending_limit_risk_confirmation.is_some()
            {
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
                self.block_scheduled_task(&store, &mut metadata)?;
                self.detach_scheduled_task(task_key, task_id);
                self.refresh_tasks();
                return Ok(true);
            }
            if evaluation.is_satisfied() {
                store.set_task_status(&mut metadata, TaskStatus::Queued)?;
                changed = true;
                continue;
            }
            self.release_queued_slot(task_key, task_id);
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
            .filter(|active| active.occupies_slot())
            .count()
    }

    pub(super) fn has_running_serial_run(&self) -> bool {
        self.active_tasks.iter().any(|(task_key, active)| {
            active.occupies_slot() && self.active_task_is_serial(*task_key)
        })
    }

    pub(super) fn active_task_is_serial(&self, task_key: TaskKey) -> bool {
        self.active_task_recent_metadata(task_key)
            .is_some_and(|metadata| metadata.serial)
    }

    // The worker has released its slot, but the owner has yet to publish
    // the next launch. A real dependency or Git wait releases exclusivity.
    fn serial_group_handoff(&self) -> bool {
        use crate::artifacts::GroupPhase;
        self.recent_tasks.iter().any(|task| {
            let m = &task.metadata;
            if !m.serial || m.status != TaskStatus::WaitingForDependencies {
                return false;
            }
            let Some(group) = m.plan_group().filter(|g| g.pause.is_none()) else {
                return false;
            };
            match group.phase {
                GroupPhase::Preparing | GroupPhase::IntegrationReady => true,
                GroupPhase::Executing => {
                    let Some(next) = m
                        .subtasks
                        .as_ref()
                        .and_then(|s| s.children.get(group.results.len()))
                    else {
                        return group.results.len() == group.outcomes.len();
                    };
                    self.recent_task(next.task_id).is_some_and(|child| {
                        match child.metadata.status {
                            TaskStatus::Completed | TaskStatus::Running => true,
                            TaskStatus::WaitingForDependencies => self
                                .dashboard_task_projections
                                .get(&next.task_id)
                                .is_some_and(|p| p.dependency_transition && p.git_wait.is_none()),
                            _ => false,
                        }
                    })
                }
                _ => false,
            }
        })
    }

    pub(super) fn next_queued_task_key(&self) -> Option<TaskKey> {
        if self.serial_group_handoff() {
            return None;
        }
        self.queued_task_keys_by_order().into_iter().find(|key| {
            self.active_tasks.get(key).is_some_and(|active| {
                active.live_answer_sender.is_none()
                    && self
                        .active_task_recent_metadata(*key)
                        .is_some_and(|m| !self.promoted_waiting(m))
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

    fn queued_task_order(
        &self,
        active: &ActiveTask,
    ) -> Option<(LaunchPriority, OffsetDateTime, Uuid)> {
        if active.phase != ActiveTaskPhase::Queued || active.worker_exited {
            return None;
        }
        let task_id = active.task_id?;
        let run = self.recent_task(task_id)?;
        (run.metadata.status == TaskStatus::Queued).then_some((
            LaunchPriority::new(
                active.answer_order,
                active.slot_reserved(),
                self.queue_rank(task_id),
            ),
            run.metadata.created_at,
            run.metadata
                .parent_subtask
                .as_ref()
                .filter(|p| p.workflow.is_some() && run.metadata.serial)
                .map_or(task_id, |p| p.parent_task_id),
        ))
    }

    fn queued_task_keys_by_order(&self) -> Vec<TaskKey> {
        let mut ordered = self
            .active_tasks
            .iter()
            .filter_map(|(task_key, active)| Some((self.queued_task_order(active)?, *task_key)))
            .collect::<Vec<_>>();
        ordered.sort_unstable();
        ordered.into_iter().map(|(_, key)| key).collect()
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
        // Serial predecessors are external delivery owners. The ordinary
        // dependency evaluation separately checks the group's sibling gate.
        if metadata.plan_member().is_some() {
            metadata.parent_subtask = None;
        }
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
                    self.block_scheduled_task(&store, &mut metadata)?;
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

        if new_metadata.in_plan_group() {
            return Ok(manifest.serial_predecessors().to_vec());
        }
        let new_order = (new_metadata.created_at, new_metadata.id);
        let mut predecessors = Vec::new();
        // Exclusivity already waits for running workers. Only FIFO launches
        // inherit predecessors from the current scheduling window.
        if manifest.answer_order.is_none() && self.queue_rank(new_metadata.id) == usize::MAX {
            for active in self.active_tasks.values() {
                let Some(active_task_id) = active.task_id else {
                    continue;
                };
                if active_task_id == new_metadata.id || active.worker_exited {
                    continue;
                }
                let Some(active_metadata) = active_task_metadata(active)? else {
                    continue;
                };
                let active_task_id = active_metadata
                    .parent_subtask
                    .as_ref()
                    .filter(|p| p.workflow.is_some())
                    .map_or(active_task_id, |p| p.parent_task_id);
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
        }
        for task in &self.recent_tasks {
            let m = &task.metadata;
            if m.serial
                && m.plan_group().is_some()
                && (m.created_at, m.id) < new_order
                && matches!(
                    m.status,
                    TaskStatus::WaitingForDependencies | TaskStatus::Running | TaskStatus::Queued
                )
            {
                predecessors.push(((m.created_at, m.id), m.id));
            }
        }
        for item in queue_order::earlier_batch_items(new_metadata, &self.recent_tasks) {
            predecessors.push(((item.created_at, item.id), item.id));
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
        let manifest = read_tui_launch_manifest(&run.task_dir);
        // A stop or retry can race the projection. Never dispatch the replacement
        // using the old launch's priority, predecessors or quota decision.
        if let Some(expected) = self.projected_manifest(run.task_id)
            && (run.metadata.status != TaskStatus::Queued
                || !matches!(&manifest, Ok(saved) if saved.launch_id == expected.launch_id))
        {
            self.release_queued_slot(task_key, run.task_id);
            self.request_workflow_refresh(false);
            return Ok(StartQueuedRunResult::LaunchChanged);
        }
        let manifest = manifest?;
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
        let (steering, subscription) = tokio::sync::watch::channel(None);
        // A provider can publish or pause a turn before streaming any output.
        // Wake the UI, which always reads the latest capability for its task.
        let mut changes = subscription.clone();
        let redraw = app_tx.clone();
        tokio::spawn(async move {
            while changes.changed().await.is_ok() {
                if redraw.send(TuiMessage::SteeringChanged).is_err() {
                    break;
                }
            }
        });
        let (live_answer_sender, live_answer_receiver) = mpsc::unbounded_channel();
        if let Some(active) = self.active_tasks.get_mut(&task_key) {
            active.cancellation_token = token.clone();
            active.reservation = None;
            active.steering = Some(subscription);
            active.live_answer_sender = Some(live_answer_sender);
        }
        let control = TaskControl {
            steering: Some(steering),
            live_automation: Some(self.live_automation.subscribe()),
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
        let fix = crate::diagnostic::origin(&run.metadata).map(|origin| {
            // Private execution IDs and transcripts belong to the source. Only
            // live questions should reach the diagnostic's active task slot.
            let (sender, mut events) = mpsc::unbounded_channel();
            let tx = tx.clone();
            tokio::spawn(async move {
                while let Some(event) = events.recv().await {
                    if matches!(
                        event,
                        TaskEvent::Harness(
                            crate::harness_adapters::HarnessStreamEvent::UserQuestion { .. }
                        )
                    ) {
                        let _ =
                            tx.send(TuiMessage::Task(TuiTaskMessage::Event { task_key, event }));
                    }
                }
            });
            let mut repair = control.clone();
            repair.event_sender = Some(sender);
            repair.steering = None;
            (origin, run.metadata.target.clone(), repair)
        });
        #[cfg(all(test, feature = "tui-harness-tests"))]
        let adapters = self.scheduler_adapters.clone();
        tokio::spawn(async move {
            let result = execute_tui_launch_manifest_with_predecessors(
                base.clone(),
                task_id,
                manifest,
                control,
                &serial_predecessors,
                #[cfg(all(test, feature = "tui-harness-tests"))]
                adapters,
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
            if let Some((origin, target, repair)) = fix
                && !repair.cancellation_token.is_cancelled()
                && !matches!(&result, Ok(outcome) if matches!(outcome.status, TaskStatus::Stopped | TaskStatus::WaitingForDependencies | TaskStatus::WaitingForUser))
                && let Err(error) = crate::task_runner::fix::finish(
                    &base,
                    task_id,
                    origin,
                    &target,
                    &repair,
                    |stage| {
                        let _ = tx.send(TuiMessage::Task(TuiTaskMessage::FixProgress {
                            task_key,
                            source: origin.source,
                            stage,
                        }));
                    },
                    &|review| {
                        let _ = tx.send(TuiMessage::Task(TuiTaskMessage::FixReview {
                            task_key,
                            review,
                        }));
                    },
                )
                .await
            {
                let _ = tx.send(TuiMessage::Task(TuiTaskMessage::Finished {
                    task_key,
                    result: Err(format!("Fix {task_id} failed: {error:#}")),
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

    pub(super) fn detach_scheduled_task(&mut self, task_key: TaskKey, task_id: Uuid) {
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
                self.block_scheduled_task(&store, &mut metadata)?;
                if let Some(task_key) = task_key {
                    self.detach_scheduled_task(task_key, task_id);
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
    let (options, harness_config, model_catalog) =
        crate::task_runner::prospective_models(&base, &metadata)?;
    let mut input = TaskCostForecastInput::new(metadata, options, harness_config, model_catalog);
    input.load_prior_calls(&store);
    Ok(Some(input))
}

/// Recreate the owning TUI from disk between handoffs. Startup recovery and
/// pending-delivery reconciliation run inside `TuiApp::new`; the caller then
/// refreshes dependency transitions and hydrates the startup window, exactly
/// as the scheduler does after a real restart. The previous app must already
/// be dropped so this recreation owns the workspace.
#[cfg(all(test, feature = "tui-harness-tests"))]
fn reopen_hydrated_owner(base: &Utf8Path, capacity: usize) -> Result<TuiApp> {
    let mut app = super::tests::test_app(base.to_owned());
    anyhow::ensure!(
        app.owns_workspace(),
        "reopened TUI does not own workspace {base}"
    );
    app.max_active_tasks = capacity;
    if app.refresh_dependency_waiting_tasks()? {
        app.refresh_tasks();
    }
    app.hydrate_queued_task_window_for_startup_restore()?;
    Ok(app)
}

/// Recreate the owner between handoffs, without dispatching a real provider.
#[cfg(all(test, feature = "tui-harness-tests"))]
pub(crate) fn assert_plan_subtask_launch(base: &Utf8Path, expected: Uuid) -> Result<()> {
    let mut app = reopen_hydrated_owner(base, 1)?;
    assert_eq!(app.active_tasks.len(), 1);
    let key = app
        .next_queued_task_key()
        .context("Expected one ready launch")?;
    assert_eq!(app.active_tasks[&key].task_id, Some(expected));
    assert!(app.evaluate_serial_predecessors(key)?);
    let task = app
        .recent_tasks
        .iter_mut()
        .find(|t| t.metadata.id == expected)
        .unwrap();
    if task.metadata.plan_member().is_some() {
        let serial = task.metadata.serial;
        task.metadata.status = TaskStatus::Completed;
        assert_eq!(app.serial_group_handoff(), serial);
    }
    Ok(())
}

/// Restart-safe variant of `assert_plan_subtask_launch` for the automatic
/// scenario: capacity above one keeps the worker limit from concealing
/// incorrectly runnable siblings, and `None` requires that no task at all is
/// dispatchable after dependency refresh and startup hydration.
#[cfg(all(test, feature = "tui-harness-tests"))]
pub(crate) fn assert_plan_subtask_launch_choice(
    base: &Utf8Path,
    expected: Option<Uuid>,
    capacity: usize,
) -> Result<()> {
    let mut app = reopen_hydrated_owner(base, capacity)?;
    if let Some(expected) = expected {
        let key = app
            .next_queued_task_key()
            .context("Expected one ready launch")?;
        assert_eq!(app.active_tasks[&key].task_id, Some(expected));
        assert!(app.evaluate_serial_predecessors(key)?);
        app.active_tasks.remove(&key);
    }
    assert!(
        app.next_queued_task_key().is_none(),
        "unexpected runnable task after restart"
    );
    Ok(())
}

/// Hold dispatch while the owning TUI prepares the workflow and its manifest.
#[cfg(all(test, feature = "tui-harness-tests"))]
pub(crate) fn prepare_tui_launch(
    base: &Utf8Path,
    input: crate::workflows::types::WorkflowInput,
    options: TaskOptions,
) -> Result<Uuid> {
    let mut app = reopen_hydrated_owner(base, 0)?;
    let (tx, _rx) = mpsc::unbounded_channel();
    let (logs, _events) = mpsc::unbounded_channel();
    app.launch_start_run(
        "plan_implement_review".into(),
        input,
        None,
        options,
        &tx,
        &logs,
    );
    if let Some(error) = app.error_message {
        bail!("{error}");
    }
    let [task] = app.recent_tasks.as_slice() else {
        bail!("expected a single prepared task");
    };
    assert_eq!(task.metadata.status, TaskStatus::Queued);
    Ok(task.metadata.id)
}

/// Recreate the owning TUI from disk without refreshing dependencies or
/// hydrating launches: startup recovery and pending-delivery reconciliation
/// inside `TuiApp::new` are the only transitions under test.
#[cfg(all(test, feature = "tui-harness-tests"))]
pub(crate) fn reopen_owning_tui(base: &Utf8Path) -> Result<()> {
    let app = super::tests::test_app(base.to_owned());
    anyhow::ensure!(
        app.owns_workspace(),
        "reopened TUI does not own workspace {base}"
    );
    Ok(())
}

/// Explicitly resume a task through a freshly reopened owning TUI. The
/// receiver stays alive for the call; capacity zero holds any follow-up
/// dispatch so the test executes the durable manifest itself.
#[cfg(all(test, feature = "tui-harness-tests"))]
pub(crate) fn resume_task_with_owning_tui(
    base: &Utf8Path,
    task_id: Uuid,
    capacity: usize,
) -> Result<()> {
    let mut app = reopen_hydrated_owner(base, capacity)?;
    let (tx, _rx) = mpsc::unbounded_channel();
    app.launch_resume_task(task_id, &tx)
}
