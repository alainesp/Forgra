use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Launch {
    pub(super) task_id: Uuid,
    // Legacy manifests lack this field. All new launches, including resumes, get a UUID.
    launch_id: Option<Uuid>,
}

#[derive(Default, PartialEq, Eq)]
pub(super) struct QueueOrder {
    ranks: BTreeMap<Uuid, (usize, Option<Uuid>)>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    promoted: Vec<Launch>,
}

fn path(base: &Utf8Path) -> Utf8PathBuf {
    forgra_root(base).join("tui-queue-order.json")
}

impl QueueOrder {
    pub(super) fn load(base: &Utf8Path) -> Result<Self> {
        let path = path(base);
        if !path.try_exists()? {
            return Ok(Self::default());
        }
        let document: Document = read_json(&path)?;
        if document.version != 1 {
            bail!(
                "unsupported queue order version {} in {path}",
                document.version
            );
        }
        let order = Self::from_launches(&document.promoted);
        if order.ranks.len() != document.promoted.len() {
            bail!("duplicate task in {path}");
        }
        Ok(order)
    }

    fn from_launches(launches: &[Launch]) -> Self {
        Self {
            ranks: launches
                .iter()
                .enumerate()
                .map(|(rank, launch)| (launch.task_id, (rank, launch.launch_id)))
                .collect(),
        }
    }
}

fn metadata_input_value(metadata: &TaskMetadata) -> Option<&serde_json::Value> {
    metadata
        .input
        .as_ref()
        .and_then(|input| input.input.as_ref())
}

pub(super) fn serial_for_each_batch_id(metadata: &TaskMetadata) -> Option<&str> {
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

pub(super) fn earlier_batch_items<'a>(
    metadata: &'a TaskMetadata,
    tasks: &'a [RecentTask],
) -> impl Iterator<Item = &'a TaskMetadata> {
    let batch = serial_for_each_batch_id(metadata);
    tasks
        .iter()
        .map(|task| &task.metadata)
        .filter(move |other| {
            batch.is_some()
                && (other.created_at, other.id) < (metadata.created_at, metadata.id)
                && serial_for_each_batch_id(other) == batch
        })
}

impl TuiApp {
    pub(super) fn projected_manifest(&self, id: Uuid) -> Option<&TuiLaunchManifest> {
        self.dashboard_task_projections
            .get(&id)?
            .manifest
            .as_ref()?
            .as_deref()
            .ok()
    }

    // Entries expire independently as their manifests disappear or change.
    // Compact stale entries on the next move, never during a repaint.
    pub(super) fn queue_rank(&self, id: Uuid) -> usize {
        self.queue_order
            .ranks
            .get(&id)
            .filter(|(_, launch_id)| {
                self.projected_manifest(id)
                    .is_some_and(|m| m.launch_id == *launch_id)
            })
            .map_or(usize::MAX, |(rank, _)| *rank)
    }

    pub(super) fn queued_launch(&self, task: &RecentTask) -> Option<Launch> {
        let metadata = &task.metadata;
        if !matches!(
            metadata.status,
            TaskStatus::Queued | TaskStatus::WaitingForDependencies
        ) || !matches!(metadata.kind, TaskKind::Workflow)
            || self
                .pending_finishes
                .iter()
                .any(|f| f.task_id == metadata.id)
        {
            return None;
        }
        let manifest = self.projected_manifest(metadata.id)?;
        if let crate::launch_manifest::TuiLaunchOperation::Start { workflow_id, .. } =
            &manifest.operation
            && workflow_id != &metadata.workflow_id
        {
            return None;
        }
        Some(Launch {
            task_id: metadata.id,
            launch_id: manifest.launch_id,
        })
    }

    pub(super) fn movable_launch(&self, task: &RecentTask) -> Option<Launch> {
        if task.metadata.in_plan_group() && task.metadata.status != TaskStatus::Queued {
            return None;
        }
        if !self.owns_workspace()
            || self.active_tasks.values().any(|active| {
                active.task_id == Some(task.metadata.id)
                    && (active.phase != ActiveTaskPhase::Queued
                        || active.live_answer_sender.is_some()
                        || active.stop_requested
                        || active.worker_exited)
            })
        {
            return None;
        }
        self.queued_launch(task)
    }

    pub(super) fn validate_queued_launch(&self, task: &RecentTask) -> Result<Launch> {
        let id = task.metadata.id;
        let base = task_base_from_task_dir(&task.task_dir, id)?;
        let store = ArtifactStore::open(&base, id)?;
        let metadata = store.read_metadata()?;
        let saved = read_tui_launch_manifest(&task.task_dir)?;
        if metadata.id != id
            || metadata.status != task.metadata.status
            || !matches!(metadata.kind, TaskKind::Workflow)
            || metadata.workflow_id != task.metadata.workflow_id
            || metadata.created_at != task.metadata.created_at
            || metadata.depends_on != task.metadata.depends_on
            || metadata.serial != task.metadata.serial
            || serial_for_each_batch_id(&metadata) != serial_for_each_batch_id(&task.metadata)
            || serde_json::to_value(&saved)? != serde_json::to_value(self.projected_manifest(id))?
        {
            bail!("queued launch {id} changed, refresh and try again");
        }
        Ok(Launch {
            task_id: id,
            launch_id: saved.launch_id,
        })
    }

