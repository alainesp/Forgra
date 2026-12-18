use anyhow::{Context, Result, bail, ensure};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use uuid::Uuid;

use crate::artifacts::{
    ArtifactStore, StepStatus, TaskMetadata, TaskStatus, read_json, task_root, tasks_root,
    write_json,
};
use crate::git::GitRepo;
use crate::queue::QueueStore;
use crate::task_delivery::{delivery_queue_item_matches, delivery_queue_status_is_outstanding};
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
                // An unrelated inactive task can have a malformed launch manifest.
                // Validate the complete execution record only for prospective blockers.
                let m: TaskMetadata =
                    read_json(crate::artifacts::task_metadata_path(&task_root(base, id)))?;
                if m.parent_subtask.is_some() {
                    continue;
                }
                let pending = items.iter().find(|i| {
                    delivery_queue_item_matches(i, id)
                        && delivery_queue_status_is_outstanding(i.status)
                });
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
                && !task_root(base, task).try_exists()?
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

pub(crate) fn check(base: &Utf8Path, target: &Utf8Path, id: Option<Uuid>) -> Result<()> {
    check_inner(base, target, id).map_err(|error| Deferred(format!("{error:#}")).into())
}

fn check_inner(base: &Utf8Path, target: &Utf8Path, id: Option<Uuid>) -> Result<()> {
    let gate = Gate::new(base, target)?;
    snapshot(&gate, base, None)?.eligible(id)
}

#[derive(Default)]
pub(crate) struct Projection(std::collections::BTreeMap<Utf8PathBuf, Result<Snapshot, String>>);

impl Projection {
    pub(crate) fn wait(&mut self, base: &Utf8Path, m: &TaskMetadata) -> Option<String> {
        let result = self
            .0
            .entry(m.target.clone())
            .or_insert_with(|| project_target(base, &m.target).map_err(|e| format!("{e:#}")));
        match result {
            Ok(snapshot) => snapshot.admit_task(base, m).err().map(|e| e.to_string()),
            Err(error) => Some(error.clone()),
        }
    }
}

fn project_target(base: &Utf8Path, target: &Utf8Path) -> Result<Snapshot> {
    let Some(repo) = GitRepo::discover(target)? else {
        // Invalid targets are diagnosed by the runner before execution.
        return Ok(Snapshot::default());
    };
    let gate = Gate {
        root: repo.root.canonicalize_utf8()?,
        workspace: base.canonicalize_utf8()?,
    };
    snapshot(&gate, base, None)
}

#[derive(Default)]
struct Snapshot {
    local: Vec<Uuid>,
    blockers: Vec<String>,
}

impl Snapshot {
    fn admit_task(&self, base: &Utf8Path, task: &TaskMetadata) -> Result<()> {
        if let Some(origin) = crate::diagnostic::origin(task) {
            crate::diagnostic::validate_graph(task)?;
            let (source, _) = origin.validate(base, &task.target)?;
            if !self.blockers.is_empty() {
                ensure!(
                    self.local.len() == self.blockers.len()
                        && self
                            .local
                            .iter()
                            .all(|id| *id == origin.source || Some(*id) == origin.blocker),
                    "Waiting for Git commit {}",
                    self.blockers.join(", ")
                );
                if let Some(id) = origin.blocker
                    && self.local.contains(&id)
                {
                    let blocker = ArtifactStore::open(base, id)?.read_metadata()?;
                    ensure!(
                        blocker.id == id
                            && blocker.target == task.target
                            && crate::task_dependencies::evaluate_task_dependencies(base, &source)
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
            }
            return Ok(());
        }
        self.eligible(Some(task.id))
    }

    fn eligible(&self, id: Option<Uuid>) -> Result<()> {
        ensure!(
            self.blockers.is_empty() || id.is_some_and(|id| self.local.contains(&id)),
            "Waiting for Git commit {}. Drain the owning queue, resume or stop the task, or use task release-orphan for a missing task.",
            self.blockers.join(", ")
        );
        Ok(())
    }
}

fn snapshot(
    gate: &Gate,
    base: &Utf8Path,
    admission: Option<(&TaskMetadata, Option<Uuid>)>,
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
        let mut result = Snapshot::default();
        for owner in l.owners.iter().filter(|o| !o.cancelled) {
            if owner.workspace == gate.workspace {
                result.local.push(owner.task);
            }
            result
                .blockers
                .push(format!("{} ({})", owner.task, owner.workspace));
        }
        // Rotate the attempt so a concurrent snapshot cannot retire the new
        // execution using evidence read before admission. Only outstanding
        // queue work can carry over to the new execution.
        if let Some((task, pending)) = admission {
            result.admit_task(base, task)?;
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
            snapshot(&gate, &base, Some((m, pending)))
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
