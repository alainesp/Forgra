use anyhow::{Context, Result, bail, ensure};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use uuid::Uuid;

use crate::artifacts::{
    ArtifactStore, StepStatus, TaskMetadata, TaskStatus, read_json, read_task_for_scan,
    task_metadata_path, task_root, tasks_root, write_json,
};
use crate::git::GitRepo;
use crate::queue::QueueStore;
use crate::task_delivery::{delivery_queue_item_matches, delivery_queue_status_is_outstanding};
use crate::task_dependencies::EffectivePrerequisites;
use crate::task_runner::{TaskControl, is_git_tool_step, send_run_started};

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub(crate) struct Deferred(pub String);

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct Owner {
    workspace: Utf8PathBuf,
    task: Uuid,
    attempt: Uuid,
    queue_item: Option<Uuid>,
    previous_commit: Option<(String, time::OffsetDateTime)>,
    cancelled: bool,
}

fn commit(m: &TaskMetadata) -> Option<(String, time::OffsetDateTime)> {
    m.git_commit
        .as_ref()
        .map(|c| (c.sha.clone(), c.committed_at))
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct Ledger {
    version: u32,
    migrated: Vec<Utf8PathBuf>,
    owners: Vec<Owner>,
}

struct Gate {
    root: Utf8PathBuf,
    workspace: Utf8PathBuf,
}

fn required_repo_for_target(target: &Utf8Path) -> Result<GitRepo> {
    let mut candidate = target.to_path_buf();
    loop {
        if let Some(repo) = GitRepo::discover(&candidate)? {
            return Ok(repo);
        }
        let Some(parent) = candidate.parent() else {
            break;
        };
        if parent == candidate {
            break;
        }
        candidate = parent.to_path_buf();
    }
    bail!("target '{}' is not a git repository", target)
}

impl Gate {
    fn new(base: &Utf8Path, target: &Utf8Path) -> Result<Self> {
        let repo = required_repo_for_target(target)?;
        Ok(Self {
            root: repo.root.canonicalize_utf8()?,
            workspace: base.canonicalize_utf8()?,
        })
    }

    // Git discovery and migration scans must run outside this transaction.
    fn update<T>(&self, action: impl FnOnce(&mut Ledger) -> Result<T>) -> Result<T> {
        let dir = self.root.join(".forgra");
        fs::create_dir_all(&dir)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join("delivery-gate.lock"))?;
        lock.lock()?;
        let path = dir.join("delivery-gate.json");
        let mut ledger: Ledger = if path.try_exists()? {
            read_json(&path)?
        } else {
            Ledger {
                version: 1,
                migrated: vec![],
                owners: vec![],
            }
        };
        ensure!(
            ledger.version == 1,
            "unsupported checkout coordination record {path}"
        );
        let old = ledger.clone();
        let result = action(&mut ledger)?;
        if ledger != old {
            write_json(path, &ledger)?;
        }
        Ok(result)
    }

    fn owner(&self, m: &TaskMetadata) -> Owner {
        Owner {
            workspace: self.workspace.clone(),
            task: m.id,
            attempt: Uuid::new_v4(),
            previous_commit: commit(m),
            queue_item: None,
            cancelled: false,
        }
    }

    fn contains_target(&self, target: &Utf8Path) -> Result<bool> {
        // Resolve aliases before filtering. For a deleted target, only its
        // containing checkout needs to fail closed on discovery.
        for path in target.ancestors() {
            if path.try_exists()? {
                if !path.canonicalize_utf8()?.starts_with(&self.root) {
                    return Ok(false);
                }
                break;
            }
        }
        Ok(required_repo_for_target(target)?.root.canonicalize_utf8()? == self.root)
    }

    fn migrate(&self, base: &Utf8Path) -> Result<()> {
        if self.update(|l| Ok(l.migrated.contains(&self.workspace)))? {
            return Ok(());
        }
        let items = QueueStore::new(base.to_owned())
            .list_items_for_drain()
            .context("reading queue while discovering checkout owners")?;
        let mut candidates = vec![];
        let dir = tasks_root(base);
        if dir.try_exists()? {
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let Ok(id) = entry.file_name().to_string_lossy().parse::<Uuid>() else {
                    continue;
                };
                if !entry.file_type()?.is_dir() {
                    continue;
                }
                let pending = items.iter().find(|i| {
                    delivery_queue_item_matches(i, id)
                        && delivery_queue_status_is_outstanding(i.status)
                });
                let metadata_path = task_metadata_path(&task_root(base, id));
                if !metadata_path.try_exists()? {
                    continue;
                }
                // An unrelated inactive task can have a malformed launch manifest.
                // Validate the complete execution record only for prospective blockers.
                let m: TaskMetadata = match read_task_for_scan(&metadata_path) {
                    Ok(m) => m,
                    Err(error) if error.is::<crate::artifacts::UnsupportedRecord>() => {
                        if pending.is_some()
                            && GitRepo::require(base)?.root.canonicalize_utf8()? == self.root
                        {
                            candidates.push(Owner {
                                workspace: self.workspace.clone(),
                                task: id,
                                attempt: Uuid::new_v4(),
                                queue_item: pending.map(|i| i.id),
                                previous_commit: None,
                                cancelled: false,
                            });
                        }
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                if m.parent_subtask.is_some() {
                    continue;
                }
                let active = preparing(&m, &items);
                if (active
                    || (m.git_commit.is_none()
                        && (pending.is_some() || m.status == TaskStatus::CompletedPendingDelivery)))
                    && self.contains_target(&m.target)?
                {
                    let current = ArtifactStore::open(base, id)?.read_metadata()?;
                    ensure!(
                        current.id == id,
                        "delivery owner identity mismatch for {id}"
                    );
                    candidates.push(Owner {
                        queue_item: pending.map(|i| i.id),
                        ..self.owner(&m)
                    });
                }
            }
        }
        // Queue delivery is rooted at the workspace checkout. A missing
        // record cannot supply a target, so retain ownership there until
        // cancellation and explicit orphan verification.
        for item in &items {
            if delivery_queue_status_is_outstanding(item.status)
                && let Some(task) = crate::task_delivery::delivery_queue_item_task_id(item)
                && (!task_root(base, task).try_exists()?
                    || !task_metadata_path(&task_root(base, task)).try_exists()?)
                && GitRepo::require(base)?.root.canonicalize_utf8()? == self.root
            {
                candidates.push(Owner {
                    workspace: self.workspace.clone(),
                    task,
                    attempt: Uuid::new_v4(),
                    queue_item: Some(item.id),
                    previous_commit: None,
                    cancelled: false,
                });
            }
        }
        self.update(|l| {
            if !l.migrated.contains(&self.workspace) {
                for candidate in candidates {
                    if !l
                        .owners
                        .iter()
                        .any(|o| o.workspace == self.workspace && o.task == candidate.task)
                    {
                        l.owners.push(candidate);
                    }
                }
                l.migrated.push(self.workspace.clone());
            }
            Ok(())
        })
    }
}

fn preparing(m: &TaskMetadata, items: &[crate::queue::QueueItem]) -> bool {
    // The preflight marker is consumed before implementation starts. The
    // originating queue item remains the durable link during tests and review.
    if m.parent_subtask.is_none()
        && m.git_commit.is_none()
        && matches!(
            m.status,
            TaskStatus::Queued
                | TaskStatus::Running
                | TaskStatus::WaitingForUser
                | TaskStatus::WaitingForDependencies
        )
        && items.iter().any(|i| {
            i.status == crate::queue::QueueItemStatus::Reworked
                && delivery_queue_item_matches(i, m.id)
        })
    {
        return true;
    }
    m.parent_subtask.is_none()
        && m.steps.iter().any(|s| {
            (matches!(s.status, StepStatus::Running | StepStatus::WaitingForUser)
                && m.graph.as_ref().is_some_and(|g| is_git_tool_step(g, &s.id)))
                || (s.retry_state.delivery_rework_execution.is_some()
                    && m.status != TaskStatus::Completed)
        })
}

// Capture legacy work before crash recovery rewrites a running step as failed.
pub(crate) fn reconcile(
    base: &Utf8Path,
    m: &TaskMetadata,
    items: &[crate::queue::QueueItem],
) -> Result<()> {
    if preparing(m, items)
        || (m.parent_subtask.is_none()
            && m.git_commit.is_none()
            && (m.status == TaskStatus::CompletedPendingDelivery
                || items.iter().any(|i| {
                    delivery_queue_item_matches(i, m.id)
                        && delivery_queue_status_is_outstanding(i.status)
                })))
    {
        ensure!(
            m.target.try_exists()?,
            "task target '{}' no longer exists",
            m.target
        );
        Gate::new(base, &m.target)?.migrate(base)?;
    }
    Ok(())
}

pub(crate) fn register(base: &Utf8Path, m: &TaskMetadata) -> Result<()> {
    let gate = Gate::new(base, &m.target)?;
    gate.update(|l| {
        l.owners
            .retain(|o| !(o.workspace == gate.workspace && o.task == m.id && o.cancelled));
        if !l
            .owners
            .iter()
            .any(|o| o.workspace == gate.workspace && o.task == m.id)
        {
            l.owners.push(gate.owner(m));
        }
        Ok(())
    })
}

pub(crate) fn bind_item(base: &Utf8Path, m: &TaskMetadata, item: Uuid) -> Result<()> {
    let gate = Gate::new(base, &m.target)?;
    gate.update(|l| {
        l.owners
            .retain(|o| o.workspace != gate.workspace || o.task != m.id);
        l.owners.push(Owner {
            queue_item: Some(item),
            ..gate.owner(m)
        });
        Ok(())
    })
}

pub(crate) fn finish_item(
    base: &Utf8Path,
    m: &TaskMetadata,
    item: Uuid,
    cancelled: bool,
) -> Result<()> {
    let gate = Gate::new(base, &m.target)?;
    gate.update(|l| {
        if let Some(owner) = l
            .owners
            .iter_mut()
            .find(|o| o.workspace == gate.workspace && o.task == m.id)
        {
            if owner.queue_item != Some(item) {
                return Ok(());
            }
            if cancelled {
                owner.cancelled = true;
            } else {
                ensure!(
                    m.git_commit.is_some() && commit(m) != owner.previous_commit,
                    "missing new delivery evidence"
                );
                l.owners
                    .retain(|o| o.workspace != gate.workspace || o.task != m.id);
            }
        } else if cancelled {
            l.owners.push(Owner {
                cancelled: true,
                queue_item: Some(item),
                ..gate.owner(m)
            });
        }
        Ok(())
    })
}

pub(crate) fn finish(base: &Utf8Path, m: &TaskMetadata, cancelled: bool) -> Result<()> {
    let gate = Gate::new(base, &m.target)?;
    gate.update(|l| {
        l.owners
            .retain(|o| o.workspace != gate.workspace || o.task != m.id);
        if cancelled {
            l.owners.push(Owner {
                cancelled: true,
                ..gate.owner(m)
            });
        }
        Ok(())
    })
}

fn has_record(base: &Utf8Path, m: &TaskMetadata, cancelled: bool) -> Result<bool> {
    let gate = Gate::new(base, &m.target)?;
    gate.update(|l| {
        Ok(l.owners
            .iter()
            .any(|o| o.workspace == gate.workspace && o.task == m.id && o.cancelled == cancelled))
    })
}
pub(crate) fn owns(base: &Utf8Path, m: &TaskMetadata) -> Result<bool> {
    Gate::new(base, &m.target)?.migrate(base)?;
    has_record(base, m, false)
}
pub(crate) fn cancelled(base: &Utf8Path, m: &TaskMetadata) -> Result<bool> {
    has_record(base, m, true)
}

pub(crate) fn check_snapshot(base: &Utf8Path, target: &Utf8Path) -> Result<()> {
    Gate::new(base, target)
        .and_then(|gate| snapshot(&gate, base, None))
        .map(|_| ())
        .map_err(|error| Deferred(format!("{error:#}")).into())
}

pub(crate) fn preflight(
    base: &Utf8Path,
    task: &TaskMetadata,
    prerequisites: &EffectivePrerequisites,
) -> Result<()> {
    Gate::new(base, &task.target)
        .and_then(|gate| snapshot(&gate, base, None)?.admit_task(base, task, prerequisites))
        .map_err(|error| Deferred(format!("{error:#}")).into())
}

#[cfg(test)]
pub(crate) fn live_owner_ids(base: &Utf8Path, target: &Utf8Path) -> Result<Vec<Uuid>> {
    let gate = Gate::new(base, target)?;
    Ok(snapshot(&gate, base, None)?
        .owners
        .into_iter()
        .map(|owner| owner.task)
        .collect())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AdmissionOwner {
    pub(crate) workspace: Utf8PathBuf,
    pub(crate) task: Uuid,
}

impl AdmissionOwner {
    fn from_owner(owner: &Owner) -> Self {
        Self {
            workspace: owner.workspace.clone(),
            task: owner.task,
        }
    }

    fn label(&self) -> String {
        format!("{} ({})", self.task, self.workspace)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct AdmissionDecision {
    pub(crate) diagnostic_owners: Vec<AdmissionOwner>,
    pub(crate) prerequisite_owners: Vec<AdmissionOwner>,
}

#[cfg(test)]
impl AdmissionDecision {
    fn is_admitted(&self) -> bool {
        self.diagnostic_owners.is_empty() && self.prerequisite_owners.is_empty()
    }
}

pub(crate) fn decide_admission(
    candidate: Uuid,
    prerequisites: &EffectivePrerequisites,
    diagnostic: Option<crate::diagnostic::Origin>,
    owners: &[AdmissionOwner],
) -> AdmissionDecision {
    debug_assert_eq!(candidate, prerequisites.task_id());
    let owners = owners.iter().filter(|owner| owner.task != candidate);
    if let Some(origin) = diagnostic {
        let mut decision = AdmissionDecision::default();
        for owner in owners {
            if owner.task == origin.source || Some(owner.task) == origin.blocker {
                decision.diagnostic_owners.push(owner.clone());
            } else if prerequisites.contains(owner.task) {
                decision.prerequisite_owners.push(owner.clone());
            }
        }
        decision
    } else {
        AdmissionDecision {
            diagnostic_owners: Vec::new(),
            prerequisite_owners: owners
                .filter(|owner| prerequisites.contains(owner.task))
                .cloned()
                .collect(),
        }
    }
}

fn relevant_labels(owners: &[AdmissionOwner]) -> String {
    owners
        .iter()
        .map(AdmissionOwner::label)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Failed target lookups are retried after this fallback interval so a
/// target created later is eventually found without rediscovering every tick.
const TARGET_NEGATIVE_TTL: std::time::Duration = std::time::Duration::from_secs(5);
const TARGET_CACHE_LIMIT: usize = 512;

#[derive(Clone)]
enum CachedTargetRoot {
    Resolved(Utf8PathBuf),
    Missing(std::time::Instant),
    Failed(std::time::Instant, String),
}

/// Display-projection cache. Ownership snapshots are rebuilt per load (fresh
/// ledger reads, no Git spawns); only target-root discovery is cached.
/// Actual admission decisions never use this cache.
#[derive(Clone, Default)]
pub(crate) struct Projection {
    snapshots: std::collections::BTreeMap<Utf8PathBuf, Result<Snapshot, String>>,
    roots: std::collections::BTreeMap<Utf8PathBuf, CachedTargetRoot>,
}

impl std::fmt::Debug for Projection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Projection")
            .field("snapshots", &self.snapshots.len())
            .field("roots", &self.roots.len())
            .finish()
    }
}

impl Projection {
    /// Start a new dashboard load: keep discovered roots, drop snapshots so
    /// ownership is re-read from the ledger.
    pub(crate) fn begin_load(&mut self) {
        self.snapshots.clear();
    }

    /// Focus gain and explicit refresh retry failed target discovery without
    /// abandoning roots that already resolved.
    pub(crate) fn retry_failed_targets(&mut self) {
        self.roots
            .retain(|_, cached| matches!(cached, CachedTargetRoot::Resolved(_)));
    }

    pub(crate) fn wait_with_prerequisites(
        &mut self,
        base: &Utf8Path,
        m: &TaskMetadata,
        prerequisites: &EffectivePrerequisites,
    ) -> Option<String> {
        if !self.snapshots.contains_key(&m.target) {
            let projected = self
                .project_target_cached(base, &m.target)
                .map_err(|e| format!("{e:#}"));
            self.snapshots.insert(m.target.clone(), projected);
        }
        let result = &self.snapshots[&m.target];
        match result {
            Ok(snapshot) => snapshot
                .admit_task(base, m, prerequisites)
                .err()
                .map(|e| e.to_string()),
            Err(error) => Some(error.clone()),
        }
    }

    fn project_target_cached(&mut self, base: &Utf8Path, target: &Utf8Path) -> Result<Snapshot> {
        let now = std::time::Instant::now();
        let root = match self.roots.get(target) {
            Some(CachedTargetRoot::Resolved(root)) => Some(root.clone()),
            Some(CachedTargetRoot::Missing(since))
                if now.duration_since(*since) < TARGET_NEGATIVE_TTL =>
            {
                None
            }
            Some(CachedTargetRoot::Failed(since, error))
                if now.duration_since(*since) < TARGET_NEGATIVE_TTL =>
            {
                return Err(anyhow::anyhow!(error.clone()));
            }
            _ => {
                let discovered = GitRepo::discover(target);
                if self.roots.len() >= TARGET_CACHE_LIMIT {
                    self.roots
                        .retain(|_, cached| matches!(cached, CachedTargetRoot::Resolved(_)));
                }
                match discovered {
                    Ok(Some(repo)) => {
                        let root = repo.root.canonicalize_utf8()?;
                        self.roots.insert(
                            target.to_path_buf(),
                            CachedTargetRoot::Resolved(root.clone()),
                        );
                        Some(root)
                    }
                    Ok(None) => {
                        self.roots
                            .insert(target.to_path_buf(), CachedTargetRoot::Missing(now));
                        None
                    }
                    Err(error) => {
                        let message = format!("{error:#}");
                        self.roots.insert(
                            target.to_path_buf(),
                            CachedTargetRoot::Failed(now, message.clone()),
                        );
                        return Err(anyhow::anyhow!(message));
                    }
                }
            }
        };
        let Some(root) = root else {
            // Invalid targets are diagnosed by the runner before execution.
            return Ok(Snapshot::default());
        };
        let gate = Gate {
            root,
            workspace: base.canonicalize_utf8()?,
        };
        snapshot(&gate, base, None)
    }
}

#[derive(Default, Clone)]
struct Snapshot {
    workspace: Utf8PathBuf,
    owners: Vec<AdmissionOwner>,
}

impl Snapshot {
    fn admit_task(
        &self,
        base: &Utf8Path,
        task: &TaskMetadata,
        prerequisites: &EffectivePrerequisites,
    ) -> Result<()> {
        let diagnostic = crate::diagnostic::origin(task);
        let decision = decide_admission(task.id, prerequisites, diagnostic, &self.owners);
        if let Some(origin) = diagnostic {
            crate::diagnostic::validate_graph(task)?;
            let (source, _) = origin.validate(base, &task.target)?;
            if !decision.diagnostic_owners.is_empty() {
                validate_diagnostic_owners(
                    base,
                    task,
                    origin,
                    &source,
                    &self.workspace,
                    &decision.diagnostic_owners,
                )?;
            }
        }
        ensure!(
            decision.prerequisite_owners.is_empty(),
            "Waiting for Git commit {}. Drain the owning queue, resume or stop the task, or use task release-orphan for a missing task.",
            relevant_labels(&decision.prerequisite_owners)
        );
        Ok(())
    }
}

fn validate_diagnostic_owners(
    base: &Utf8Path,
    task: &TaskMetadata,
    origin: crate::diagnostic::Origin,
    source: &TaskMetadata,
    workspace: &Utf8Path,
    owners: &[AdmissionOwner],
) -> Result<()> {
    let local = owners
        .iter()
        .filter(|owner| owner.workspace == workspace)
        .map(|owner| owner.task)
        .collect::<Vec<_>>();
    ensure!(
        local.len() == owners.len()
            && local
                .iter()
                .all(|id| *id == origin.source || Some(*id) == origin.blocker),
        "Waiting for Git commit {}",
        relevant_labels(owners)
    );
    if let Some(id) = origin.blocker
        && local.contains(&id)
    {
        let blocker = ArtifactStore::open(base, id)?.read_metadata()?;
        ensure!(
            blocker.id == id
                && blocker.target == task.target
                && crate::task_dependencies::evaluate_task_dependencies(base, source)
                    .dependencies
                    .iter()
                    .any(|dep| dep.task_id == id
                        && matches!(
                            dep.state,
                            crate::task_dependencies::TaskDependencyState::Problem(_)
                        )),
            "Direct blocker changed for {}",
            source.id
        );
    }
    Ok(())
}

fn snapshot(
    gate: &Gate,
    base: &Utf8Path,
    admission: Option<(&TaskMetadata, Option<Uuid>, &EffectivePrerequisites)>,
) -> Result<Snapshot> {
    gate.migrate(base)?;
    // Recover the interval between saving a commit and removing its blocker.
    let snapshot = gate.update(|l| Ok(l.owners.clone()))?;
    let mut delivered = vec![];
    for o in snapshot.iter().filter(|o| !o.cancelled) {
        let Ok(store) = ArtifactStore::open(&o.workspace, o.task) else {
            continue;
        };
        let Ok(m) = store.read_metadata() else {
            continue;
        };
        if let Some(id) = o.queue_item {
            let queue = QueueStore::new(o.workspace.clone());
            let cancelled = || {
                queue.read_item(id).is_ok_and(|item| {
                    item.status == crate::queue::QueueItemStatus::Cancelled
                        && item.cancelled_by_user
                        && delivery_queue_item_matches(&item, o.task)
                })
            };
            if m.id == o.task && cancelled() {
                // A no-change retry can retire its stale item before publishing
                // completion. Its execution still owns the checkout until then.
                let Some(_execution) = store.try_acquire_execution_lock()? else {
                    continue;
                };
                // Retry binds before publishing Pending. Recheck under its lock
                // so the old Cancelled record cannot retire the new attempt.
                let _enqueue = queue.acquire_task_delivery_enqueue_lock()?;
                if cancelled() {
                    gate.update(|ledger| {
                        if let Some(current) =
                            ledger.owners.iter_mut().find(|c| c.attempt == o.attempt)
                        {
                            current.cancelled = true;
                        }
                        Ok(())
                    })?;
                }
                continue;
            }
        }
        let recorded = if o.queue_item.is_some() && m.git_commit.is_some() {
            commit(&m) != o.previous_commit
        } else if m.status == TaskStatus::Completed && has_patch(&store).is_ok_and(|patch| !patch) {
            // A rework can complete without a replacement patch. Its former
            // delivery remains bound until completion or the next enqueue.
            o.queue_item.is_none_or(|id| {
                QueueStore::new(o.workspace.clone())
                    .read_item(id)
                    .is_ok_and(|item| {
                        matches!(
                            item.status,
                            crate::queue::QueueItemStatus::Reworked
                                | crate::queue::QueueItemStatus::Cancelled
                        ) && delivery_queue_item_matches(&item, o.task)
                    })
            })
        } else {
            false
        };
        if recorded && m.id == o.task {
            delivered.push(o.attempt);
        }
    }
    gate.update(|l| {
        l.owners.retain(|o| !delivered.contains(&o.attempt));
        let result = Snapshot {
            workspace: gate.workspace.clone(),
            owners: l
                .owners
                .iter()
                .filter(|o| !o.cancelled)
                .map(AdmissionOwner::from_owner)
                .collect(),
        };
        // Rotate the attempt so a concurrent snapshot cannot retire the new
        // execution using evidence read before admission. Only outstanding
        // queue work can carry over to the new execution.
        if let Some((task, pending, prerequisites)) = admission {
            result.admit_task(base, task, prerequisites)?;
            if let Some(owner) = l
                .owners
                .iter_mut()
                .find(|o| o.task == task.id && o.workspace == gate.workspace)
            {
                *owner = Owner {
                    queue_item: pending,
                    ..gate.owner(task)
                };
            }
        }
        Ok(result)
    })
}

pub(crate) fn admit(store: &ArtifactStore, m: &TaskMetadata, control: &TaskControl) -> Result<()> {
    let prerequisites = EffectivePrerequisites::durable(m);
    admit_with_prerequisites(store, m, control, &prerequisites)
}

pub(crate) fn admit_with_prerequisites(
    store: &ArtifactStore,
    m: &TaskMetadata,
    control: &TaskControl,
    prerequisites: &EffectivePrerequisites,
) -> Result<()> {
    debug_assert_eq!(m.id, prerequisites.task_id());
    let base = store.storage_base()?;
    Gate::new(&base, &m.target)
        .and_then(|gate| {
            // The caller holds the execution lock. Synchronize with a claim
            // already past its probe and reject metadata read before a commit.
            let queue = QueueStore::new(base.clone());
            let pending = {
                let _claim = queue.acquire_task_delivery_enqueue_lock()?;
                let items = queue
                    .list_items_for_drain()
                    .context("reading queue for checkout admission")?;
                let mut deliveries = items.iter().filter(|item| {
                    delivery_queue_item_matches(item, m.id)
                        && delivery_queue_status_is_outstanding(item.status)
                });
                let pending = deliveries.next();
                ensure!(
                    deliveries.next().is_none()
                        && pending.is_none_or(
                            |item| item.status != crate::queue::QueueItemStatus::Running
                        )
                        && commit(&store.read_metadata()?) == commit(m),
                    "delivery in progress or changed for task {}",
                    m.id
                );
                pending.map(|item| item.id)
            };
            snapshot(&gate, &base, Some((m, pending, prerequisites)))
        })
        .map_err(|error| Deferred(format!("{error:#}")))
        .with_context(|| {
            format!(
                "launch deferred for {}. Retry with forgra task resume {}",
                m.id, m.id
            )
        })?;
    send_run_started(control, m.id, store.root().to_owned());
    Ok(())
}

pub(crate) fn has_patch(store: &ArtifactStore) -> Result<bool> {
    let path = store.final_patch_path();
    if !path.try_exists()? {
        return Ok(false);
    }
    let file = fs::metadata(&path)?;
    ensure!(file.is_file(), "invalid final patch {path}");
    Ok(file.len() > 0)
}

fn ensure_idle(base: &Utf8Path, id: Uuid) -> Result<()> {
    let queue = QueueStore::new(base.to_owned());
    ensure!(
        !queue
            .list_items_for_drain()?
            .iter()
            .any(|i| delivery_queue_item_matches(i, id)
                && delivery_queue_status_is_outstanding(i.status)),
        "outstanding delivery for {id}, use forgra queue cancel"
    );
    Ok(())
}

pub(crate) fn stop_if_owner(base: &Utf8Path, id: Uuid) -> Result<()> {
    let m = ArtifactStore::open(base, id)?.read_metadata()?;
    if GitRepo::discover(&m.target)?.is_some() && owns(base, &m)? {
        stop(base, id)?;
    }
    Ok(())
}

pub(crate) fn stop(base: &Utf8Path, id: Uuid) -> Result<()> {
    let store = ArtifactStore::find_from(base, id)?;
    let _lock = store.acquire_execution_lock()?;
    let mut m = store.read_metadata()?;
    let _enqueue = QueueStore::new(base.to_owned()).acquire_task_delivery_enqueue_lock()?;
    ensure_idle(base, id)?;
    ensure!(owns(base, &m)?, "task {id} does not own a checkout pause");
    crate::launch_manifest::remove_tui_launch_manifest(store.root())?;
    store.set_task_status(&mut m, TaskStatus::Stopped)?;
    finish(base, &m, true)
}

pub(crate) fn release_orphan(base: &Utf8Path, id: Uuid) -> Result<()> {
    let gate = Gate::new(base, base)?;
    let owner = gate.update(|l| {
        l.owners
            .iter()
            .find(|o| o.task == id && !o.cancelled)
            .cloned()
            .context("no such checkout blocker")
    })?;
    ensure!(
        owner.workspace.canonicalize_utf8()? == owner.workspace
            && tasks_root(&owner.workspace).is_dir(),
        "cannot verify owning workspace"
    );
    let _lease = ArtifactStore::try_workspace_execution_lease(&owner.workspace, id)?
        .context("execution owner still live")?;
    let _enqueue = QueueStore::new(owner.workspace.clone()).acquire_task_delivery_enqueue_lock()?;
    ensure_idle(&owner.workspace, id)?;
    ensure!(
        !QueueStore::new(owner.workspace.clone())
            .drain_lock_path()
            .try_exists()?,
        "queue owner may still be live"
    );
    gate.update(|l| {
        ensure!(
            !task_root(&owner.workspace, id).try_exists()?,
            "task directory still exists"
        );
        ensure!(l.owners.contains(&owner), "blocker changed");
        l.owners.retain(|o| o != &owner);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifacts::TaskKind;

    fn owner(task: Uuid, workspace: &str) -> AdmissionOwner {
        AdmissionOwner {
            workspace: Utf8PathBuf::from(workspace),
            task,
        }
    }

    fn diagnostic_origin(blocker: Uuid) -> crate::diagnostic::Origin {
        let mut failed = TaskMetadata::new(
            "failed",
            Utf8PathBuf::from("repo"),
            None,
            TaskKind::Workflow,
            1,
        );
        failed.status = TaskStatus::Failed;
        failed.depends_on.push(blocker);
        failed.dependency_blocker = Some(format!("dependency {blocker} is failed"));
        let origin = crate::diagnostic::Origin::workflow(&failed).unwrap();
        assert_eq!(origin.blocker, Some(blocker));
        origin
    }

    #[test]
    fn admission_decision_filters_unrelated_and_transitive_owners() {
        let candidate = Uuid::new_v4();
        let direct = Uuid::new_v4();
        let transitive = Uuid::new_v4();
        let unrelated = Uuid::new_v4();
        let owners = [
            owner(unrelated, "repo"),
            owner(transitive, "repo"),
            owner(direct, "repo"),
        ];
        let prerequisites = EffectivePrerequisites::new(candidate, &[direct], &[]);
        let decision = decide_admission(candidate, &prerequisites, None, &owners);

        assert!(!decision.is_admitted());
        assert_eq!(decision.prerequisite_owners, [owner(direct, "repo")]);
        assert!(
            decision
                .prerequisite_owners
                .iter()
                .all(|owner| owner.task != transitive && owner.task != unrelated)
        );

        let unrelated_only = EffectivePrerequisites::new(candidate, &[transitive], &[]);
        let decision = decide_admission(candidate, &unrelated_only, None, &owners);
        assert_eq!(decision.prerequisite_owners, [owner(transitive, "repo")]);
        let admitted = decide_admission(
            candidate,
            &EffectivePrerequisites::new(candidate, &[], &[]),
            None,
            &owners,
        );
        assert!(admitted.is_admitted());
    }

    #[test]
    fn admission_decision_unions_serial_predecessors_without_transitivity() {
        let candidate = Uuid::new_v4();
        let durable = Uuid::new_v4();
        let serial = Uuid::new_v4();
        let prerequisites = EffectivePrerequisites::new(candidate, &[durable], &[serial]);
        assert!(prerequisites.contains(durable));
        assert!(prerequisites.contains(serial));
        let owners = [owner(durable, "repo"), owner(serial, "other")];
        let decision = decide_admission(candidate, &prerequisites, None, &owners);
        assert_eq!(
            decision.prerequisite_owners,
            [owner(durable, "repo"), owner(serial, "other")]
        );
    }

    #[test]
    fn admission_decision_excludes_self_owner_but_not_prerequisite_owner() {
        let candidate = Uuid::new_v4();
        let prerequisite = Uuid::new_v4();
        let self_only = [owner(candidate, "repo")];
        let decision = decide_admission(
            candidate,
            &EffectivePrerequisites::new(candidate, &[], &[]),
            None,
            &self_only,
        );
        assert!(decision.is_admitted());

        let owners = [owner(candidate, "repo"), owner(prerequisite, "repo")];
        let prerequisites = EffectivePrerequisites::new(candidate, &[prerequisite], &[]);
        let decision = decide_admission(candidate, &prerequisites, None, &owners);
        assert_eq!(decision.prerequisite_owners, [owner(prerequisite, "repo")]);
    }

    #[test]
    fn admission_decision_diagnostic_origin_filters_related_owners() {
        let blocker = Uuid::new_v4();
        let origin = diagnostic_origin(blocker);
        let candidate = Uuid::new_v4();
        let unrelated = Uuid::new_v4();
        let prerequisite = Uuid::new_v4();

        let decision = decide_admission(
            candidate,
            &EffectivePrerequisites::new(candidate, &[], &[]),
            Some(origin),
            &[owner(unrelated, "repo")],
        );
        assert!(decision.is_admitted());

        let decision = decide_admission(
            candidate,
            &EffectivePrerequisites::new(candidate, &[], &[]),
            Some(origin),
            &[
                owner(origin.source, "repo"),
                owner(blocker, "repo"),
                owner(unrelated, "repo"),
            ],
        );
        assert_eq!(
            decision.diagnostic_owners,
            [owner(origin.source, "repo"), owner(blocker, "repo")]
        );
        assert!(decision.prerequisite_owners.is_empty());

        let decision = decide_admission(
            candidate,
            &EffectivePrerequisites::new(candidate, &[prerequisite], &[]),
            Some(origin),
            &[
                owner(candidate, "repo"),
                owner(origin.source, "repo"),
                owner(prerequisite, "other"),
                owner(unrelated, "repo"),
            ],
        );
        assert_eq!(decision.diagnostic_owners, [owner(origin.source, "repo")]);
        assert_eq!(decision.prerequisite_owners, [owner(prerequisite, "other")]);
    }

    #[test]
    fn own_owner_admission_preserves_unrelated_and_blocks_prerequisite() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let a = TaskMetadata::new("a", root.clone(), None, TaskKind::Workflow, 1);
        let b = TaskMetadata::new("b", root.clone(), None, TaskKind::Workflow, 1);
        let c = TaskMetadata::new("c", root.clone(), None, TaskKind::Workflow, 1);
        let store_a = ArtifactStore::create(&root, &a).unwrap();
        ArtifactStore::create(&root, &b).unwrap();
        ArtifactStore::create(&root, &c).unwrap();
        register(&root, &a).unwrap();
        register(&root, &b).unwrap();
        register(&root, &c).unwrap();

        admit_with_prerequisites(
            &store_a,
            &a,
            &TaskControl::default(),
            &EffectivePrerequisites::new(a.id, &[], &[]),
        )
        .unwrap();
        assert!(owns(&root, &a).unwrap());
        assert!(owns(&root, &b).unwrap());

        let error = admit_with_prerequisites(
            &store_a,
            &a,
            &TaskControl::default(),
            &EffectivePrerequisites::new(a.id, &[c.id], &[]),
        )
        .unwrap_err();
        assert!(error.is::<Deferred>());
        let message = format!("{error:#}");
        assert!(message.contains(&c.id.to_string()), "{message}");
        assert!(!message.contains(&b.id.to_string()), "{message}");
        assert!(owns(&root, &a).unwrap());
        assert!(owns(&root, &b).unwrap());
        assert!(owns(&root, &c).unwrap());
    }

    #[test]
    fn orphan_release_removes_only_verified_owner_record() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let a = TaskMetadata::new("a", root.clone(), None, TaskKind::Workflow, 1);
        let b = TaskMetadata::new("b", root.clone(), None, TaskKind::Workflow, 1);
        ArtifactStore::create(&root, &a).unwrap();
        ArtifactStore::create(&root, &b).unwrap();
        register(&root, &a).unwrap();
        register(&root, &b).unwrap();
        std::fs::remove_dir_all(task_root(&root, a.id)).unwrap();

        release_orphan(&root, a.id).unwrap();
        assert!(!owns(&root, &a).unwrap());
        assert!(owns(&root, &b).unwrap());
        assert_eq!(live_owner_ids(&root, &root).unwrap(), [b.id]);
    }

    #[test]
    fn migrate_skips_unreferenced_legacy_and_unmarked_dirs_but_blocks_queued_and_corrupt() {
        // 1. Unreferenced retired/legacy record + unmarked UUID dir migrate cleanly.
        let (_temp, root) = crate::test_support::temp_git_repo();
        let legacy_id = Uuid::new_v4();
        let legacy_dir = task_root(&root, legacy_id);
        fs::create_dir_all(&legacy_dir).unwrap();
        fs::write(
            task_metadata_path(&legacy_dir),
            r#"{"id":"00000000-0000-0000-0000-000000000000","steps":[{"id":"checks"}]}"#,
        )
        .unwrap();
        let unmarked_id = Uuid::new_v4();
        fs::create_dir_all(task_root(&root, unmarked_id)).unwrap();

        let new_task = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
        let store = ArtifactStore::create(&root, &new_task).unwrap();
        admit_with_prerequisites(
            &store,
            &new_task,
            &TaskControl::default(),
            &EffectivePrerequisites::new(new_task.id, &[], &[]),
        )
        .unwrap();
        assert!(live_owner_ids(&root, &root).unwrap().is_empty());

        // 2. Legacy and unmarked dirs referenced by outstanding TaskDelivery register as owners.
        let (_temp2, root2) = crate::test_support::temp_git_repo();
        let mut legacy_task = TaskMetadata::new("a", root2.clone(), None, TaskKind::Workflow, 1);
        legacy_task.status = TaskStatus::Completed;
        let mut unmarked_task = TaskMetadata::new("b", root2.clone(), None, TaskKind::Workflow, 1);
        unmarked_task.status = TaskStatus::Completed;
        let queued_legacy = legacy_task.id;
        let queued_unmarked = unmarked_task.id;
        let legacy_store = ArtifactStore::create(&root2, &legacy_task).unwrap();
        legacy_store
            .write_final_patch(b"diff --git a/a b/a\n")
            .unwrap();
        let unmarked_store = ArtifactStore::create(&root2, &unmarked_task).unwrap();
        unmarked_store
            .write_final_patch(b"diff --git a/b b/b\n")
            .unwrap();
        for task_id in [queued_legacy, queued_unmarked] {
            crate::queue::enqueue_task_commit(
                &root2,
                task_id,
                crate::artifacts::FINAL_PATCH_SELECTOR,
            )
            .unwrap();
        }
        // Mutate the on-disk task records to a retired schema and a missing metadata.json,
        // and remove any prior gate file so Gate::migrate scans from scratch.
        fs::write(
            task_metadata_path(&task_root(&root2, queued_legacy)),
            r#"{"id":"00000000-0000-0000-0000-000000000000","steps":[{"id":"checks"}]}"#,
        )
        .unwrap();
        fs::remove_file(task_metadata_path(&task_root(&root2, queued_unmarked))).unwrap();
        let _ = fs::remove_file(root2.join(".forgra").join("delivery-gate.json"));
        let owners = live_owner_ids(&root2, &root2).unwrap();
        assert!(owners.contains(&queued_legacy), "{owners:?}");
        assert!(owners.contains(&queued_unmarked), "{owners:?}");

        // 3. Syntax-corrupt metadata.json still fails closed during migration.
        let (_temp3, root3) = crate::test_support::temp_git_repo();
        let corrupt_id = Uuid::new_v4();
        let corrupt_dir = task_root(&root3, corrupt_id);
        fs::create_dir_all(&corrupt_dir).unwrap();
        fs::write(task_metadata_path(&corrupt_dir), "{").unwrap();
        assert!(check_snapshot(&root3, &root3).is_err());
    }
}