    fn prerequisite_order(
        &self,
        selected: Uuid,
        queued: &BTreeMap<Uuid, &RecentTask>,
    ) -> Result<Vec<Uuid>> {
        let mut pending = vec![selected];
        let mut edges = BTreeMap::new();
        while let Some(id) = pending.pop() {
            if edges.contains_key(&id) {
                continue;
            }
            let metadata = &queued[&id].metadata;
            let manifest = self
                .projected_manifest(id)
                .context("missing queued launch")?;
            let mut dependencies = metadata
                .depends_on
                .iter()
                .chain(manifest.serial_predecessors())
                .copied()
                .collect::<BTreeSet<_>>();
            if serial_for_each_batch_id(metadata).is_some() {
                dependencies
                    .extend(earlier_batch_items(metadata, &self.recent_tasks).map(|m| m.id));
            }
            dependencies.retain(|dep| queued.contains_key(dep));
            pending.extend(dependencies.iter().copied());
            edges.insert(id, dependencies);
        }

        // Stable topological order. A newly eligible prerequisite competes
        // with the remaining roots using the current queue, including past moves.
        let mut order = Vec::new();
        while !edges.is_empty() {
            let id = edges
                .iter()
                .filter(|(_, deps)| deps.is_empty())
                .map(|(&id, _)| id)
                .min_by_key(|&id| {
                    (
                        self.projected_launch_priority(id, false),
                        queued[&id].metadata.created_at,
                        id,
                    )
                })
                .context("cycle in queued prerequisites")?;
            edges.remove(&id);
            for deps in edges.values_mut() {
                deps.remove(&id);
            }
            order.push(id);
        }
        // Display the requested card first. Launch readiness is checked separately.
        order.rotate_right(1);
        Ok(order)
    }

    pub(super) fn promote_launch(
        &mut self,
        launch: Launch,
        displayed: &[Uuid],
    ) -> Result<Option<usize>> {
        let mut queued = BTreeMap::new();
        let mut current = Vec::new();
        for task in &self.recent_tasks {
            if let Some(key) = self.queued_launch(task) {
                // The first visible card can still be behind an answered launch.
                // A slot already reserved for an answer is outside the free queue.
                current.push((
                    self.projected_launch_priority(key.task_id, false),
                    task.metadata.created_at,
                    key,
                ));
                if self.movable_launch(task).is_some() {
                    queued.insert(key.task_id, task);
                }
            }
        }
        if !queued.contains_key(&launch.task_id)
            || !current.iter().any(|(_, _, key)| *key == launch)
        {
            bail!("selected launch is no longer queued");
        }
        current.sort_by_key(|&(priority, created, key)| (priority, created, key.task_id));
        let current: Vec<_> = current.into_iter().map(|(_, _, key)| key).collect();
        let ids = self.prerequisite_order(launch.task_id, &queued)?;
        let mut promoted = Vec::new();
        let mut locks = Vec::new();
        for &id in &ids {
            let task = queued[&id];
            let base = task_base_from_task_dir(&task.task_dir, id)?;
            let store = ArtifactStore::open(&base, id)?;
            locks.push(
                store
                    .try_acquire_execution_lock()?
                    .context("queued launch is busy")?,
            );
            let metadata = store.read_metadata()?;
            let saved = read_tui_launch_manifest(&task.task_dir)?;
            if metadata.id != id
                || metadata.status != task.metadata.status
                || !matches!(metadata.kind, TaskKind::Workflow)
                || metadata.workflow_id != task.metadata.workflow_id
                || metadata.created_at != task.metadata.created_at
                || metadata.depends_on != task.metadata.depends_on
                || metadata.serial != task.metadata.serial
                || serial_for_each_batch_id(&metadata) != serial_for_each_batch_id(&task.metadata)
                || serde_json::to_value(&saved)?
                    != serde_json::to_value(self.projected_manifest(id))?
            {
                bail!("queued launch {id} changed, refresh and try again");
            }
            promoted.push(Launch {
                task_id: id,
                launch_id: saved.launch_id,
            });
        }
        if displayed.starts_with(&ids) && current.starts_with(&promoted) {
            return Ok(None);
        }
        if QueueOrder::load(&self.state_dir)? != self.queue_order {
            bail!("saved queue order changed, reopen the workspace");
        }
        let moved = ids.iter().copied().collect::<BTreeSet<_>>();
        promoted.extend(current.into_iter().filter(|key| {
            !moved.contains(&key.task_id) && self.queue_rank(key.task_id) != usize::MAX
        }));
        let document = Document {
            version: 1,
            promoted,
        };
        write_json(path(&self.state_dir), &document)?;
        self.queue_order = QueueOrder::from_launches(&document.promoted);
        Ok(Some(ids.len() - 1))
    }
}
