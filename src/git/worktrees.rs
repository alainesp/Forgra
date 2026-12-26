use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;

use anyhow::{Context, Result, bail};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::artifacts::{
    TaskMetadata, TaskStatus, forgra_root, quarantine_corrupt_json, read_json,
    remove_file_if_exists, task_metadata_path, tasks_root, utf8_path_buf, worktree_pool_root,
    worktree_root, worktrees_root, write_json, write_json_noclobber,
};
use crate::id_validation::validate_step_id;

use super::commands::run_git_status_at;
use super::repo::{GitRepo, ensure_parent_dir};

const POOL_METADATA_EXTENSION: &str = "json";
const POOL_LEASE_EXTENSION: &str = "lease";
const PRUNE_LEASE_STEP_ID: &str = "worktree_prune";
const CORRUPT_JSON_QUARANTINE_DIR: &str = ".corrupt";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorktreeLeaseOwner {
    task_id: Uuid,
    step_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorktreeSlotMetadata {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reset_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    owner: Option<WorktreeLeaseOwner>,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_released_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeCounts {
    pub active: usize,
    pub idle: usize,
    pub retained: usize,
}

impl WorktreeCounts {
    fn add_status(&mut self, status: WorktreeSlotStatus) {
        match status {
            WorktreeSlotStatus::Active => self.active += 1,
            WorktreeSlotStatus::Idle => self.idle += 1,
            WorktreeSlotStatus::Retained => self.retained += 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorktreeSlotStatus {
    Active,
    Retained,
    Idle,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PooledWorktreeOwner {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<Uuid>,
    pub task_id: Uuid,
    pub step_id: String,
}

impl From<&WorktreeLeaseOwner> for PooledWorktreeOwner {
    fn from(owner: &WorktreeLeaseOwner) -> Self {
        Self {
            chat_id: (owner.step_id == "chat").then_some(owner.task_id),
            task_id: owner.task_id,
            step_id: owner.step_id.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PooledWorktreeSlotInventory {
    pub id: String,
    pub path: Utf8PathBuf,
    pub status: WorktreeSlotStatus,
    pub has_dir: bool,
    pub has_metadata: bool,
    pub has_lease: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata_owner: Option<PooledWorktreeOwner>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_owner: Option<PooledWorktreeOwner>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskWorktreeInventory {
    pub task_id: Uuid,
    pub step_id: String,
    pub path: Utf8PathBuf,
    pub status: WorktreeSlotStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_status: Option<TaskStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeInventory {
    pub counts: WorktreeCounts,
    pub pooled_slots: Vec<PooledWorktreeSlotInventory>,
    pub task_worktrees: Vec<TaskWorktreeInventory>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_reclaimable_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreePruneReport {
    pub dry_run: bool,
    pub slots: Vec<PooledWorktreeSlotInventory>,
    pub slot_count: usize,
    pub reclaimed_bytes: u64,
    #[serde(default)]
    pub failures: Vec<WorktreePruneFailure>,
    #[serde(default)]
    pub failed_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreePruneFailure {
    pub slot_id: String,
    pub path: Utf8PathBuf,
    pub error: String,
}

#[derive(Debug, Default)]
struct PooledWorktreeSlotState {
    has_dir: bool,
    needs_reset: bool,
    has_metadata: bool,
    metadata_readable: bool,
    metadata_owner: Option<WorktreeLeaseOwner>,
    has_lease: bool,
    lease_owner: Option<WorktreeLeaseOwner>,
}

#[derive(Debug, Deserialize)]
struct PooledWorktreeMetadataSummary {
    #[serde(default)]
    reset_error: Option<String>,
    #[serde(default)]
    owner: Option<WorktreeLeaseOwner>,
}

#[derive(Debug)]
enum SlotLeaseRecovery {
    Missing,
    Present(WorktreeLeaseOwner),
    Quarantined,
    RetainedUnreadable,
}

impl SlotLeaseRecovery {
    fn owner(&self) -> Option<&WorktreeLeaseOwner> {
        match self {
            Self::Present(owner) => Some(owner),
            Self::Missing | Self::Quarantined | Self::RetainedUnreadable => None,
        }
    }

    fn blocks_claim(&self) -> bool {
        matches!(self, Self::Present(_) | Self::RetainedUnreadable)
    }

    fn quarantined(&self) -> bool {
        matches!(self, Self::Quarantined)
    }
}

impl WorktreeSlotMetadata {
    fn new(id: String, owner: WorktreeLeaseOwner) -> Self {
        let now = OffsetDateTime::now_utc();
        Self {
            id,
            reset_error: None,
            owner: Some(owner),
            created_at: now,
            updated_at: now,
            last_released_at: None,
        }
    }

    fn mark_leased(&mut self, owner: WorktreeLeaseOwner) {
        self.reset_error = None;
        self.owner = Some(owner);
        self.updated_at = OffsetDateTime::now_utc();
    }

    fn mark_idle(&mut self) {
        let now = OffsetDateTime::now_utc();
        self.owner = None;
        self.updated_at = now;
        self.last_released_at = Some(now);
    }
}

fn slot_idle_order_key(slot: &WorktreeSlotMetadata) -> OffsetDateTime {
    slot.last_released_at.unwrap_or(slot.updated_at)
}

pub(crate) fn worktree_inventory(
    base: &Utf8Path,
    include_sizes: bool,
) -> Result<WorktreeInventory> {
    let pooled_slots = pooled_worktree_slot_inventory(base, include_sizes)?;
    let task_worktrees = task_worktree_inventory(base)?;
    let mut counts = WorktreeCounts::default();
    let idle_reclaimable_bytes = include_sizes.then(|| {
        pooled_slots
            .iter()
            .filter(|slot| slot.has_dir && slot.status == WorktreeSlotStatus::Idle)
            .filter_map(|slot| slot.size_bytes)
            .sum()
    });

    for slot in &pooled_slots {
        if slot.has_dir {
            counts.add_status(slot.status);
        }
    }
    for worktree in &task_worktrees {
        counts.add_status(worktree.status);
    }

    Ok(WorktreeInventory {
        counts,
        pooled_slots,
        task_worktrees,
        idle_reclaimable_bytes,
    })
}

fn pooled_worktree_slot_inventory(
    base: &Utf8Path,
    include_sizes: bool,
) -> Result<Vec<PooledWorktreeSlotInventory>> {
    let root = worktree_pool_root(base);
    if !root.exists() {
        return Ok(Vec::new());
    }

    // Replacement chats rename their binding while keeping the pool lease.
    #[derive(Deserialize)]
    struct ChatLease {
        lease: Uuid,
        slot: Utf8PathBuf,
    }
    let mut borrowers = BTreeMap::new();
    let bindings = forgra_root(base).join("chat-worktrees");
    if bindings.try_exists()? {
        for entry in fs::read_dir(bindings)? {
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "json")
                && let Some(id) = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .and_then(|name| Uuid::parse_str(name).ok())
                && let Ok(binding) = read_json::<ChatLease>(&path)
            {
                borrowers.insert((binding.lease, binding.slot), id);
            }
        }
    }
    let mut slots = BTreeMap::<String, PooledWorktreeSlotState>::new();
    for entry in fs::read_dir(&root)? {
        let entry = entry?;
        let path = utf8_path_buf(entry.path(), "pooled worktree path")?;
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            if let Some(slot_id) = path.file_name() {
                if slot_id == CORRUPT_JSON_QUARANTINE_DIR {
                    continue;
                }
                slots.entry(slot_id.to_owned()).or_default().has_dir = true;
            }
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        match path.extension() {
            Some(POOL_METADATA_EXTENSION) => {
                if let Some(slot_id) = path.file_stem() {
                    let slot = slots.entry(slot_id.to_owned()).or_default();
                    slot.has_metadata = true;
                    if let Ok(metadata) = read_json::<PooledWorktreeMetadataSummary>(&path) {
                        slot.metadata_readable = true;
                        slot.needs_reset = metadata.reset_error.is_some();
                        slot.metadata_owner = metadata.owner;
                    }
                }
            }
            Some(POOL_LEASE_EXTENSION) => {
                if let Some(slot_id) = path.file_stem() {
                    let slot = slots.entry(slot_id.to_owned()).or_default();
                    match read_pool_slot_lease_owner_recovering(&path) {
                        SlotLeaseRecovery::Missing | SlotLeaseRecovery::Quarantined => {}
                        SlotLeaseRecovery::Present(owner) => {
                            slot.has_lease = true;
                            slot.lease_owner = Some(owner);
                        }
                        SlotLeaseRecovery::RetainedUnreadable => {
                            slot.has_lease = true;
                        }
                    }
                }
            }
            _ => {}
        }
    }

    slots
        .into_iter()
        .map(|(slot_id, slot)| {
            let path = root.join(&slot_id);
            let status = pooled_slot_status(base, &slot);
            let size_bytes = if include_sizes && slot.has_dir {
                Some(directory_size_bytes(&path)?)
            } else {
                None
            };
            let inventory_owner = |owner: &WorktreeLeaseOwner| {
                let mut entry = PooledWorktreeOwner::from(owner);
                if owner.step_id == "chat" {
                    entry.chat_id = borrowers
                        .get(&(owner.task_id, path.clone()))
                        .copied()
                        .or(entry.chat_id);
                } else {
                    entry.chat_id = read_json(
                        crate::artifacts::task_root(base, owner.task_id)
                            .join("interactive-owner.json"),
                    )
                    .ok();
                }
                entry
            };
            let metadata_owner = slot.metadata_owner.as_ref().map(inventory_owner);
            let lease_owner = slot.lease_owner.as_ref().map(inventory_owner);
            Ok(PooledWorktreeSlotInventory {
                id: slot_id,
                path,
                status,
                has_dir: slot.has_dir,
                has_metadata: slot.has_metadata,
                has_lease: slot.has_lease,
                metadata_owner,
                lease_owner,
                size_bytes,
            })
        })
        .collect()
}

fn pooled_slot_status(base: &Utf8Path, slot: &PooledWorktreeSlotState) -> WorktreeSlotStatus {
    let owner_tasks = [slot.metadata_owner.as_ref(), slot.lease_owner.as_ref()]
        .into_iter()
        .flatten()
        .map(|owner| owner.task_id)
        .collect::<Vec<_>>();
    if owner_tasks
        .iter()
        .any(|task_id| task_status(base, *task_id).is_some_and(TaskStatus::is_running))
    {
        WorktreeSlotStatus::Active
    } else if owner_tasks.is_empty()
        && slot.has_metadata
        && slot.metadata_readable
        && !slot.needs_reset
        && !slot.has_lease
    {
        WorktreeSlotStatus::Idle
    } else {
        WorktreeSlotStatus::Retained
    }
}

fn read_pool_slot_lease_owner_recovering(path: &Utf8Path) -> SlotLeaseRecovery {
    if !path.exists() {
        return SlotLeaseRecovery::Missing;
    }
    match read_json::<WorktreeLeaseOwner>(path) {
        Ok(owner) => SlotLeaseRecovery::Present(owner),
        Err(error) if is_not_found_error(&error) => SlotLeaseRecovery::Missing,
        Err(error) if !error.is::<serde_json::Error>() => SlotLeaseRecovery::RetainedUnreadable,
        Err(error) => {
            if quarantine_corrupt_json(path, "pooled worktree lease", &error).is_some() {
                SlotLeaseRecovery::Quarantined
            } else if !path.exists() {
                SlotLeaseRecovery::Missing
            } else {
                SlotLeaseRecovery::RetainedUnreadable
            }
        }
    }
}

fn task_worktree_inventory(base: &Utf8Path) -> Result<Vec<TaskWorktreeInventory>> {
    let root = forgra_root(base).join("worktrees");
    if !root.exists() {
        return Ok(Vec::new());
    }

    let mut worktrees = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let path = utf8_path_buf(entry.path(), "worktree task path")?;
        let Some(name) = path.file_name() else {
            continue;
        };
        if name == "pool" {
            continue;
        }
        let Ok(task_id) = Uuid::parse_str(name) else {
            continue;
        };
        let task_status = task_status(base, task_id);
        let status = if task_status.is_some_and(TaskStatus::is_running) {
            WorktreeSlotStatus::Active
        } else {
            WorktreeSlotStatus::Retained
        };
        for step_entry in fs::read_dir(&path)? {
            let step_entry = step_entry?;
            if !step_entry.file_type()?.is_dir() {
                continue;
            }
            let step_path = utf8_path_buf(step_entry.path(), "worktree step path")?;
            let Some(step_id) = step_path.file_name().map(str::to_owned) else {
                continue;
            };
            worktrees.push(TaskWorktreeInventory {
                task_id,
                step_id,
                path: step_path,
                status,
                task_status,
            });
        }
    }
    Ok(worktrees)
}

fn task_status(base: &Utf8Path, task_id: Uuid) -> Option<TaskStatus> {
    read_json::<TaskMetadata>(task_metadata_path(
        &tasks_root(base).join(task_id.to_string()),
    ))
    .ok()
    .map(|metadata| metadata.status)
}

fn directory_size_bytes(path: &Utf8Path) -> Result<u64> {
    let mut total = 0_u64;
    let mut pending = vec![path.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).with_context(|| format!("reading directory {dir}"))? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            if file_type.is_dir() {
                pending.push(utf8_path_buf(entry.path(), "worktree directory path")?);
            } else if file_type.is_file() {
                total = total.saturating_add(entry.metadata()?.len());
            }
        }
    }
    Ok(total)
}

impl GitRepo {
    pub fn create_worktree(&self, task_id: Uuid, step_id: &str) -> Result<Utf8PathBuf> {
        validate_step_id(step_id)?;
        self.ensure_forgra_excluded()?;
        let path = worktree_root(&self.root, task_id, step_id);
        if path.exists() {
            bail!("worktree path already exists: {path}");
        }
        ensure_parent_dir(&path)?;

        self.git_status(["worktree", "add", "--detach", path.as_str(), "HEAD"])
            .with_context(|| format!("creating git worktree at {path}"))?;

        Ok(path)
    }

    pub fn acquire_pooled_worktree(&self, task_id: Uuid, step_id: &str) -> Result<Utf8PathBuf> {
        self.acquire_pool_slot(task_id, step_id, false)
    }

    pub(crate) fn acquire_recovery_slot(
        &self,
        task_id: Uuid,
        step_id: &str,
    ) -> Result<Utf8PathBuf> {
        self.acquire_pool_slot(task_id, step_id, true)
    }

    fn acquire_pool_slot(
        &self,
        task_id: Uuid,
        step_id: &str,
        recovering: bool,
    ) -> Result<Utf8PathBuf> {
        validate_step_id(step_id)?;
        self.ensure_forgra_excluded()?;
        fs::create_dir_all(self.pool_root())?;
        let owner = WorktreeLeaseOwner {
            task_id,
            step_id: step_id.to_owned(),
        };

        let mut idle_slots = self.unleased_pool_slots(recovering)?;
        // Try previously unusable slots only after healthy ones. A successful reset
        // repairs the slot, while a persistent error must not prevent a new checkout.
        idle_slots.sort_by_key(|slot| {
            (
                slot.reset_error.is_some(),
                std::cmp::Reverse(slot_idle_order_key(slot)),
            )
        });

        for mut slot in idle_slots {
            if !self.try_write_lease(&slot.id, &owner)? {
                continue;
            }
            let path = self.pool_slot_path(&slot.id);
            if !path.exists() {
                self.remove_pool_slot_files(&slot.id)?;
                continue;
            }
            // After claiming the slot, skip it if a reader still holds
            // the old checkout. New readers cannot verify the old lease.
            let gitfile = path.join(".git");
            if gitfile.is_file() && !fs::File::open(gitfile).is_ok_and(|f| f.try_lock().is_ok()) {
                remove_file_if_exists(self.pool_slot_lease_path(&slot.id))?;
                continue;
            }
            let reset = self.reset_pooled_worktree(&path);
            if let Err(error) = reset {
                slot.reset_error = Some(format!("{error:#}"));
                self.write_slot_metadata(&slot)?;
                remove_file_if_exists(self.pool_slot_lease_path(&slot.id))?;
                continue;
            }
            let mut metadata = slot;
            metadata.mark_leased(owner);
            self.write_slot_metadata(&metadata)?;
            return Ok(path);
        }

        self.create_pool_slot(owner)
    }

    pub(crate) fn create_fresh_recovery_slot(
        &self,
        task_id: Uuid,
        step_id: &str,
    ) -> Result<Utf8PathBuf> {
        validate_step_id(step_id)?;
        self.ensure_forgra_excluded()?;
        fs::create_dir_all(self.pool_root())?;
        self.create_pool_slot(WorktreeLeaseOwner {
            task_id,
            step_id: step_id.to_owned(),
        })
    }

    fn create_pool_slot(&self, owner: WorktreeLeaseOwner) -> Result<Utf8PathBuf> {
        let slot_id = Uuid::new_v4().to_string();
        if !self.try_write_lease(&slot_id, &owner)? {
            bail!("pooled worktree slot id collision: {slot_id}");
        }
        let path = self.pool_slot_path(&slot_id);
        let metadata = WorktreeSlotMetadata::new(slot_id.clone(), owner);
        self.write_slot_metadata(&metadata)?;

        let add_result = self
            .git_status(["worktree", "add", "--detach", path.as_str(), "HEAD"])
            .with_context(|| format!("creating pooled git worktree at {path}"))
            .and_then(|_| self.reset_pooled_worktree(&path));
        if let Err(error) = add_result {
            if path.exists() {
                let _ = self.git_status(["worktree", "remove", "--force", path.as_str()]);
            }
            self.remove_pool_slot_files(&slot_id)?;
            return Err(error);
        }
        Ok(path)
    }

    /// Distinguish a released slot from missing or inconsistent ownership records.
    pub(crate) fn released_or_reassigned(&self, path: &Utf8Path, task: Uuid) -> Result<bool> {
        let Some(slot) = self.pool_slot_id_for_path(path) else {
            return Ok(false);
        };
        let Some(metadata) = self.read_slot_metadata_if_exists(&slot)? else {
            return Ok(false);
        };
        if metadata.id != slot || metadata.reset_error.is_some() {
            return Ok(false);
        }
        if !self.pool_slot_lease_path(&slot).try_exists()? {
            return Ok(metadata.owner.is_none());
        }
        let owner = self.read_slot_lease_owner(&slot)?;
        Ok(owner.task_id != task && metadata.owner.as_ref() == Some(&owner))
    }

    /// Verify both on-disk ownership records while the caller holds the task execution lock.
    pub(crate) fn owns_task_worktree(
        &self,
        path: &Utf8Path,
        task: Uuid,
        step: &str,
    ) -> Result<bool> {
        if let Some(slot) = self.pool_slot_id_for_path(path) {
            let Some(metadata) = self.read_slot_metadata_if_exists(&slot)? else {
                return Ok(false);
            };
            let lease = self.pool_slot_lease_path(&slot);
            if !lease.try_exists()? {
                return Ok(false);
            }
            let owner: WorktreeLeaseOwner = read_json(lease)?;
            if owner.task_id != task
                || owner.step_id != step
                || metadata.owner.as_ref() != Some(&owner)
            {
                return Ok(false);
            }
        } else if path != worktree_root(&self.root, task, step) {
            return Ok(false);
        }
        if !path.join(".git").try_exists()? {
            return Ok(false);
        }
        // Do not accept a substituted directory, symlink, or a checkout of another repository.
        let canonical = path.canonicalize_utf8()?;
        if canonical
            != self
                .root
                .canonicalize_utf8()?
                .join(path.strip_prefix(&self.root)?)
        {
            return Ok(false);
        }
        let admin = super::commands::run_git_at(path, ["rev-parse", "--absolute-git-dir"])?;
        let admin = Utf8Path::new(admin.trim()).canonicalize_utf8()?;
        let registrations = self.common_dir()?.join("worktrees");
        if admin.parent() != Some(registrations.as_path()) {
            return Ok(false);
        }
        let backlink = fs::read_to_string(admin.join("gitdir"))?;
        Ok(admin.join(backlink.trim_end()).canonicalize_utf8()? == canonical.join(".git"))
    }

    pub(crate) fn release_saved_worktree(
        &self,
        path: &Utf8Path,
        task: Uuid,
        step: &str,
    ) -> Result<()> {
        validate_step_id(step)?;
        if let Some(slot) = self.pool_slot_id_for_path(path) {
            let lease_path = self.pool_slot_lease_path(&slot);
            if !lease_path.try_exists()? {
                return Ok(());
            }
            let lease: WorktreeLeaseOwner = read_json(&lease_path)?;
            if lease.task_id != task || lease.step_id != step {
                return Ok(());
            }
            let mut metadata = self.read_slot_metadata(&slot)?;
            if let Some(owner) = &metadata.owner {
                anyhow::ensure!(owner == &lease, "inconsistent ownership of slot {path}");
                metadata.mark_idle();
                self.write_slot_metadata(&metadata)?;
            }
            // Also completes a release interrupted after metadata was marked idle.
            remove_file_if_exists(lease_path)?;
        } else if path != worktree_root(&self.root, task, step) {
            bail!("unowned worktree {path}");
        } else if path.try_exists()? {
            // Git can remove the gitfile and then fail on a locked working file.
            // The published snapshot is authoritative. Leave ambiguous remnants
            // alone and use a new dedicated registration for the next restore.
            if !path.join(".git").try_exists()? {
                return Ok(());
            }
            anyhow::ensure!(
                self.owns_task_worktree(path, task, step)?,
                "unowned worktree {path}"
            );
            self.git_status(["worktree", "remove", "--force", path.as_str()])?;
        } else if path == worktree_root(&self.root, task, step) {
            let entries = self.git_stdout(["worktree", "list", "--porcelain", "-z"])?;
            if entries
                .split('\0')
                .filter_map(|entry| entry.strip_prefix("worktree "))
                .any(|name| Utf8Path::new(name) == path)
            {
                self.git_status(["worktree", "remove", "--force", path.as_str()])?;
            }
        }
        Ok(())
    }

    pub(crate) fn discard_restore_destination(
        &self,
        path: &Utf8Path,
        task: Uuid,
        step: &str,
    ) -> Result<()> {
        anyhow::ensure!(
            self.owns_task_worktree(path, task, step)?,
            "unowned restore destination {path}"
        );
        if let Some(slot) = self.pool_slot_id_for_path(path)
            && let Err(error) = self.reset_pooled_worktree(path)
        {
            let mut metadata = self.read_slot_metadata(&slot)?;
            metadata.reset_error = Some(format!("{error:#}"));
            self.write_slot_metadata(&metadata)?;
        }
        self.release_saved_worktree(path, task, step)
    }

    pub(crate) fn restoring_worktree(&self, task: Uuid, step: &str) -> Result<Option<Utf8PathBuf>> {
        validate_step_id(step)?;
        let dedicated = worktree_root(&self.root, task, step);
        if self.owns_task_worktree(&dedicated, task, step)? {
            return Ok(Some(dedicated));
        }
        for slot in self.pool_lease_slot_ids()? {
            let lease_path = self.pool_slot_lease_path(&slot);
            let lease: WorktreeLeaseOwner = match read_json(&lease_path) {
                Ok(lease) => lease,
                Err(error) if is_not_found_error(&error) => continue,
                Err(error) => {
                    // An unreadable lease can only concern this recovery if
                    // the slot's other ownership record identifies this task.
                    if self
                        .read_slot_metadata_if_exists(&slot)?
                        .and_then(|m| m.owner)
                        .is_some_and(|owner| owner.task_id == task && owner.step_id == step)
                    {
                        return Err(error);
                    }
                    continue;
                }
            };
            if lease.task_id != task || lease.step_id != step {
                continue;
            }
            let path = self.pool_slot_path(&slot);
            let metadata = self.read_slot_metadata_if_exists(&slot)?;
            match metadata.and_then(|m| m.owner) {
                Some(owner) if owner != lease => {
                    bail!("inconsistent ownership of recovery slot {path}")
                }
                Some(_) if path.try_exists()? => {
                    anyhow::ensure!(
                        self.owns_task_worktree(&path, task, step)?,
                        "unregistered recovery slot {path}"
                    );
                    return Ok(Some(path));
                }
                // A new slot was reserved but its checkout was never created.
                Some(_) => self.remove_pool_slot_files(&slot)?,
                // A claim interrupted before publishing the slot owner.
                None => remove_file_if_exists(&lease_path)?,
            }
        }
        Ok(None)
    }

    // Older chat returns could roll back a copy after marking the source idle.
    // The still-held lease is the only authority to restore that owner.
    pub(crate) fn restore_chat_lease(&self, path: &Utf8Path, task: Uuid) -> Result<()> {
        let slot = self
            .pool_slot_id_for_path(path)
            .context("Invalid chat slot")?;
        let lease = self.read_slot_lease_owner(&slot)?;
        anyhow::ensure!(
            lease.task_id == task && lease.step_id == "chat",
            "Chat lease changed"
        );
        let mut metadata = self.read_slot_metadata(&slot)?;
        if metadata.owner.is_none() {
            metadata.mark_leased(lease);
            self.write_slot_metadata(&metadata)?;
        }
        anyhow::ensure!(
            self.owns_task_worktree(path, task, "chat")?,
            "Lost chat lease"
        );
        Ok(())
    }

    pub fn release_pooled_worktree(
        &self,
        worktree: &Utf8Path,
        task_id: Uuid,
        step_id: &str,
    ) -> Result<bool> {
        validate_step_id(step_id)?;
        let Some(slot_id) = self.pool_slot_id_for_path(worktree) else {
            return Ok(false);
        };

        let mut metadata = self.read_slot_metadata(&slot_id)?;
        if !metadata
            .owner
            .as_ref()
            .is_some_and(|owner| owner.task_id == task_id && owner.step_id == step_id)
        {
            return Ok(false);
        }

        metadata.mark_idle();
        self.write_slot_metadata(&metadata)?;
        remove_file_if_exists(self.pool_slot_lease_path(&slot_id))?;
        Ok(true)
    }

    pub fn release_pooled_worktree_by_owner(&self, task_id: Uuid, step_id: &str) -> Result<bool> {
        validate_step_id(step_id)?;
        self.release_pooled_worktrees_matching_owner(|owner| {
            owner.task_id == task_id && owner.step_id == step_id
        })
    }

    pub fn acquire_resolver_worktree(
        &self,
        task_id: Uuid,
        step_id: &str,
        base_head: &str,
    ) -> Result<Utf8PathBuf> {
        let path = self.acquire_pooled_worktree(task_id, step_id)?;
        Self::reset_worktree_to(&path, base_head)
            .with_context(|| format!("resetting pooled resolver worktree {path} to {base_head}"))?;
        Ok(path)
    }

    pub fn release_resolver_worktree(
        &self,
        worktree: &Utf8Path,
        task_id: Uuid,
        step_id: &str,
    ) -> Result<bool> {
        self.release_pooled_worktree(worktree, task_id, step_id)
    }

    pub fn cleanup_task_worktrees(&self, task_id: Uuid) -> Result<()> {
        let root = worktrees_root(&self.root, task_id);
        if !root.exists() {
            return Ok(());
        }

        for entry in fs::read_dir(&root)? {
            let entry = entry?;
            let path = utf8_path_buf(entry.path(), "worktree path")?;
            self.git_status(["worktree", "remove", "--force", path.as_str()])?;
        }
        fs::remove_dir_all(root)?;
        Ok(())
    }

    pub fn worktree_inventory(&self, include_sizes: bool) -> Result<WorktreeInventory> {
        worktree_inventory(&self.root, include_sizes)
    }

    pub fn prune_idle_pooled_worktrees(&self, dry_run: bool) -> Result<WorktreePruneReport> {
        self.prune_idle_pooled_worktrees_with_remover(dry_run, |path| {
            self.git_status(["worktree", "remove", "--force", path.as_str()])
                .with_context(|| format!("removing pooled worktree {path}"))
        })
    }

    fn prune_idle_pooled_worktrees_with_remover(
        &self,
        dry_run: bool,
        mut remove_slot: impl FnMut(&Utf8Path) -> Result<()>,
    ) -> Result<WorktreePruneReport> {
        let inventory = self.worktree_inventory(true)?;
        let candidates = inventory
            .pooled_slots
            .into_iter()
            .filter(|slot| slot.has_dir && slot.status == WorktreeSlotStatus::Idle)
            .collect::<Vec<_>>();

        let (slots, failures) = if dry_run {
            (candidates, Vec::new())
        } else {
            self.git_status(["worktree", "prune"])
                .with_context(|| "pruning stale git worktree registry entries before removal")?;
            let mut pruned = Vec::new();
            let mut failures = Vec::new();
            for slot in candidates {
                let slot_id = slot.id.clone();
                let path = slot.path.clone();
                match self.prune_idle_pooled_slot_with_remover(&slot, &mut remove_slot) {
                    Ok(Some(pruned_slot)) => pruned.push(pruned_slot),
                    Ok(None) => {}
                    Err(error) => failures.push(WorktreePruneFailure {
                        slot_id,
                        path,
                        error: format!("{error:#}"),
                    }),
                }
            }
            self.git_status(["worktree", "prune"])
                .with_context(|| "pruning stale git worktree registry entries after removal")?;
            (pruned, failures)
        };

        let reclaimed_bytes = slots.iter().filter_map(|slot| slot.size_bytes).sum::<u64>();
        let slot_count = slots.len();
        let failed_count = failures.len();
        Ok(WorktreePruneReport {
            dry_run,
            slots,
            slot_count,
            reclaimed_bytes,
            failures,
            failed_count,
        })
    }

    #[cfg(test)]
    fn prune_idle_pooled_slot(
        &self,
        slot: &PooledWorktreeSlotInventory,
    ) -> Result<Option<PooledWorktreeSlotInventory>> {
        self.prune_idle_pooled_slot_with_remover(slot, &mut |path| {
            self.git_status(["worktree", "remove", "--force", path.as_str()])
                .with_context(|| format!("removing pooled worktree {path}"))
        })
    }

    fn prune_idle_pooled_slot_with_remover(
        &self,
        slot: &PooledWorktreeSlotInventory,
        remove_slot: &mut dyn FnMut(&Utf8Path) -> Result<()>,
    ) -> Result<Option<PooledWorktreeSlotInventory>> {
        if !self.try_claim_idle_pool_slot_for_prune(&slot.id)? {
            return Ok(None);
        }

        let path = self.pool_slot_path(&slot.id);
        if let Err(error) = remove_slot(&path) {
            let _ = self.remove_prune_lease_if_owned(&slot.id);
            return Err(error);
        }
        if let Err(error) = self.remove_pool_slot_files(&slot.id) {
            let _ = self.remove_prune_lease_if_owned(&slot.id);
            return Err(error);
        }
        Ok(Some(slot.clone()))
    }

    fn try_claim_idle_pool_slot_for_prune(&self, slot_id: &str) -> Result<bool> {
        let Some(metadata) = self.read_slot_metadata_if_exists(slot_id)? else {
            return Ok(false);
        };
        if metadata.owner.is_some()
            || metadata.reset_error.is_some()
            || self.recover_slot_lease(slot_id).blocks_claim()
            || !self.pool_slot_path(slot_id).exists()
        {
            return Ok(false);
        }

        if !self.try_write_lease(slot_id, &prune_lease_owner())? {
            return Ok(false);
        }

        let metadata = match self.read_slot_metadata_if_exists(slot_id) {
            Ok(Some(metadata)) => metadata,
            Ok(None) => {
                self.remove_prune_lease_if_owned(slot_id)?;
                return Ok(false);
            }
            Err(error) => {
                let _ = self.remove_prune_lease_if_owned(slot_id);
                return Err(error);
            }
        };
        if metadata.owner.is_some()
            || metadata.reset_error.is_some()
            || !self.pool_slot_path(slot_id).exists()
        {
            self.remove_prune_lease_if_owned(slot_id)?;
            return Ok(false);
        }
        Ok(true)
    }

    pub fn release_pooled_worktrees_for_run(&self, task_id: Uuid) -> Result<()> {
        self.release_pooled_worktrees_matching_owner(|owner| owner.task_id == task_id)?;
        Ok(())
    }

    fn release_pooled_worktrees_matching_owner(
        &self,
        matches_owner: impl Fn(&WorktreeLeaseOwner) -> bool,
    ) -> Result<bool> {
        let mut released = false;
        let mut metadata_slots = BTreeSet::new();
        for slot in self.pool_slots()? {
            let slot_id = slot.id.clone();
            metadata_slots.insert(slot_id.clone());
            let lease = self.recover_slot_lease(&slot_id);
            let metadata_matches = slot.owner.as_ref().is_some_and(&matches_owner);
            let lease_matches = lease.owner().is_some_and(&matches_owner);

            if metadata_matches {
                let mut metadata = slot;
                metadata.mark_idle();
                self.write_slot_metadata(&metadata)?;
                released = true;
            }
            if lease_matches {
                remove_file_if_exists(self.pool_slot_lease_path(&slot_id))?;
                released = true;
            }
        }

        for slot_id in self.pool_lease_slot_ids()? {
            if metadata_slots.contains(&slot_id) {
                continue;
            }
            let lease = self.recover_slot_lease(&slot_id);
            if lease.quarantined() {
                released = true;
                continue;
            }
            if lease.owner().is_some_and(&matches_owner) {
                remove_file_if_exists(self.pool_slot_lease_path(&slot_id))?;
                released = true;
            }
        }
        Ok(released)
    }

    fn reset_pooled_worktree(&self, path: &Utf8Path) -> Result<()> {
        let head = self.git_stdout(["rev-parse", "HEAD"])?;
        run_git_status_at(path, ["checkout", "--force", "--detach", head.trim()])?;
        run_git_status_at(path, ["reset", "--hard", head.trim()])?;
        run_git_status_at(path, ["clean", "-ffd"])?;
        Ok(())
    }

    fn unleased_pool_slots(&self, recovering: bool) -> Result<Vec<WorktreeSlotMetadata>> {
        let mut slots = Vec::new();
        for slot in self.pool_slots()? {
            if slot.owner.is_some() || !self.pool_slot_path(&slot.id).exists() {
                continue;
            }
            if recovering && self.pool_slot_lease_path(&slot.id).try_exists()? {
                continue;
            }
            if !recovering && self.recover_slot_lease(&slot.id).blocks_claim() {
                continue;
            }
            slots.push(slot);
        }
        Ok(slots)
    }

    fn pool_slots(&self) -> Result<Vec<WorktreeSlotMetadata>> {
        let root = self.pool_root();
        if !root.exists() {
            return Ok(Vec::new());
        }

        let mut slots = Vec::new();
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let path = utf8_path_buf(entry.path(), "worktree slot metadata path")?;
            if path.extension() != Some(POOL_METADATA_EXTENSION) {
                continue;
            }
            slots.push(read_json(path)?);
        }
        Ok(slots)
    }

    fn pool_lease_slot_ids(&self) -> Result<Vec<String>> {
        let root = self.pool_root();
        if !root.exists() {
            return Ok(Vec::new());
        }

        let mut slot_ids = Vec::new();
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let path = utf8_path_buf(entry.path(), "worktree slot lease path")?;
            if path.extension() != Some(POOL_LEASE_EXTENSION) {
                continue;
            }
            if let Some(slot_id) = path.file_stem() {
                slot_ids.push(slot_id.to_owned());
            }
        }
        Ok(slot_ids)
    }

    fn try_write_lease(&self, slot_id: &str, owner: &WorktreeLeaseOwner) -> Result<bool> {
        write_json_noclobber(self.pool_slot_lease_path(slot_id), owner)
    }

    fn read_slot_lease_owner(&self, slot_id: &str) -> Result<WorktreeLeaseOwner> {
        read_json(self.pool_slot_lease_path(slot_id))
    }

    fn recover_slot_lease(&self, slot_id: &str) -> SlotLeaseRecovery {
        read_pool_slot_lease_owner_recovering(&self.pool_slot_lease_path(slot_id))
    }

    fn read_slot_metadata(&self, slot_id: &str) -> Result<WorktreeSlotMetadata> {
        read_json(self.pool_slot_metadata_path(slot_id))
    }

    fn read_slot_metadata_if_exists(&self, slot_id: &str) -> Result<Option<WorktreeSlotMetadata>> {
        let path = self.pool_slot_metadata_path(slot_id);
        if !path.exists() {
            return Ok(None);
        }
        match read_json(&path) {
            Ok(metadata) => Ok(Some(metadata)),
            Err(error) if is_not_found_error(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn write_slot_metadata(&self, metadata: &WorktreeSlotMetadata) -> Result<()> {
        write_json(self.pool_slot_metadata_path(&metadata.id), metadata)
    }

    fn remove_prune_lease_if_owned(&self, slot_id: &str) -> Result<()> {
        if self
            .recover_slot_lease(slot_id)
            .owner()
            .is_some_and(|owner| owner == &prune_lease_owner())
        {
            remove_file_if_exists(self.pool_slot_lease_path(slot_id))?;
        }
        Ok(())
    }

    fn remove_pool_slot_files(&self, slot_id: &str) -> Result<()> {
        remove_file_if_exists(self.pool_slot_metadata_path(slot_id))?;
        remove_file_if_exists(self.pool_slot_lease_path(slot_id))?;
        Ok(())
    }

    fn pool_slot_id_for_path(&self, path: &Utf8Path) -> Option<String> {
        let pool_root = self.pool_root();
        (path.parent()? == pool_root).then(|| path.file_name().map(str::to_owned))?
    }

    fn pool_root(&self) -> Utf8PathBuf {
        worktree_pool_root(&self.root)
    }

    fn pool_slot_path(&self, slot_id: &str) -> Utf8PathBuf {
        self.pool_root().join(slot_id)
    }

    fn pool_slot_metadata_path(&self, slot_id: &str) -> Utf8PathBuf {
        self.pool_root()
            .join(format!("{slot_id}.{POOL_METADATA_EXTENSION}"))
    }

    fn pool_slot_lease_path(&self, slot_id: &str) -> Utf8PathBuf {
        self.pool_root()
            .join(format!("{slot_id}.{POOL_LEASE_EXTENSION}"))
    }
}

fn prune_lease_owner() -> WorktreeLeaseOwner {
    WorktreeLeaseOwner {
        task_id: Uuid::nil(),
        step_id: PRUNE_LEASE_STEP_ID.to_owned(),
    }
}

fn is_not_found_error(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|error| error.kind() == ErrorKind::NotFound)
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use anyhow::bail;
    use uuid::Uuid;

    use crate::artifacts::{
        FORGRA_DIR, set_before_persist_fault_hook, worktree_pool_root, worktree_root,
    };
    use crate::git::test_support::{temp_git_repo, write_task_status};
    use crate::test_support;

    use super::*;

    #[test]
    fn worktree_step_ids_are_validated_before_path_use() {
        let (_temp, repo) = temp_git_repo();

        for step_id in [
            "bad/id",
            r"bad\id",
            ".",
            "..",
            "C:",
            r"C:\repo",
            r"\\?\C:\repo",
            r"\\server\share",
            "bad id",
            "bad\nid",
            "Plan",
            "final",
        ] {
            let task_id = Uuid::new_v4();
            let create_error = repo
                .create_worktree(task_id, step_id)
                .unwrap_err()
                .to_string();
            assert!(
                create_error.contains("step id"),
                "{step_id:?}: {create_error}"
            );

            let acquire_error = repo
                .acquire_pooled_worktree(task_id, step_id)
                .unwrap_err()
                .to_string();
            assert!(
                acquire_error.contains("step id"),
                "{step_id:?}: {acquire_error}"
            );

            let release_error = repo
                .release_pooled_worktree(&repo.root, task_id, step_id)
                .unwrap_err()
                .to_string();
            assert!(
                release_error.contains("step id"),
                "{step_id:?}: {release_error}"
            );

            let release_by_owner_error = repo
                .release_pooled_worktree_by_owner(task_id, step_id)
                .unwrap_err()
                .to_string();
            assert!(
                release_by_owner_error.contains("step id"),
                "{step_id:?}: {release_by_owner_error}"
            );
        }

        assert!(!repo.root.join(FORGRA_DIR).exists());
    }

    #[test]
    fn pooled_worktree_reuse_resets_to_head_and_preserves_ignored_files() {
        let (_temp, repo) = temp_git_repo();
        fs::write(repo.root.join(".gitignore"), "cache/\n").unwrap();
        test_support::commit_all(&repo.root, "ignore cache");

        let first_run = Uuid::new_v4();
        let first = repo
            .acquire_pooled_worktree(first_run, "implement")
            .unwrap();
        fs::write(first.join("README.md"), "dirty\n").unwrap();
        fs::write(first.join("scratch.txt"), "remove me\n").unwrap();
        fs::create_dir_all(first.join("cache")).unwrap();
        fs::write(first.join("cache").join("build.dat"), "keep me\n").unwrap();
        assert!(
            repo.release_pooled_worktree(&first, first_run, "implement")
                .unwrap()
        );

        fs::write(repo.root.join("README.md"), "current head\n").unwrap();
        test_support::commit_all(&repo.root, "advance head");

        let second_run = Uuid::new_v4();
        let second = repo
            .acquire_pooled_worktree(second_run, "implement")
            .unwrap();

        assert_eq!(second, first);
        assert_eq!(
            fs::read_to_string(second.join("README.md")).unwrap(),
            "current head\n"
        );
        assert!(!second.join("scratch.txt").exists());
        assert_eq!(
            fs::read_to_string(second.join("cache").join("build.dat")).unwrap(),
            "keep me\n"
        );
        assert!(
            repo.release_pooled_worktree(&second, second_run, "implement")
                .unwrap()
        );
    }

    #[test]
    fn pooled_worktree_acquire_prefers_newest_idle_slot_and_preserves_ignored_files() {
        let (_temp, repo) = temp_git_repo();
        fs::write(repo.root.join(".gitignore"), "cache/\n").unwrap();
        test_support::commit_all(&repo.root, "ignore cache");

        let older_run = Uuid::new_v4();
        let older = repo
            .acquire_pooled_worktree(older_run, "implement")
            .unwrap();
        fs::create_dir_all(older.join("cache")).unwrap();
        fs::write(older.join("cache").join("build.dat"), "older cache\n").unwrap();

        let newer_run = Uuid::new_v4();
        let newer = repo
            .acquire_pooled_worktree(newer_run, "implement")
            .unwrap();
        assert_ne!(older, newer);
        fs::write(newer.join("README.md"), "dirty in newer slot\n").unwrap();
        fs::write(newer.join("scratch.txt"), "remove me\n").unwrap();
        fs::create_dir_all(newer.join("cache")).unwrap();
        fs::write(newer.join("cache").join("build.dat"), "newer cache\n").unwrap();

        assert!(
            repo.release_pooled_worktree(&older, older_run, "implement")
                .unwrap()
        );
        assert!(
            repo.release_pooled_worktree(&newer, newer_run, "implement")
                .unwrap()
        );

        let now = OffsetDateTime::now_utc();
        let older_slot = repo.pool_slot_id_for_path(&older).unwrap();
        let mut older_metadata = repo.read_slot_metadata(&older_slot).unwrap();
        let older_released_at = now - time::Duration::seconds(2);
        older_metadata.updated_at = older_released_at;
        older_metadata.last_released_at = Some(older_released_at);
        repo.write_slot_metadata(&older_metadata).unwrap();

        let newer_slot = repo.pool_slot_id_for_path(&newer).unwrap();
        let mut newer_metadata = repo.read_slot_metadata(&newer_slot).unwrap();
        let newer_released_at = now - time::Duration::seconds(1);
        newer_metadata.updated_at = newer_released_at;
        newer_metadata.last_released_at = Some(newer_released_at);
        repo.write_slot_metadata(&newer_metadata).unwrap();

        fs::write(repo.root.join("README.md"), "current head\n").unwrap();
        test_support::commit_all(&repo.root, "advance head");

        let next_run = Uuid::new_v4();
        let next = repo.acquire_pooled_worktree(next_run, "implement").unwrap();

        assert_eq!(next, newer);
        assert_eq!(
            fs::read_to_string(next.join("README.md")).unwrap(),
            "current head\n"
        );
        assert!(!next.join("scratch.txt").exists());
        assert_eq!(
            fs::read_to_string(next.join("cache").join("build.dat")).unwrap(),
            "newer cache\n"
        );
        assert_eq!(
            fs::read_to_string(older.join("cache").join("build.dat")).unwrap(),
            "older cache\n"
        );

        assert!(
            repo.release_pooled_worktree(&next, next_run, "implement")
                .unwrap()
        );
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[test]
    fn image_history_pool_reassignment_skips_pinned_readers() {
        let (_temp, repo) = temp_git_repo();
        let task = Uuid::new_v4();
        let path = repo.acquire_pooled_worktree(task, "ask").unwrap();
        let pin = fs::File::open(path.join(".git")).unwrap();
        pin.try_lock_shared().unwrap();
        repo.release_pooled_worktree(&path, task, "ask").unwrap();
        let next = repo.acquire_pooled_worktree(Uuid::new_v4(), "ask").unwrap();
        assert_ne!(next, path);
        drop(pin);
        let reused = repo.acquire_pooled_worktree(Uuid::new_v4(), "ask").unwrap();
        assert_eq!(reused, path);
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[test]
    fn pooled_worktree_creates_new_slots_for_leases_and_retains_idle_slots() {
        let (_temp, repo) = temp_git_repo();
        let retained_run = Uuid::new_v4();
        let retained = repo
            .acquire_pooled_worktree(retained_run, "implement")
            .unwrap();

        let next_run = Uuid::new_v4();
        let next = repo.acquire_pooled_worktree(next_run, "implement").unwrap();

        assert_ne!(retained, next);
        assert!(
            repo.release_pooled_worktree(&next, next_run, "implement")
                .unwrap()
        );
        assert!(retained.exists());

        let mut leases = Vec::new();
        for _ in 0..5 {
            let task_id = Uuid::new_v4();
            let path = repo.acquire_pooled_worktree(task_id, "implement").unwrap();
            leases.push((task_id, path));
        }
        for (task_id, path) in leases {
            assert!(
                repo.release_pooled_worktree(&path, task_id, "implement")
                    .unwrap()
            );
        }

        let idle_dirs = fs::read_dir(worktree_pool_root(&repo.root))
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .count();
        assert_eq!(idle_dirs, 6);

        repo.release_pooled_worktrees_for_run(retained_run).unwrap();
        let retained_slot = repo.pool_slot_id_for_path(&retained).unwrap();
        let retained_metadata = repo.read_slot_metadata(&retained_slot).unwrap();
        assert!(retained.exists());
        assert!(retained_metadata.owner.is_none());
        assert!(!repo.pool_slot_lease_path(&retained_slot).exists());
        let idle_dirs = fs::read_dir(worktree_pool_root(&repo.root))
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .count();
        assert_eq!(idle_dirs, 6);
    }

    #[test]
    fn release_pooled_worktree_by_owner_scans_metadata_and_orphan_leases() {
        let (_temp, repo) = temp_git_repo();
        let task_id = Uuid::new_v4();
        let step_id = "queue_conflict_resolution_item";
        let leased = repo.acquire_pooled_worktree(task_id, step_id).unwrap();
        let leased_slot = repo.pool_slot_id_for_path(&leased).unwrap();

        let other_task_id = Uuid::new_v4();
        let other_step_id = "other-owner";
        let other = repo
            .acquire_pooled_worktree(other_task_id, other_step_id)
            .unwrap();
        let other_slot = repo.pool_slot_id_for_path(&other).unwrap();

        assert!(
            repo.release_pooled_worktree_by_owner(task_id, step_id)
                .unwrap()
        );
        let leased_metadata = repo.read_slot_metadata(&leased_slot).unwrap();
        assert!(leased_metadata.owner.is_none());
        assert!(!repo.pool_slot_lease_path(&leased_slot).exists());
        let other_metadata = repo.read_slot_metadata(&other_slot).unwrap();
        assert_eq!(
            other_metadata.owner,
            Some(WorktreeLeaseOwner {
                task_id: other_task_id,
                step_id: other_step_id.to_owned()
            })
        );
        assert!(repo.pool_slot_lease_path(&other_slot).exists());

        let orphan_owner = WorktreeLeaseOwner {
            task_id,
            step_id: "orphan-lease".to_owned(),
        };
        repo.try_write_lease("orphan-slot", &orphan_owner).unwrap();
        assert!(
            repo.release_pooled_worktree_by_owner(task_id, "orphan-lease")
                .unwrap()
        );
        assert!(!repo.pool_slot_lease_path("orphan-slot").exists());

        assert!(
            repo.release_pooled_worktree(&other, other_task_id, other_step_id)
                .unwrap()
        );
    }

    #[test]
    fn unsupported_pool_records_cannot_be_reused_or_reset() {
        let (_temp, repo) = temp_git_repo();
        let task = Uuid::new_v4();
        let slot = repo.acquire_pooled_worktree(task, "implement").unwrap();
        repo.release_pooled_worktree(&slot, task, "implement")
            .unwrap();
        let id = repo.pool_slot_id_for_path(&slot).unwrap();
        let path = repo.pool_slot_metadata_path(&id);
        let mut value: serde_json::Value = read_json(&path).unwrap();
        value["future"] = serde_json::json!(true);
        write_json(&path, &value).unwrap();
        let before = fs::read(&path).unwrap();
        let marker = slot.join("kept.txt");
        fs::write(&marker, "keep").unwrap();
        assert!(
            repo.acquire_pooled_worktree(Uuid::new_v4(), "implement")
                .is_err()
        );
        assert_eq!(fs::read(path).unwrap(), before);
        assert_eq!(fs::read_to_string(marker).unwrap(), "keep");

        let lease = repo.pool_slot_lease_path(&id);
        write_json(
            &lease,
            &serde_json::json!({
                "task_id":task, "step_id":"implement", "future":true
            }),
        )
        .unwrap();
        assert!(matches!(
            read_pool_slot_lease_owner_recovering(&lease),
            SlotLeaseRecovery::RetainedUnreadable
        ));
        assert!(lease.exists());
    }

    #[test]
    fn malformed_idle_lease_quarantines_and_allows_slot_reuse() {
        let (_temp, repo) = temp_git_repo();
        let first_run = Uuid::new_v4();
        let first = repo
            .acquire_pooled_worktree(first_run, "implement")
            .unwrap();
        repo.release_pooled_worktree(&first, first_run, "implement")
            .unwrap();
        let slot_id = repo.pool_slot_id_for_path(&first).unwrap();
        fs::write(repo.pool_slot_lease_path(&slot_id), "{").unwrap();

        let next_run = Uuid::new_v4();
        let next = repo.acquire_pooled_worktree(next_run, "implement").unwrap();

        assert_eq!(next, first);
        assert_eq!(
            repo.read_slot_metadata(&slot_id).unwrap().owner,
            Some(WorktreeLeaseOwner {
                task_id: next_run,
                step_id: "implement".to_owned(),
            })
        );
        assert_eq!(
            repo.read_slot_lease_owner(&slot_id).unwrap(),
            WorktreeLeaseOwner {
                task_id: next_run,
                step_id: "implement".to_owned(),
            }
        );
        assert_eq!(corrupt_quarantine_entry_count(&repo), 1);

        repo.release_pooled_worktree(&next, next_run, "implement")
            .unwrap();
    }

    #[test]
    fn worktree_inventory_quarantines_bad_lease_and_reports_idle_metadata_slot() {
        let (_temp, repo) = temp_git_repo();
        let task_id = Uuid::new_v4();
        let idle = repo.acquire_pooled_worktree(task_id, "implement").unwrap();
        repo.release_pooled_worktree(&idle, task_id, "implement")
            .unwrap();
        let slot_id = repo.pool_slot_id_for_path(&idle).unwrap();
        fs::write(repo.pool_slot_lease_path(&slot_id), "{").unwrap();

        let inventory = repo.worktree_inventory(false).unwrap();
        let slot = inventory
            .pooled_slots
            .iter()
            .find(|slot| slot.id == slot_id)
            .unwrap();

        assert_eq!(slot.status, WorktreeSlotStatus::Idle);
        assert!(!slot.has_lease);
        assert!(repo.pool_slot_path(&slot_id).exists());
        assert!(!repo.pool_slot_lease_path(&slot_id).exists());
        assert_eq!(corrupt_quarantine_entry_count(&repo), 1);
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[test]
    fn worktree_inventory_classifies_pooled_slots_and_sizes_idle_slots() {
        let (_temp, repo) = temp_git_repo();
        let active_task = Uuid::new_v4();
        let waiting_task = Uuid::new_v4();
        write_task_status(&repo.root, active_task, TaskStatus::Running);
        write_task_status(&repo.root, waiting_task, TaskStatus::WaitingForUser);

        let _active = repo
            .acquire_pooled_worktree(active_task, "implement")
            .unwrap();
        let _waiting = repo
            .acquire_pooled_worktree(waiting_task, "implement")
            .unwrap();
        let _retained = repo
            .acquire_pooled_worktree(Uuid::new_v4(), "implement")
            .unwrap();
        let idle_task = Uuid::new_v4();
        let idle = repo
            .acquire_pooled_worktree(idle_task, "implement")
            .unwrap();
        fs::create_dir_all(idle.join("target")).unwrap();
        fs::write(idle.join("target").join("cache.bin"), b"cache bytes").unwrap();
        repo.release_pooled_worktree(&idle, idle_task, "implement")
            .unwrap();
        let idle_slot = repo.pool_slot_id_for_path(&idle).unwrap();

        let inventory = repo.worktree_inventory(true).unwrap();

        assert_eq!(
            inventory.counts,
            WorktreeCounts {
                active: 1,
                idle: 1,
                retained: 2,
            }
        );
        assert!(inventory.idle_reclaimable_bytes.unwrap() >= "cache bytes".len() as u64);
        assert_eq!(
            inventory
                .pooled_slots
                .iter()
                .find(|slot| slot.id == idle_slot)
                .unwrap()
                .status,
            WorktreeSlotStatus::Idle
        );
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[test]
    fn prune_idle_pooled_worktrees_removes_only_idle_slots() {
        let (_temp, repo) = temp_git_repo();
        let active_task = Uuid::new_v4();
        let waiting_task = Uuid::new_v4();
        let completed_task = Uuid::new_v4();
        write_task_status(&repo.root, active_task, TaskStatus::Running);
        write_task_status(&repo.root, waiting_task, TaskStatus::WaitingForUser);
        write_task_status(&repo.root, completed_task, TaskStatus::Completed);

        let active = repo
            .acquire_pooled_worktree(active_task, "implement")
            .unwrap();
        let waiting = repo
            .acquire_pooled_worktree(waiting_task, "implement")
            .unwrap();
        let retained = repo
            .acquire_pooled_worktree(completed_task, "implement")
            .unwrap();
        let idle_task = Uuid::new_v4();
        let idle = repo
            .acquire_pooled_worktree(idle_task, "implement")
            .unwrap();
        fs::create_dir_all(idle.join("target")).unwrap();
        fs::write(idle.join("target").join("cache.bin"), b"cache bytes").unwrap();
        repo.release_pooled_worktree(&idle, idle_task, "implement")
            .unwrap();
        let idle_slot = repo.pool_slot_id_for_path(&idle).unwrap();

        let dry_run = repo.prune_idle_pooled_worktrees(true).unwrap();
        assert!(dry_run.dry_run);
        assert_eq!(dry_run.slot_count, 1);
        assert!(idle.exists());
        assert!(repo.pool_slot_metadata_path(&idle_slot).exists());

        let pruned = repo.prune_idle_pooled_worktrees(false).unwrap();

        assert!(!pruned.dry_run);
        assert_eq!(pruned.slot_count, 1);
        assert!(pruned.reclaimed_bytes >= "cache bytes".len() as u64);
        assert!(!idle.exists());
        assert!(!repo.pool_slot_metadata_path(&idle_slot).exists());
        assert!(active.exists());
        assert!(waiting.exists());
        assert!(retained.exists());
        let inventory = repo.worktree_inventory(false).unwrap();
        assert_eq!(
            inventory.counts,
            WorktreeCounts {
                active: 1,
                idle: 0,
                retained: 2,
            }
        );
    }

    #[test]
    fn prune_quarantines_bad_lease_then_prunes_recovered_idle_slot() {
        let (_temp, repo) = temp_git_repo();
        let task_id = Uuid::new_v4();
        let idle = repo.acquire_pooled_worktree(task_id, "implement").unwrap();
        fs::write(idle.join("cache.bin"), b"cache bytes").unwrap();
        repo.release_pooled_worktree(&idle, task_id, "implement")
            .unwrap();
        let slot_id = repo.pool_slot_id_for_path(&idle).unwrap();
        fs::write(repo.pool_slot_lease_path(&slot_id), "{").unwrap();

        let report = repo.prune_idle_pooled_worktrees(false).unwrap();

        assert_eq!(report.slot_count, 1);
        assert_eq!(report.failed_count, 0);
        assert_eq!(report.slots[0].id, slot_id);
        assert!(!idle.exists());
        assert!(!repo.pool_slot_metadata_path(&slot_id).exists());
        assert!(!repo.pool_slot_lease_path(&slot_id).exists());
        assert_eq!(corrupt_quarantine_entry_count(&repo), 1);
    }

    #[test]
    fn release_by_owner_quarantines_unreadable_orphan_lease_and_returns_true() {
        let (_temp, repo) = temp_git_repo();
        fs::create_dir_all(repo.pool_root()).unwrap();
        fs::write(repo.pool_slot_lease_path("orphan-slot"), [0xff]).unwrap();

        assert!(
            repo.release_pooled_worktree_by_owner(Uuid::new_v4(), "implement")
                .unwrap()
        );
        assert!(!repo.pool_slot_lease_path("orphan-slot").exists());
        assert_eq!(corrupt_quarantine_entry_count(&repo), 1);
    }

    #[test]
    fn prune_idle_pooled_worktrees_reports_failures_and_continues() {
        let (_temp, repo) = temp_git_repo();
        let mut idle_slots = Vec::new();
        for index in 0..3 {
            let task_id = Uuid::new_v4();
            let path = repo.acquire_pooled_worktree(task_id, "implement").unwrap();
            fs::write(path.join(format!("cache-{index}.bin")), b"cache bytes").unwrap();
            let slot_id = repo.pool_slot_id_for_path(&path).unwrap();
            idle_slots.push((task_id, slot_id, path));
        }
        for (task_id, _, path) in &idle_slots {
            repo.release_pooled_worktree(path, *task_id, "implement")
                .unwrap();
        }

        let blocked_slot_id = idle_slots[1].1.clone();
        let blocked_path = idle_slots[1].2.clone();
        let report = repo
            .prune_idle_pooled_worktrees_with_remover(false, |path| {
                if path == blocked_path {
                    bail!("access denied");
                }
                fs::remove_dir_all(path)?;
                Ok(())
            })
            .unwrap();

        assert_eq!(report.slot_count, 2);
        assert_eq!(report.failed_count, 1);
        assert_eq!(report.failures[0].slot_id, blocked_slot_id);
        assert_eq!(report.failures[0].path, blocked_path);
        assert!(report.failures[0].error.contains("access denied"));

        assert!(!idle_slots[0].2.exists());
        assert!(!idle_slots[2].2.exists());
        assert!(blocked_path.exists());
        assert!(!repo.pool_slot_metadata_path(&idle_slots[0].1).exists());
        assert!(!repo.pool_slot_metadata_path(&idle_slots[2].1).exists());
        assert!(repo.pool_slot_metadata_path(&blocked_slot_id).exists());
        assert!(!repo.pool_slot_lease_path(&blocked_slot_id).exists());
        assert!(
            repo.read_slot_metadata(&blocked_slot_id)
                .unwrap()
                .owner
                .is_none()
        );
    }

    #[test]
    fn prune_idle_pooled_slot_skips_stale_candidate_after_concurrent_acquire() {
        let (_temp, repo) = temp_git_repo();
        let idle_task = Uuid::new_v4();
        let idle = repo
            .acquire_pooled_worktree(idle_task, "implement")
            .unwrap();
        repo.release_pooled_worktree(&idle, idle_task, "implement")
            .unwrap();
        let idle_slot = repo.pool_slot_id_for_path(&idle).unwrap();
        let stale_candidate = repo
            .worktree_inventory(true)
            .unwrap()
            .pooled_slots
            .into_iter()
            .find(|slot| slot.id == idle_slot)
            .unwrap();
        assert_eq!(stale_candidate.status, WorktreeSlotStatus::Idle);

        let new_owner = Uuid::new_v4();
        let acquired = repo
            .acquire_pooled_worktree(new_owner, "implement")
            .unwrap();
        assert_eq!(acquired, idle);

        let pruned = repo.prune_idle_pooled_slot(&stale_candidate).unwrap();

        assert!(pruned.is_none());
        assert!(acquired.exists());
        assert!(repo.pool_slot_metadata_path(&idle_slot).exists());
        assert!(repo.pool_slot_lease_path(&idle_slot).exists());
        assert_eq!(
            repo.read_slot_metadata(&idle_slot).unwrap().owner,
            Some(WorktreeLeaseOwner {
                task_id: new_owner,
                step_id: "implement".to_owned(),
            })
        );
    }

    #[test]
    fn worktree_cleanup_and_pool_helpers_cover_edge_cases() {
        let (_repo_temp, repo) = temp_git_repo();
        let existing_run = Uuid::new_v4();
        let existing_path = worktree_root(&repo.root, existing_run, "implement");
        fs::create_dir_all(&existing_path).unwrap();
        assert!(
            repo.create_worktree(existing_run, "implement")
                .unwrap_err()
                .to_string()
                .contains("already exists")
        );
        fs::remove_dir_all(&existing_path).unwrap();

        let cleanup_task = Uuid::new_v4();
        let worktree = repo.create_worktree(cleanup_task, "implement").unwrap();
        assert!(worktree.exists());
        repo.cleanup_task_worktrees(cleanup_task).unwrap();
        assert!(!worktree.exists());
        repo.cleanup_task_worktrees(Uuid::new_v4()).unwrap();

        let owner = WorktreeLeaseOwner {
            task_id: Uuid::new_v4(),
            step_id: "implement".to_owned(),
        };
        fs::create_dir_all(repo.pool_root()).unwrap();
        fs::create_dir_all(repo.pool_root().join("not-metadata")).unwrap();
        fs::write(repo.pool_root().join("note.txt"), "ignored").unwrap();
        assert!(repo.pool_slots().unwrap().is_empty());

        assert!(repo.try_write_lease("manual", &owner).unwrap());
        assert!(!repo.try_write_lease("manual", &owner).unwrap());
        assert_eq!(repo.read_slot_lease_owner("manual").unwrap(), owner);
        repo.remove_pool_slot_files("manual").unwrap();
        assert!(!repo.pool_slot_lease_path("manual").exists());
    }

    #[test]
    fn lease_fault_before_persist_leaves_no_final_lease_and_allows_later_claim() {
        let (_temp, repo) = temp_git_repo();
        fs::create_dir_all(repo.pool_root()).unwrap();
        let owner = WorktreeLeaseOwner {
            task_id: Uuid::new_v4(),
            step_id: "implement".to_owned(),
        };
        let slot_id = "faulty-slot";
        let _guard = set_before_persist_fault_hook(|path| {
            if path.extension().and_then(|extension| extension.to_str())
                == Some(POOL_LEASE_EXTENSION)
            {
                bail!("lease persist fault");
            }
            Ok(())
        });

        let error = repo.try_write_lease(slot_id, &owner).unwrap_err();

        assert!(format!("{error:#}").contains("lease persist fault"));
        assert!(!repo.pool_slot_lease_path(slot_id).exists());
        drop(_guard);

        assert!(repo.try_write_lease(slot_id, &owner).unwrap());
        assert_eq!(repo.read_slot_lease_owner(slot_id).unwrap(), owner);
    }

    #[test]
    fn corrupt_quarantine_directory_is_not_counted_as_pooled_slot() {
        let (_temp, repo) = temp_git_repo();
        fs::create_dir_all(repo.pool_root().join(CORRUPT_JSON_QUARANTINE_DIR)).unwrap();

        let inventory = repo.worktree_inventory(false).unwrap();

        assert!(inventory.pooled_slots.is_empty());
        assert_eq!(inventory.counts, WorktreeCounts::default());
    }

    #[test]
    fn pool_helpers_cover_absent_root_wrong_owner_and_lease_errors() {
        let (_temp, root) = test_support::temp_utf8_dir();
        let repo = GitRepo { root };
        ensure_parent_dir(Utf8Path::new("")).unwrap();
        assert!(repo.pool_slots().unwrap().is_empty());

        let owner = WorktreeLeaseOwner {
            task_id: Uuid::new_v4(),
            step_id: "implement".to_owned(),
        };
        assert!(repo.try_write_lease("missing-parent", &owner).unwrap());
        assert!(!repo.try_write_lease("missing-parent", &owner).unwrap());
        repo.remove_pool_slot_files("missing-parent").unwrap();

        fs::create_dir_all(repo.pool_root()).unwrap();
        let slot_id = "slot";
        let path = repo.pool_slot_path(slot_id);
        fs::create_dir_all(&path).unwrap();
        let metadata = WorktreeSlotMetadata::new(slot_id.to_owned(), owner);
        repo.write_slot_metadata(&metadata).unwrap();

        assert!(
            !repo
                .release_pooled_worktree(&path, Uuid::new_v4(), "implement")
                .unwrap()
        );
    }

    fn corrupt_quarantine_entry_count(repo: &GitRepo) -> usize {
        fs::read_dir(repo.pool_root().join(CORRUPT_JSON_QUARANTINE_DIR))
            .unwrap()
            .filter_map(|entry| entry.ok())
            .count()
    }
}
