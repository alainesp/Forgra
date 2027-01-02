use super::*;
use std::{
    collections::HashMap,
    fs::{File, OpenOptions, TryLockError},
    thread,
    time::{Duration, Instant},
};

use super::paths::{IMPLEMENTATION_RETRY_INPUT, RETRY_PREFLIGHT_PATCH};
use super::records::{next_file_index, next_index, scan_numbered_files, write_numbered_json};
use crate::id_validation::validate_step_id;

const METADATA_LOCKS_DIR: &str = "task-locks";
const EXECUTION_LOCK_FILE: &str = "execution.lock";
const METADATA_LOCK_POLL: Duration = Duration::from_millis(10);
const METADATA_LOCK_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
struct TaskHistorySignatureEntry {
    path: String,
    kind: u8,
    len: u64,
    modified: Option<u128>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TaskHistorySignature {
    metadata_fingerprint: u64,
    entries: Vec<TaskHistorySignatureEntry>,
}

type TaskValidationCache =
    HashMap<String, (TaskHistorySignature, HashMap<u32, Option<RetryCause>>)>;

fn validation_cache() -> &'static std::sync::Mutex<TaskValidationCache> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<TaskValidationCache>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

struct MetadataWriteLock {
    file: File,
}

impl Drop for MetadataWriteLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

#[derive(Debug)]
pub(crate) struct TaskExecutionLock {
    file: File,
    // Survives forced removal of the task directory.
    _workspace_lease: File,
}

impl Drop for TaskExecutionLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

#[derive(Debug, Clone)]
pub struct ArtifactStore {
    root: Utf8PathBuf,
    task_id: Uuid,
    transcript_writes: std::sync::Arc<std::sync::Mutex<HashMap<Utf8PathBuf, TranscriptStamp>>>,
}

#[derive(Debug, PartialEq)]
struct TranscriptStamp {
    len: u64,
    modified: std::time::SystemTime,
    created: Option<std::time::SystemTime>,
}

impl TranscriptStamp {
    fn read(file: &File) -> Result<Self> {
        let meta = file.metadata()?;
        Ok(Self {
            len: meta.len(),
            modified: meta.modified()?,
            created: meta.created().ok(),
        })
    }
}

pub(crate) struct ActiveTranscriptAppender {
    path: Utf8PathBuf,
    writer: std::io::BufWriter<File>,
    byte_offset: u64,
    writes: std::sync::Arc<std::sync::Mutex<HashMap<Utf8PathBuf, TranscriptStamp>>>,
}

impl ActiveTranscriptAppender {
    pub(crate) fn append_events(
        &mut self,
        events: impl IntoIterator<Item = impl std::borrow::Borrow<TranscriptEvent>>,
    ) -> Result<u64> {
        use std::io::Write;
        let mut batch = String::new();
        for event in events {
            batch.push_str(&encode_transcript_event(event.borrow())?);
        }
        if batch.is_empty() {
            return Ok(self.byte_offset);
        }
        self.writer
            .write_all(batch.as_bytes())
            .and_then(|()| self.writer.flush())
            .with_context(|| format!("appending attempt transcript {}", self.path))?;
        self.byte_offset = self.byte_offset.saturating_add(batch.len() as u64);
        Ok(self.byte_offset)
    }
}

impl Drop for ActiveTranscriptAppender {
    fn drop(&mut self) {
        use std::io::Write;
        if self.writer.flush().is_ok()
            && let Ok(stamp) = TranscriptStamp::read(self.writer.get_ref())
            && stamp.len == self.byte_offset
            && let Ok(mut writes) = self.writes.lock()
        {
            writes.insert(self.path.clone(), stamp);
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExecutionArtifactStore {
    task_root: Utf8PathBuf,
    record: StepExecutionRecord,
}

fn execution_patch_path(root: &Utf8Path, record: &StepExecutionRecord) -> Utf8PathBuf {
    task_execution_file_path(root, &record.execution_dir, "patch.patch")
}

impl ExecutionArtifactStore {
    fn file_path(&self, file_name: &str) -> Utf8PathBuf {
        task_execution_file_path(&self.task_root, &self.record.execution_dir, file_name)
    }

    pub fn record(&self) -> &StepExecutionRecord {
        &self.record
    }

    pub fn root(&self) -> Utf8PathBuf {
        task_execution_path(&self.task_root, &self.record.execution_dir)
    }

    pub fn prompt_path(&self) -> Utf8PathBuf {
        self.file_path("prompt.md")
    }

    pub fn stdout_path(&self) -> Utf8PathBuf {
        self.file_path("stdout.log")
    }

    pub fn stderr_path(&self) -> Utf8PathBuf {
        self.file_path("stderr.log")
    }

    pub fn transcript_path(&self) -> Utf8PathBuf {
        self.file_path("transcript.md")
    }

    /// Append a complete event without reading or coalescing earlier stream chunks.
    pub(crate) fn append_complete_transcript_event(&self, event: &TranscriptEvent) -> Result<()> {
        let encoded = encode_transcript_event(event)?;
        append_text_file(&self.transcript_path(), &encoded)
    }

    pub fn harness_invocations_path(&self) -> Utf8PathBuf {
        self.file_path("harness-invocations.json")
    }

    pub fn output_path(&self, format: StepArtifactFormat) -> Utf8PathBuf {
        let file_name = match format {
            StepArtifactFormat::Json => "output.json",
            StepArtifactFormat::Markdown if self.record.step_id == "replan" => "replan.md",
            StepArtifactFormat::Markdown if self.record.step_id == "plan" => "plan.md",
            StepArtifactFormat::Markdown => "output.md",
        };
        self.file_path(file_name)
    }

    pub fn patch_path(&self) -> Utf8PathBuf {
        execution_patch_path(&self.task_root, &self.record)
    }

    pub(crate) fn delivery_rework_patch_path(&self) -> Utf8PathBuf {
        self.file_path("delivery-rework.patch")
    }

    pub fn auxiliary_path(&self, file_name: &str) -> Result<Utf8PathBuf> {
        super::paths::validate_auxiliary_name(file_name)?;
        Ok(self.file_path(file_name))
    }
}

impl ArtifactStore {
    fn load_execution_v1(root: Utf8PathBuf, task_id: Uuid) -> Result<(Self, TaskMetadata)> {
        let store = Self {
            root,
            task_id,
            transcript_writes: Default::default(),
        };
        let mut metadata = store.ensure_execution_layout_task()?;
        let retries = store.validate_history(&metadata)?;
        for execution in &mut metadata.step_executions {
            if let Some(Some(cause)) = retries.get(&execution.sequence) {
                execution.retry_cause = Some(*cause);
            }
        }
        Ok((store, metadata))
    }

    fn execution_store(&self, record: StepExecutionRecord) -> ExecutionArtifactStore {
        ExecutionArtifactStore {
            task_root: self.root.clone(),
            record,
        }
    }

    pub fn create(target: &Utf8Path, metadata: &TaskMetadata) -> Result<Self> {
        let root = task_root(target, metadata.id);
        let store = Self {
            root,
            task_id: metadata.id,
            transcript_writes: Default::default(),
        };
        let _lock = store.acquire_metadata_write_lock()?;
        store.ensure_metadata_matches_store(metadata)?;
        let mut saved = metadata.clone();
        saved.sync_acp_backed_marker();
        if !write_json_noclobber(store.metadata_path(), &saved)? {
            // Preserve identity and transcript-format diagnostics on a collision.
            store.read_metadata()?;
            bail!(
                "task '{}' already exists at {}",
                metadata.id,
                store.metadata_path()
            );
        }
        Ok(store)
    }

    // Read-only Ask tab bootstrap. The history worker validates all executions
    // before the tab can submit or copy.
    pub(crate) fn preview_task(base: &Utf8Path, task_id: Uuid) -> Result<Self> {
        let store = Self {
            root: task_root(base, task_id),
            task_id,
            transcript_writes: Default::default(),
        };
        store.ensure_execution_layout_task()?;
        Ok(store)
    }

    pub fn open(base: &Utf8Path, task_id: Uuid) -> Result<Self> {
        Self::open_with_metadata(base, task_id).map(|(store, _)| store)
    }

    pub(crate) fn open_with_metadata(
        base: &Utf8Path,
        task_id: Uuid,
    ) -> Result<(Self, TaskMetadata)> {
        let root = task_root(base, task_id);
        if !root.exists() {
            bail!("task '{task_id}' was not found under {}", base);
        }

        Self::load_execution_v1(root, task_id)
    }

    pub fn find_from(base: &Utf8Path, task_id: Uuid) -> Result<Self> {
        #[cfg(test)]
        crate::tui::guarded_fs::check();
        let direct = task_root(base, task_id);
        if direct.exists() {
            return Self::load_execution_v1(direct, task_id).map(|(store, _)| store);
        }

        bail!("task '{task_id}' was not found from {}", base);
    }

    pub fn root(&self) -> &Utf8Path {
        &self.root
    }

    pub fn task_id(&self) -> Uuid {
        self.task_id
    }

    pub fn storage_base(&self) -> Result<Utf8PathBuf> {
        let tasks_dir = self
            .root
            .parent()
            .ok_or_else(|| anyhow!("run '{}' has no tasks directory parent", self.task_id))?;
        let forgra_dir = tasks_dir
            .parent()
            .ok_or_else(|| anyhow!("run '{}' has no .forgra directory parent", self.task_id))?;
        forgra_dir
            .parent()
            .map(Utf8Path::to_path_buf)
            .ok_or_else(|| anyhow!("run '{}' has no storage base parent", self.task_id))
    }

    pub fn metadata_path(&self) -> Utf8PathBuf {
        task_metadata_path(&self.root)
    }

    pub fn execution(&self, sequence: u32) -> Result<ExecutionArtifactStore> {
        let metadata = self.read_metadata()?;
        let record = metadata
            .execution(sequence)
            .cloned()
            .ok_or_else(|| anyhow!("task '{}' has no execution {sequence}", self.task_id))?;
        Ok(self.execution_store(record))
    }

    pub fn latest_execution(&self, step_id: &str) -> Result<ExecutionArtifactStore> {
        validate_step_id(step_id)?;
        let metadata = self.read_metadata()?;
        self.latest_execution_from(&metadata, step_id)
    }

    pub(crate) fn latest_execution_from(
        &self,
        metadata: &TaskMetadata,
        step_id: &str,
    ) -> Result<ExecutionArtifactStore> {
        let record = metadata
            .latest_step_execution(step_id)
            .cloned()
            .ok_or_else(|| anyhow!("task '{}' step '{step_id}' has no execution", self.task_id))?;
        Ok(self.execution_store(record))
    }

    pub fn step_execution(&self, step_id: &str, attempt: u32) -> Result<ExecutionArtifactStore> {
        validate_step_id(step_id)?;
        let metadata = self.read_metadata()?;
        let record = metadata
            .step_execution(step_id, attempt)
            .cloned()
            .ok_or_else(|| {
                anyhow!(
                    "task '{}' step '{step_id}' attempt {attempt} has no execution",
                    self.task_id
                )
            })?;
        Ok(self.execution_store(record))
    }

    pub fn acquire_execution_for_write(
        &self,
        step_id: &str,
        attempt: Option<u32>,
    ) -> Result<ExecutionArtifactStore> {
        validate_step_id(step_id)?;
        self.with_locked_metadata(|mut metadata| {
            self.ensure_execution_locked(&mut metadata, step_id, attempt)
        })
    }

    // Publish a new execution before writing any of its files, so even a
    // failed pointer update leaves numbered history reachable on retry.
    fn ensure_execution_locked(
        &self,
        metadata: &mut TaskMetadata,
        step_id: &str,
        attempt: Option<u32>,
    ) -> Result<ExecutionArtifactStore> {
        let attempt = attempt.unwrap_or_else(|| {
            metadata
                .step(step_id)
                .map_or(1, |step| step.attempts.max(1))
        });
        if let Some(record) = metadata.active_step_execution(step_id, attempt) {
            return Ok(self.execution_store(record.clone()));
        }
        let sequence =
            metadata.record_step_execution_start(step_id, attempt, OffsetDateTime::now_utc());
        let record = metadata
            .execution(sequence)
            .context("execution sequence exhausted")?;
        self.validate_new_execution(metadata, record, None)?;
        self.persist_metadata(metadata)?;
        Ok(self.execution_store(record.clone()))
    }

    fn validate_new_execution(
        &self,
        current: &TaskMetadata,
        record: &StepExecutionRecord,
        proposed_step: Option<&StepTaskMetadata>,
    ) -> Result<()> {
        let dir = task_execution_path(&self.root, &record.execution_dir);
        match fs::symlink_metadata(&dir) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error).with_context(|| format!("checking {dir}")),
            Ok(info) if !info.is_dir() => bail!("invalid execution directory {dir}"),
            Ok(_) => {}
        }
        // An explicit metadata replacement can retain a step's file pointers
        // without its execution list. Only reclaim a directory owned by this step.
        if let Some(step) = current.step(&record.step_id) {
            for pointer in [&step.artifact, &step.patch, &step.pending_question]
                .into_iter()
                .flatten()
            {
                let path = self.root.join(pointer);
                if path.parent() == Some(&dir) && path.is_file() {
                    return Ok(());
                }
            }
        }
        // The runner can stage one recovery file before publishing a start.
        // A staged file never authorizes adopting other files alongside it.
        if let Some(step) = proposed_step {
            let mut entries = fs::read_dir(&dir)?;
            if let Some(entry) = entries.next().transpose()?
                && entries.next().transpose()?.is_none()
                && entry.file_type()?.is_file()
            {
                if entry.file_name() == IMPLEMENTATION_RETRY_INPUT
                    && step.retry_state.implementation_retry_execution == Some(record.sequence)
                {
                    return Ok(());
                }
                if entry.file_name() == RETRY_PREFLIGHT_PATCH
                    && let Some(previous) = current.latest_step_execution(&step.id)
                {
                    let prior = task_execution_path(&self.root, &previous.execution_dir);
                    if prior.join(RETRY_PREFLIGHT_PATCH).try_exists()?
                        || prior.join("pending-conflict.json").try_exists()?
                    {
                        return Ok(());
                    }
                }
            }
        }
        bail!("execution directory {dir} already exists")
    }

    pub fn prompt_path(&self, step_id: &str) -> Utf8PathBuf {
        self.latest_execution(step_id)
            .expect("prompt path requires a recorded execution")
            .prompt_path()
    }

    pub fn stdout_path(&self, step_id: &str) -> Utf8PathBuf {
        self.latest_execution(step_id)
            .expect("stdout path requires a recorded execution")
            .stdout_path()
    }

    pub fn stderr_path(&self, step_id: &str) -> Utf8PathBuf {
        self.latest_execution(step_id)
            .expect("stderr path requires a recorded execution")
            .stderr_path()
    }

    pub fn transcript_path(&self) -> Utf8PathBuf {
        let metadata = self
            .read_metadata()
            .expect("transcript path requires readable task metadata");
        let record = metadata
            .step_executions
            .last()
            .expect("transcript path requires a recorded execution");
        task_execution_file_path(&self.root, &record.execution_dir, "transcript.md")
    }

    pub fn step_transcript_path(&self, step_id: &str) -> Utf8PathBuf {
        self.latest_execution(step_id)
            .expect("transcript path requires a recorded execution")
            .transcript_path()
    }

    pub fn attachments_dir(&self) -> Utf8PathBuf {
        task_attachments_dir(&self.root)
    }

    pub fn artifact_path(&self, step_id: &str) -> Utf8PathBuf {
        self.artifact_path_with_format(step_id, StepArtifactFormat::Json)
    }

    pub fn artifact_path_with_format(
        &self,
        step_id: &str,
        format: StepArtifactFormat,
    ) -> Utf8PathBuf {
        self.latest_execution(step_id)
            .expect("artifact path requires a recorded execution")
            .output_path(format)
    }

    pub fn harness_invocations_path(&self, step_id: &str) -> Utf8PathBuf {
        self.latest_execution(step_id)
            .expect("harness invocation path requires a recorded execution")
            .harness_invocations_path()
    }

    pub fn transcript_artifact_path(&self, step_id: &str) -> Utf8PathBuf {
        self.step_transcript_path(step_id)
    }

    pub fn attempt_transcript_artifact_path(&self, step_id: &str, attempt: u32) -> Utf8PathBuf {
        self.step_execution(step_id, attempt)
            .expect("attempt transcript path requires a recorded execution")
            .transcript_path()
    }

    pub(crate) fn latest_plan_question(root: &Utf8Path, execution: &str) -> Option<String> {
        let path = latest_prefixed_file(&root.join(execution), "question")?;
        Some(relative_to_task(root, &path))
    }

    pub fn question_path(&self, step_id: &str) -> Utf8PathBuf {
        self.read_metadata()
            .ok()
            .and_then(|metadata| {
                if let Some(step) = metadata.step(step_id) {
                    return step
                        .pending_question
                        .as_deref()
                        .map(|path| self.root.join(path));
                }
                {
                    metadata
                        .latest_step_execution(step_id)
                        .and_then(|execution| {
                            latest_prefixed_file(
                                &task_execution_path(&self.root, &execution.execution_dir),
                                "question",
                            )
                        })
                }
            })
            .unwrap_or_else(|| self.root.join("pending-question-missing"))
    }

    pub fn plan_revision_path(&self, index: usize) -> Utf8PathBuf {
        self.numbered_record_path::<PlanRevision>(index, Some("plan"))
    }

    pub fn review_rework_path(&self, index: usize) -> Utf8PathBuf {
        self.numbered_record_path::<ReviewRework>(index, None)
    }

    pub fn test_rework_path(&self, index: usize) -> Result<Utf8PathBuf> {
        let mut found = None;
        self.scan_records::<TestRework>(
            &self.read_metadata()?,
            false,
            |_, file_index, path, _| {
                if file_index == index {
                    found = Some(path.to_owned());
                }
            },
        )?;
        Ok(found.unwrap_or_else(|| {
            task_history_dir(&self.root).join(format!("{}-{index:04}.json", TestRework::PREFIX))
        }))
    }

    pub fn failure_retry_path(&self, index: usize) -> Utf8PathBuf {
        self.numbered_record_path::<FailureRetry>(index, None)
    }

    pub fn step_retry_feedback_path(&self, index: usize) -> Utf8PathBuf {
        self.numbered_record_path::<StepRetryFeedback>(index, None)
    }

    pub fn step_user_answer_path(&self, index: usize) -> Utf8PathBuf {
        self.numbered_record_path::<StepUserAnswer>(index, None)
    }

    pub fn patch_path(&self, step_id: &str) -> Utf8PathBuf {
        self.latest_execution(step_id)
            .expect("patch path requires a recorded execution")
            .patch_path()
    }

    pub fn final_patch_path(&self) -> Utf8PathBuf {
        task_final_patch_path(&self.root)
    }

    pub(crate) fn inherited_patch_path(&self) -> Utf8PathBuf {
        self.root.join("inherited.patch")
    }

    pub fn patch_path_for_step(
        &self,
        metadata: &TaskMetadata,
        step_id: &str,
    ) -> Result<Utf8PathBuf> {
        self.ensure_metadata_matches_store(metadata)?;
        let saved = self.read_metadata()?;
        let path = if step_id == FINAL_PATCH_SELECTOR {
            let final_patch = self.final_patch_path();
            if final_patch.try_exists()? {
                final_patch
            } else {
                self.latest_step_patch_path(metadata, &saved)?
            }
        } else {
            validate_step_id(step_id)?;
            self.patch_execution(metadata, &saved, step_id)?
                .patch_path()
        };
        if !path.is_file() {
            bail!(
                "task '{}' missing selected patch for '{step_id}' at {path}",
                self.task_id
            );
        }
        Ok(path)
    }

    pub fn read_metadata(&self) -> Result<TaskMetadata> {
        let metadata = super::json::read_task_metadata(&self.metadata_path())?;
        self.ensure_metadata_matches_store(&metadata)?;
        Ok(metadata)
    }

    pub(crate) fn persist_metadata(&self, metadata: &TaskMetadata) -> Result<()> {
        self.ensure_metadata_matches_store(metadata)?;
        let mut saved = metadata.clone();
        saved.sync_acp_backed_marker();
        write_json(self.metadata_path(), &saved)
    }

    pub fn replace_metadata(&self, metadata: &TaskMetadata) -> Result<()> {
        self.with_locked_metadata(|_| self.persist_metadata(metadata))
    }

    pub(crate) fn try_acquire_execution_lock(&self) -> Result<Option<TaskExecutionLock>> {
        self.try_chat_execution_lock(None)
    }

    pub(crate) fn try_chat_execution_lock(
        &self,
        chat: Option<Uuid>,
    ) -> Result<Option<TaskExecutionLock>> {
        let path = self.root.join(EXECUTION_LOCK_FILE);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .with_context(|| format!("opening task execution lock {path}"))?;
        match file.try_lock() {
            Ok(()) => {
                let marker = self.root.join("interactive-owner.json");
                if marker.try_exists()? {
                    let owner: Uuid = crate::artifacts::read_json(marker)?;
                    if Some(owner) != chat {
                        return Ok(None);
                    }
                }
                let Some(lease) =
                    Self::try_workspace_execution_lease(&self.storage_base()?, self.task_id)?
                else {
                    return Ok(None);
                };
                if self.fix_publication_pending()? {
                    self.with_locked_metadata(|_| Ok(()))?;
                }
                Ok(Some(TaskExecutionLock {
                    file,
                    _workspace_lease: lease,
                }))
            }
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => {
                Err(error).with_context(|| format!("locking task execution {path}"))
            }
        }
    }

    pub(crate) fn try_workspace_execution_lease(base: &Utf8Path, id: Uuid) -> Result<Option<File>> {
        let path = forgra_root(base)
            .join(METADATA_LOCKS_DIR)
            .join(format!("{id}.execution"));
        ensure_parent_dir(path.as_std_path())?;
        let lease = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        match lease.try_lock() {
            Ok(()) => Ok(Some(lease)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error.into()),
        }
    }

    pub(crate) fn acquire_execution_lock(&self) -> Result<TaskExecutionLock> {
        if let Some(lock) = self.try_acquire_execution_lock()? {
            return Ok(lock);
        }
        self.ensure_not_borrowed()?;
        Err(anyhow!(
            "task '{}' already has an active execution owner",
            self.task_id
        ))
    }

    pub(crate) fn ensure_not_borrowed(&self) -> Result<()> {
        let marker = self.root.join("interactive-owner.json");
        if marker.try_exists()? {
            let owner: Uuid = crate::artifacts::read_json(marker)?;
            anyhow::bail!("Task worktree is borrowed by chat {owner}");
        }
        Ok(())
    }

    pub fn write_runtime_metadata_preserving_user_fields(
        &self,
        metadata: &mut TaskMetadata,
    ) -> Result<()> {
        self.publish_runtime_metadata(metadata, |_| Ok(()))
    }

    pub(crate) fn publish_runtime_metadata(
        &self,
        metadata: &mut TaskMetadata,
        update: impl FnOnce(&mut TaskMetadata) -> Result<()>,
    ) -> Result<()> {
        self.with_locked_metadata(|current| {
            self.ensure_metadata_matches_store(metadata)?;
            let mut saved: HashMap<_, _> = current
                .step_executions
                .iter()
                .map(|record| (record.sequence, record))
                .collect();
            let highest = saved.keys().copied().max().unwrap_or_default();
            for candidate in &metadata.step_executions {
                if let Some(execution) = saved.remove(&candidate.sequence) {
                    if !candidate.same_identity(execution) {
                        bail!("conflicting identity for execution {}", execution.sequence);
                    }
                    continue;
                }
                if candidate.sequence <= highest {
                    bail!(
                        "cannot insert execution {} into saved history",
                        candidate.sequence
                    );
                }
                self.validate_new_execution(
                    &current,
                    candidate,
                    metadata.step(&candidate.step_id),
                )?;
            }
            metadata
                .step_executions
                .extend(saved.into_values().cloned());
            metadata
                .step_executions
                .sort_by_key(|execution| execution.sequence);
            for execution in &mut metadata.step_executions {
                if execution.completed_at.is_none()
                    && let Some(step) = metadata.steps.iter().find(|step| {
                        step.id == execution.step_id && step.attempts.max(1) == execution.attempt
                    })
                {
                    execution.completed_at = step.completed_at;
                }
            }
            for step in &mut metadata.steps {
                if let Some(current_step) = current.step(&step.id) {
                    step.pending_question = current_step.pending_question.clone();
                }
            }
            preserve_user_owned_metadata_fields(metadata, current);
            update(metadata)?;
            self.persist_metadata(metadata)
        })
    }

    pub fn write_runtime_metadata_preserving_user_fields_and_sync_parent_subtask(
        &self,
        metadata: &mut TaskMetadata,
    ) -> Result<()> {
        self.write_runtime_metadata_preserving_user_fields(metadata)?;
        self.sync_parent_subtask(metadata)
    }

    pub fn update_labels(
        &self,
        update: impl FnOnce(&mut Vec<String>) -> Result<()>,
    ) -> Result<TaskMetadata> {
        self.mutate_current_metadata(|metadata| {
            update(&mut metadata.labels)?;
            metadata.touch();
            Ok(true)
        })
    }

    pub fn set_favorite(&self, favorite: bool) -> Result<TaskMetadata> {
        self.mutate_current_metadata(|metadata| {
            metadata.favorite = favorite;
            Ok(true)
        })
    }

    pub fn toggle_favorite(&self) -> Result<TaskMetadata> {
        self.mutate_current_metadata(|metadata| {
            metadata.favorite = !metadata.favorite;
            Ok(true)
        })
    }

    pub(crate) fn with_locked_metadata<T>(
        &self,
        update: impl FnOnce(TaskMetadata) -> Result<T>,
    ) -> Result<T> {
        let _lock = self.acquire_metadata_write_lock()?;
        let metadata = self.read_metadata()?;
        if self.fix_publication_pending()? {
            self.reconcile_fix_publication(&metadata)?;
        }
        update(metadata)
    }

    pub(crate) fn mutate_current_metadata(
        &self,
        update: impl FnOnce(&mut TaskMetadata) -> Result<bool>,
    ) -> Result<TaskMetadata> {
        self.with_locked_metadata(|mut metadata| {
            if update(&mut metadata)? {
                self.persist_metadata(&metadata)?;
            }
            Ok(metadata)
        })
    }

    /// Check the current status and perform the edit under the same lock as task startup.
    /// A task that disappeared or left Backlog while the caller was waiting is skipped.
    pub(crate) fn with_locked_backlog_task(
        base: &Utf8Path,
        task_id: Uuid,
        edit: impl FnOnce(&Utf8Path, TaskMetadata) -> Result<bool>,
    ) -> Result<bool> {
        let root = task_root(base, task_id);
        let _lock = Self::lock_metadata(&root, task_id)?;
        let path = task_metadata_path(&root);
        if !path.try_exists()? {
            return Ok(false);
        }
        let metadata = super::json::read_task_metadata(&path)?;
        if metadata.id != task_id {
            bail!("backlog task id does not match '{task_id}'");
        }
        if metadata.status != TaskStatus::Backlog {
            return Ok(false);
        }
        edit(&root, metadata)
    }

    fn acquire_metadata_write_lock(&self) -> Result<MetadataWriteLock> {
        Self::lock_metadata(&self.root, self.task_id)
    }

    fn lock_metadata(root: &Utf8Path, task_id: Uuid) -> Result<MetadataWriteLock> {
        let tasks_dir = root
            .parent()
            .ok_or_else(|| anyhow!("task '{task_id}' has no tasks directory"))?;
        let forgra_dir = tasks_dir
            .parent()
            .ok_or_else(|| anyhow!("task '{task_id}' has no .forgra directory"))?;
        let path = forgra_dir
            .join(METADATA_LOCKS_DIR)
            .join(format!("{task_id}.lock"));
        ensure_parent_dir(path.as_std_path())?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .with_context(|| format!("opening task metadata lock {}", path.as_str()))?;
        let started_at = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(MetadataWriteLock { file }),
                Err(TryLockError::WouldBlock) => {
                    if started_at.elapsed() >= METADATA_LOCK_TIMEOUT {
                        bail!("timed out waiting for task metadata lock for run '{task_id}'");
                    }
                    thread::sleep(METADATA_LOCK_POLL);
                }
                Err(TryLockError::Error(error)) => {
                    return Err(error)
                        .with_context(|| format!("locking task metadata {}", path.as_str()));
                }
            }
        }
    }

    /// Queue processing may already have published a commit or requested rework.
    /// Never write back an enqueue caller's stale copy of those fields.
    pub(crate) fn complete_pending_delivery(&self) -> Result<TaskMetadata> {
        self.mutate_current_metadata(|current| {
            if current.status != TaskStatus::CompletedPendingDelivery {
                return Ok(false);
            }
            current.set_status(TaskStatus::Completed);
            Ok(true)
        })
    }

    pub fn set_task_status(&self, metadata: &mut TaskMetadata, status: TaskStatus) -> Result<()> {
        metadata.set_status(status);
        self.write_runtime_metadata_preserving_user_fields_and_sync_parent_subtask(metadata)
    }

    pub fn write_prompt(&self, step_id: &str, prompt: &str) -> Result<()> {
        let execution = self.acquire_execution_for_write(step_id, None)?;
        write_atomic_text(execution.prompt_path(), prompt)?;
        Ok(())
    }

    /// Write canonical `prompt.md` into the exact execution directory.
    /// Auxiliary artifact writes keep canonical names reserved.
    pub(crate) fn write_execution_prompt(
        &self,
        execution_sequence: u32,
        prompt: &str,
    ) -> Result<String> {
        let execution = self.execution(execution_sequence)?;
        let path = execution.prompt_path();
        write_atomic_text(&path, prompt)?;
        Ok(relative_to_task(&self.root, &path))
    }

    /// Write canonical `output.json` into the exact execution directory.
    pub(crate) fn write_execution_json_output<T: Serialize>(
        &self,
        execution_sequence: u32,
        value: &T,
    ) -> Result<String> {
        let execution = self.execution(execution_sequence)?;
        let path = execution.output_path(StepArtifactFormat::Json);
        write_json(&path, value)?;
        Ok(relative_to_task(&self.root, &path))
    }

    pub fn write_logs(&self, step_id: &str, stdout: &str, stderr: &str) -> Result<()> {
        validate_step_id(step_id)?;
        if stdout.trim().is_empty() && stderr.trim().is_empty() {
            return Ok(());
        }
        let execution = self.acquire_execution_for_write(step_id, None)?;
        write_optional_text(
            execution.stdout_path(),
            &crate::log_redaction::scrub_images(stdout),
        )?;
        write_optional_text(
            execution.stderr_path(),
            &crate::log_redaction::scrub_images(stderr),
        )?;
        Ok(())
    }

    pub fn append_stdout_log(&self, step_id: &str, text: &str) -> Result<()> {
        validate_step_id(step_id)?;
        if text.is_empty() {
            return Ok(());
        }
        let execution = self.acquire_execution_for_write(step_id, None)?;
        append_text_file(
            &execution.stdout_path(),
            &crate::log_redaction::scrub_images(text),
        )
    }

    pub fn append_stderr_log(&self, step_id: &str, text: &str) -> Result<()> {
        validate_step_id(step_id)?;
        if text.is_empty() {
            return Ok(());
        }
        let execution = self.acquire_execution_for_write(step_id, None)?;
        append_text_file(
            &execution.stderr_path(),
            &crate::log_redaction::scrub_images(text),
        )
    }

    pub fn read_logs(&self, step_id: &str) -> Result<(String, String)> {
        let execution = self.latest_execution(step_id)?;
        Ok((
            read_text_or_empty(&execution.stdout_path(), "stdout log")?,
            read_text_or_empty(&execution.stderr_path(), "stderr log")?,
        ))
    }

    pub fn read_log_tails(&self, step_id: &str) -> Result<(String, String)> {
        let execution = self.latest_execution(step_id)?;
        Ok((
            crate::harness_output::read_utf8_lossy_tail(
                execution.stdout_path().as_path(),
                crate::harness_output::HARNESS_OUTPUT_TAIL_CAP,
            )?,
            crate::harness_output::read_utf8_lossy_tail(
                execution.stderr_path().as_path(),
                crate::harness_output::HARNESS_OUTPUT_TAIL_CAP,
            )?,
        ))
    }

    pub fn ensure_attempt_transcript_artifact(
        &self,
        step_id: &str,
        attempt: u32,
    ) -> Result<String> {
        let path = self
            .acquire_execution_for_write(step_id, Some(attempt))?
            .transcript_path();
        Ok(relative_to_task(&self.root, &path))
    }

    pub(crate) fn append_attempt_transcript_segment(
        &self,
        step_id: &str,
        attempt: u32,
        kind: TranscriptStreamKind,
        text: &str,
    ) -> Result<()> {
        validate_step_id(step_id)?;
        if text.is_empty() {
            return Ok(());
        }
        let event = match kind {
            TranscriptStreamKind::Stdout => TranscriptEvent::agent(text),
            TranscriptStreamKind::Stderr => TranscriptEvent::tool_output(
                Some("harness/stderr".into()),
                Some("harness".into()),
                text,
            ),
        };
        self.append_attempt_transcript_event(step_id, attempt, &event)
    }

    pub(crate) fn append_attempt_transcript_event(
        &self,
        step_id: &str,
        attempt: u32,
        event: &TranscriptEvent,
    ) -> Result<()> {
        self.append_attempt_transcript_events(step_id, attempt, std::iter::once(event))
            .map(|_| ())
    }

    pub(crate) fn open_attempt_transcript_appender(
        &self,
        step_id: &str,
        attempt: u32,
    ) -> Result<ActiveTranscriptAppender> {
        let path = self
            .acquire_execution_for_write(step_id, Some(attempt))?
            .transcript_path();
        ensure_parent_dir(path.as_std_path())?;
        let mut writes = self
            .transcript_writes
            .lock()
            .map_err(|_| anyhow!("transcript writer poisoned"))?;
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(&path)?;
        let before = TranscriptStamp::read(&file)?;
        if before.len != 0 && writes.get(&path) != Some(&before) {
            super::transcript::validate_transcript_file(&file, &path)?;
        }
        writes.remove(&path);
        drop(writes);
        Ok(ActiveTranscriptAppender {
            path,
            writer: std::io::BufWriter::with_capacity(16 * 1024, file),
            byte_offset: before.len,
            writes: std::sync::Arc::clone(&self.transcript_writes),
        })
    }

    pub(crate) fn append_attempt_transcript_events(
        &self,
        step_id: &str,
        attempt: u32,
        events: impl IntoIterator<Item = impl std::borrow::Borrow<TranscriptEvent>>,
    ) -> Result<u64> {
        let mut batch = String::new();
        for event in events {
            batch.push_str(&encode_transcript_event(event.borrow())?);
        }
        if batch.is_empty() {
            return Ok(0);
        }
        let path = self
            .acquire_execution_for_write(step_id, Some(attempt))?
            .transcript_path();
        self.append_encoded(path, &batch)
    }

    pub(crate) fn append_auxiliary_event(
        &self,
        execution: &StepExecutionRecord,
        request: TranscriptRequest,
        event: &TranscriptEvent,
    ) -> Result<()> {
        let relative = Utf8Path::new(&execution.execution_dir).join(request.filename());
        let path = crate::path_containment::ContainmentRoots::from_existing_dirs([(
            self.root(),
            "task directory",
        )])?
        .resolve_exact_relative_or_missing(
            self.root(),
            &relative,
            "auxiliary transcript",
        )?;
        self.append_encoded(path, &encode_transcript_event(&event.redacted())?)?;
        Ok(())
    }

    fn append_encoded(&self, path: Utf8PathBuf, batch: &str) -> Result<u64> {
        use std::io::Write;
        ensure_parent_dir(path.as_std_path())?;
        let mut writes = self
            .transcript_writes
            .lock()
            .map_err(|_| anyhow!("transcript writer poisoned"))?;
        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(&path)?;
        let before = TranscriptStamp::read(&file)?;
        if before.len != 0 && writes.get(&path) != Some(&before) {
            super::transcript::validate_transcript_file(&file, &path)?;
        }
        writes.remove(&path);
        file.write_all(batch.as_bytes())
            .and_then(|()| file.flush())
            .with_context(|| format!("appending attempt transcript {path}"))?;
        let after = TranscriptStamp::read(&file)?;
        let boundary = after.len;
        if after.len == before.len + batch.len() as u64 {
            writes.insert(path, after);
        }
        Ok(boundary)
    }

    pub fn write_step_auxiliary_text_artifact(
        &self,
        step_id: &str,
        file_name: &str,
        text: &str,
    ) -> Result<String> {
        self.write_auxiliary_artifact(step_id, None, file_name, |path| {
            write_atomic_text(path, text)
        })
    }

    pub fn write_attempt_auxiliary_text_artifact(
        &self,
        step_id: &str,
        attempt: u32,
        file_name: &str,
        text: &str,
    ) -> Result<String> {
        self.write_auxiliary_artifact(step_id, Some(attempt), file_name, |path| {
            write_atomic_text(path, text)
        })
    }

    pub fn write_step_auxiliary_json_artifact<T: Serialize>(
        &self,
        step_id: &str,
        file_name: &str,
        value: &T,
    ) -> Result<String> {
        self.write_auxiliary_artifact(step_id, None, file_name, |path| write_json(path, value))
    }

    pub fn write_attempt_auxiliary_json_artifact<T: Serialize>(
        &self,
        step_id: &str,
        attempt: u32,
        file_name: &str,
        value: &T,
    ) -> Result<String> {
        self.write_auxiliary_artifact(step_id, Some(attempt), file_name, |path| {
            write_json(path, value)
        })
    }

    fn write_auxiliary_artifact(
        &self,
        step_id: &str,
        attempt: Option<u32>,
        file_name: &str,
        write: impl FnOnce(&Utf8Path) -> Result<()>,
    ) -> Result<String> {
        super::paths::validate_auxiliary_name(file_name)?;
        if file_name.eq_ignore_ascii_case("original.patch") {
            bail!("reserved artifact file name: {file_name}");
        }
        let execution = self.acquire_execution_for_write(step_id, attempt)?;
        let path = execution.file_path(file_name);
        write(&path)?;
        Ok(relative_to_task(&self.root, &path))
    }

    pub fn write_artifact(&self, step_id: &str, value: &Value, schema: &Value) -> Result<String> {
        validate_step_id(step_id)?;
        validate_json(value, schema)
            .with_context(|| format!("artifact '{step_id}' does not match its schema"))?;
        let execution = self.acquire_execution_for_write(step_id, None)?;
        let path = execution.output_path(StepArtifactFormat::Json);
        write_json(&path, value)?;
        let relative = relative_to_task(&self.root, &path);
        self.persist_step_pointer(step_id, |step| step.artifact = Some(relative.clone()))?;
        Ok(relative)
    }

    pub fn read_artifact(&self, step_id: &str) -> Result<Value> {
        validate_step_id(step_id)?;
        let metadata = self.read_metadata()?;
        let path = self
            .latest_execution_from(&metadata, step_id)?
            .output_path(StepArtifactFormat::Json);
        let value = read_json(&path)
            .with_context(|| format!("reading JSON artifact for step '{step_id}' at {path}"))?;
        if let Some(step) = metadata
            .graph
            .as_ref()
            .and_then(|graph| graph.step(configuration_id(step_id)))
            && step.artifact_format == StepArtifactFormat::Json
            && !step.output_schema.is_null()
        {
            validate_json(&value, &step.output_schema).with_context(|| {
                format!("artifact for step '{step_id}' at {path} does not match its saved schema")
            })?;
        }
        Ok(value)
    }

    pub fn read_harness_invocations(&self, step_id: &str) -> Result<Vec<HarnessInvocationAudit>> {
        validate_step_id(step_id)?;
        let metadata = self.read_metadata()?;
        let mut invocations = Vec::new();
        for execution in metadata
            .step_executions
            .iter()
            .filter(|execution| execution.step_id == step_id)
        {
            let path = task_execution_file_path(
                &self.root,
                &execution.execution_dir,
                "harness-invocations.json",
            );
            if !path.exists() {
                continue;
            }
            let text = fs::read_to_string(&path).with_context(|| format!("reading {}", path))?;
            if text.trim().is_empty() {
                continue;
            }
            let mut execution_invocations: Vec<HarnessInvocationAudit> =
                serde_json::from_str(&text).with_context(|| format!("parsing {}", path))?;
            invocations.append(&mut execution_invocations);
        }
        Ok(invocations)
    }

    pub fn write_harness_invocations(
        &self,
        step_id: &str,
        invocations: &[HarnessInvocationAudit],
    ) -> Result<String> {
        let execution = self.acquire_execution_for_write(step_id, None)?;
        let path = execution.harness_invocations_path();
        let execution_invocations = invocations
            .iter()
            .filter(|audit| audit.attempt == execution.record.attempt)
            .cloned()
            .collect::<Vec<_>>();
        write_json(&path, &execution_invocations)?;
        Ok(relative_to_task(&self.root, &path))
    }

    pub fn write_markdown_artifact(&self, step_id: &str, markdown: &str) -> Result<String> {
        let relative = self.stage_markdown_artifact(step_id, markdown)?;
        self.persist_step_pointer(step_id, |step| step.artifact = Some(relative.clone()))?;
        Ok(relative)
    }

    /// The caller publishes the pointer with the checkpoint in one metadata write.
    pub(crate) fn stage_markdown_artifact(&self, step_id: &str, markdown: &str) -> Result<String> {
        validate_step_id(step_id)?;
        let markdown = markdown.trim();
        if markdown.is_empty() {
            bail!("markdown artifact '{step_id}' cannot be empty");
        }
        let execution = self.acquire_execution_for_write(step_id, None)?;
        let path = execution.output_path(StepArtifactFormat::Markdown);
        write_atomic_text(&path, markdown)?;
        Ok(relative_to_task(&self.root, &path))
    }

    pub fn read_markdown_artifact(&self, step_id: &str) -> Result<String> {
        let path = self
            .latest_execution(step_id)?
            .output_path(StepArtifactFormat::Markdown);
        let markdown = fs::read_to_string(&path)
            .with_context(|| format!("reading Markdown artifact for step '{step_id}' at {path}"))?;
        if markdown.trim().is_empty() {
            bail!("empty Markdown artifact for step '{step_id}' at {path}");
        }
        Ok(markdown)
    }

    fn append_question_locked<T: Serialize>(&self, dir: &Utf8Path, value: &T) -> Result<String> {
        let index = next_file_index(dir, "question")?;
        let path = write_numbered_json(dir, "question", index, value)?;
        Ok(relative_to_task(&self.root, &path))
    }

    /// The history file may survive an interrupted publish. Only the metadata
    /// transaction makes the question and its matching checkpoint actionable.
    pub(crate) fn publish_waiting_question<T: Serialize>(
        &self,
        metadata: &mut TaskMetadata,
        step_id: &str,
        value: &T,
    ) -> Result<()> {
        self.publish_question_with_error(metadata, step_id, value, None)
    }

    pub(crate) fn publish_question_with_error<T: Serialize>(
        &self,
        metadata: &mut TaskMetadata,
        step_id: &str,
        value: &T,
        error: Option<&str>,
    ) -> Result<()> {
        let dir = self.acquire_execution_for_write(step_id, None)?.root();
        self.publish_runtime_metadata(metadata, |metadata| {
            if step_id == "plan"
                && metadata
                    .step("replan")
                    .is_some_and(|s| s.status == StepStatus::Skipped)
            {
                metadata.step_mut("replan")?.pending_question = None;
            }
            let step = metadata.step_mut(step_id)?;
            step.mark_waiting_for_user();
            step.pending_question = Some(self.append_question_locked(&dir, value)?);
            if let Some(error) = error {
                metadata.update_step(step_id, |step| {
                    step.error = Some(error.to_owned());
                    if step.started_at.is_some() {
                        step.completed_at = Some(OffsetDateTime::now_utc());
                    }
                })?;
            }
            metadata.set_status(TaskStatus::WaitingForUser);
            Ok(())
        })?;
        self.sync_parent_subtask(metadata)
    }

    pub(crate) fn publish_checkpoint_approval(
        &self,
        metadata: &mut TaskMetadata,
        step_id: &str,
    ) -> Result<()> {
        self.publish_runtime_metadata(metadata, |metadata| {
            metadata.step_mut(step_id)?.pending_question = None;
            metadata.set_status(TaskStatus::Stopped);
            Ok(())
        })?;
        self.sync_parent_subtask(metadata)
    }

    pub fn write_question<T: Serialize>(&self, step_id: &str, value: &T) -> Result<String> {
        validate_step_id(step_id)?;
        self.with_locked_metadata(|mut metadata| {
            let dir = self
                .ensure_execution_locked(&mut metadata, step_id, None)?
                .root();
            let relative = self.append_question_locked(&dir, value)?;
            if update_step_pointer(&mut metadata, step_id, |step| {
                step.pending_question = Some(relative.clone());
            }) {
                self.persist_metadata(&metadata)?;
            }
            Ok(relative)
        })
    }

    pub fn remove_question(&self, step_id: &str) -> Result<()> {
        validate_step_id(step_id)?;
        self.persist_step_pointer(step_id, |step| step.pending_question = None)
    }

    pub fn append_plan_revision(
        &self,
        plan_step: &str,
        approval_step: &str,
        feedback: &str,
    ) -> Result<PlanRevision> {
        validate_step_id(plan_step)?;
        validate_step_id(approval_step)?;
        let plan = self.read_markdown_artifact(plan_step)?;
        self.append_numbered_json_record(plan_step, |index| PlanRevision {
            index,
            plan_step: plan_step.to_owned(),
            approval_step: approval_step.to_owned(),
            feedback: feedback.to_owned(),
            plan,
            rejected_at: OffsetDateTime::now_utc(),
        })
    }

    pub fn latest_plan_revision(&self, plan_step: &str) -> Result<Option<PlanRevision>> {
        validate_step_id(plan_step)?;
        self.latest_numbered_entry(|revision: &PlanRevision| revision.plan_step == plan_step)
    }

    pub(crate) fn active_plan_revision(
        &self,
        metadata: &TaskMetadata,
        step: &str,
    ) -> Result<Option<PlanRevision>> {
        if !metadata.has_replan() {
            return self.latest_plan_revision(step);
        }
        // A crash before publishing a send-back may leave a newer, uncommitted entry.
        let Some(index) = metadata
            .step(step)
            .and_then(|s| s.retry_state.planning_revision)
        else {
            return Ok(None);
        };
        self.latest_numbered_entry(|r: &PlanRevision| r.plan_step == step && r.index == index)?
            .with_context(|| format!("Missing {step} revision {index}"))
            .map(Some)
    }

    pub fn append_review_rework(
        &self,
        review_step: &str,
        implement_step: &str,
        feedback: &str,
    ) -> Result<ReviewRework> {
        self.append_review_rework_with_automatic(review_step, implement_step, feedback, false)
    }

    pub fn append_review_rework_with_automatic(
        &self,
        review_step: &str,
        implement_step: &str,
        feedback: &str,
        automatic: bool,
    ) -> Result<ReviewRework> {
        validate_step_id(review_step)?;
        validate_step_id(implement_step)?;
        let review = self.read_artifact(review_step)?;
        self.record_review_rework(
            review_step,
            implement_step,
            feedback,
            automatic,
            review,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record_review_rework(
        &self,
        review_step: &str,
        implement_step: &str,
        feedback: &str,
        automatic: bool,
        review: Value,
        selected_indices: Option<Vec<usize>>,
        effort: Option<ReviewEffortDecision>,
    ) -> Result<ReviewRework> {
        self.append_numbered_json_record(review_step, |index| ReviewRework {
            effort: effort.map(|mut d| {
                d.index = index;
                d
            }),
            index,
            review_step: review_step.to_owned(),
            implement_step: implement_step.to_owned(),
            feedback: feedback.to_owned(),
            automatic,
            review,
            selected_indices,
            requested_at: OffsetDateTime::now_utc(),
        })
    }

    pub fn latest_review_rework(&self, implement_step: &str) -> Result<Option<ReviewRework>> {
        validate_step_id(implement_step)?;
        self.latest_numbered_entry(|rework: &ReviewRework| {
            configuration_id(&rework.implement_step) == configuration_id(implement_step)
        })
    }

    pub fn review_reworks_for_step(&self, implement_step: &str) -> Result<Vec<ReviewRework>> {
        validate_step_id(implement_step)?;
        self.matching_numbered_entries(|rework: &ReviewRework| {
            configuration_id(&rework.implement_step) == configuration_id(implement_step)
        })
    }

    pub fn review_reworks_with_sequence_for_step(
        &self,
        implement_step: &str,
    ) -> Result<Vec<(Option<u32>, ReviewRework)>> {
        validate_step_id(implement_step)?;
        self.matching_numbered_entries_with_sequence(|rework: &ReviewRework| {
            configuration_id(&rework.implement_step) == configuration_id(implement_step)
        })
    }

    pub fn append_test_rework(
        &self,
        tests_step: &str,
        implement_step: &str,
        feedback: &str,
        automatic: bool,
    ) -> Result<TestRework> {
        validate_step_id(tests_step)?;
        validate_step_id(implement_step)?;
        let tests = self.read_artifact(tests_step)?;
        self.append_test_rework_from_value(tests_step, implement_step, feedback, automatic, tests)
    }

    pub fn append_test_rework_from_value(
        &self,
        tests_step: &str,
        implement_step: &str,
        feedback: &str,
        automatic: bool,
        tests: Value,
    ) -> Result<TestRework> {
        validate_step_id(tests_step)?;
        validate_step_id(implement_step)?;
        self.append_numbered_json_record(tests_step, |index| TestRework {
            index,
            tests_step: tests_step.to_owned(),
            implement_step: implement_step.to_owned(),
            feedback: feedback.to_owned(),
            automatic,
            tests,
            requested_at: OffsetDateTime::now_utc(),
        })
    }

    pub fn latest_test_rework(&self, implement_step: &str) -> Result<Option<TestRework>> {
        validate_step_id(implement_step)?;
        self.latest_numbered_entry(|rework: &TestRework| {
            configuration_id(&rework.implement_step) == configuration_id(implement_step)
        })
    }

    pub fn test_reworks_for_step(&self, tests_step: &str) -> Result<Vec<TestRework>> {
        validate_step_id(tests_step)?;
        self.matching_numbered_entries(|entry: &TestRework| entry.tests_step == tests_step)
    }

    pub(crate) fn automatic_test_reworks_with_sequence(
        &self,
    ) -> Result<Vec<(Option<u32>, TestRework)>> {
        self.matching_numbered_entries_with_sequence(|entry: &TestRework| entry.automatic)
    }

    pub fn append_failure_retry(
        &self,
        step: &str,
        feedback: &str,
        error: &str,
        automatic: bool,
    ) -> Result<FailureRetry> {
        validate_step_id(step)?;
        self.append_numbered_json_record(step, |index| FailureRetry {
            index,
            step: step.to_owned(),
            feedback: feedback.to_owned(),
            error: error.to_owned(),
            automatic,
            requested_at: OffsetDateTime::now_utc(),
        })
    }

    pub fn failure_retries_for_step(&self, step: &str) -> Result<Vec<FailureRetry>> {
        validate_step_id(step)?;
        self.matching_numbered_entries(|entry: &FailureRetry| entry.step == step)
    }

    pub fn append_step_retry_feedback(
        &self,
        step: &str,
        feedback: &str,
    ) -> Result<StepRetryFeedback> {
        let metadata = self.read_metadata()?;
        let format = metadata
            .graph
            .as_ref()
            .and_then(|graph| graph.step(configuration_id(step)))
            .map(|step| step.artifact_format)
            .unwrap_or_default();
        let artifact = match format {
            StepArtifactFormat::Json => self.read_artifact(step)?,
            StepArtifactFormat::Markdown => Value::String(self.read_markdown_artifact(step)?),
        };
        self.append_numbered_json_record(step, |index| StepRetryFeedback {
            index,
            step: step.to_owned(),
            feedback: feedback.to_owned(),
            artifact,
            requested_at: OffsetDateTime::now_utc(),
        })
    }

    pub fn latest_step_retry_feedback(&self, step: &str) -> Result<Option<StepRetryFeedback>> {
        validate_step_id(step)?;
        self.latest_numbered_entry(|entry: &StepRetryFeedback| entry.step == step)
    }

    pub(crate) fn checkpoint_retry_feedback(
        &self,
        execution: u32,
    ) -> Result<Option<StepRetryFeedback>> {
        Ok(self
            .matching_numbered_entries_with_sequence(|_: &StepRetryFeedback| true)?
            .into_iter()
            .rev()
            .find_map(|(sequence, entry)| (sequence == Some(execution)).then_some(entry)))
    }

    pub fn append_step_user_answer(
        &self,
        step: &str,
        question: &str,
        answer: Value,
    ) -> Result<StepUserAnswer> {
        self.append_step_user_answer_with_kind(
            step,
            question,
            answer,
            StepUserAnswerKind::Clarification,
        )
    }

    pub fn append_step_user_answer_with_kind(
        &self,
        step: &str,
        question: &str,
        answer: Value,
        kind: StepUserAnswerKind,
    ) -> Result<StepUserAnswer> {
        validate_step_id(step)?;
        self.append_numbered_json_record(step, |index| StepUserAnswer {
            index,
            step: step.to_owned(),
            question: question.to_owned(),
            answer,
            kind,
            answered_at: OffsetDateTime::now_utc(),
        })
    }

    pub fn step_user_answers(&self, step: &str) -> Result<Vec<StepUserAnswer>> {
        validate_step_id(step)?;
        self.matching_numbered_entries(|entry: &StepUserAnswer| entry.step == step)
    }

    /// Live answers can be recorded without a WaitingForUser invocation.
    pub(crate) fn has_provider_answer(
        &self,
        sequence: u32,
        parent: &str,
        invocation: &str,
    ) -> Result<bool> {
        Ok(self
            .matching_numbered_entries_with_sequence(|a: &StepUserAnswer| {
                a.step == parent
                    && match a.kind {
                        StepUserAnswerKind::ReviewEffort => false,
                        StepUserAnswerKind::Clarification => parent == invocation,
                        StepUserAnswerKind::ResolverClarification => parent != invocation,
                        StepUserAnswerKind::TerminalControl => true,
                    }
            })?
            .iter()
            .any(|(owner, _)| *owner == Some(sequence)))
    }

    /// Scope replay by execution sequence. A resumed Plan can have its start time
    /// adjusted, and an earlier Replan's answers must stay in history only.
    pub(crate) fn replayable_step_answers(&self, step: &str) -> Result<Vec<StepUserAnswer>> {
        if step != "replan" {
            return self.step_user_answers(step);
        }
        let origin = self
            .read_metadata()?
            .step(step)
            .and_then(|s| s.retry_state.original_plan)
            .context("Missing originating Plan execution")?;
        Ok(self
            .matching_numbered_entries_with_sequence(|a: &StepUserAnswer| a.step == step)?
            .into_iter()
            .filter_map(|(sequence, answer)| (sequence > Some(origin)).then_some(answer))
            .collect())
    }

    pub fn write_patch_artifacts(&self, step_id: &str, patch: &[u8]) -> Result<Option<String>> {
        self.write_step_and_final_patch(step_id, patch, patch)
    }
    pub(crate) fn write_step_and_final_patch(
        &self,
        step_id: &str,
        patch: &[u8],
        cumulative: &[u8],
    ) -> Result<Option<String>> {
        let execution = self.acquire_execution_for_write(step_id, None)?;
        let step_path = execution.patch_path();
        if crate::git::is_blank_patch(patch) {
            remove_file_if_exists(&step_path)?;
            self.write_final_patch(cumulative)?;
            self.persist_step_pointer(step_id, |step| step.patch = None)?;
            return Ok(None);
        }
        let patch_rel = self.write_optional_patch(step_path, patch)?;
        self.write_final_patch(cumulative)?;
        self.persist_step_pointer(step_id, |step| step.patch = patch_rel.clone())?;
        Ok(patch_rel)
    }

    pub fn write_final_patch(&self, patch: &[u8]) -> Result<Option<String>> {
        self.read_metadata()?;
        let path = self.final_patch_path();
        if crate::git::is_blank_patch(patch) {
            remove_file_if_exists(path)?;
            return Ok(None);
        }
        self.write_optional_patch(path, patch)
    }

    pub fn write_execution_patch_file(
        &self,
        step_id: &str,
        file_name: &str,
        patch: &[u8],
    ) -> Result<Option<String>> {
        super::paths::validate_auxiliary_name(file_name)?;
        let execution = self.acquire_execution_for_write(step_id, None)?;
        self.write_optional_patch(execution.file_path(file_name), patch)
    }

    fn write_optional_patch(&self, path: Utf8PathBuf, patch: &[u8]) -> Result<Option<String>> {
        if crate::git::is_blank_patch(patch) {
            return Ok(None);
        }
        write_atomic_bytes(&path, patch)?;
        Ok(Some(relative_to_task(&self.root, &path)))
    }

    pub fn append_history_event(
        &self,
        kind: &str,
        message: &str,
        related_step_id: Option<&str>,
    ) -> Result<()> {
        if message.trim().is_empty() {
            return Ok(());
        }
        let dir = task_history_dir(&self.root);
        let event = TaskHistoryEvent {
            timestamp: OffsetDateTime::now_utc(),
            kind: kind.to_owned(),
            message: message.to_owned(),
            related_step_id: related_step_id.map(str::to_owned),
        };
        self.with_locked_metadata(|_| {
            let index = next_file_index(&dir, "event")?;
            write_numbered_json(&dir, "event", index, &event)?;
            Ok(())
        })
    }

    fn ensure_execution_layout_task(&self) -> Result<TaskMetadata> {
        let path = self.metadata_path();
        let metadata = super::json::read_task_metadata(&path).map_err(|error| {
            match error.downcast::<UnsupportedRecord>() {
                Ok(unsupported) => unsupported.into(),
                Err(error) => error.context(format!(
                    "reading task '{}' under the execution-v1 storage layout",
                    self.task_id
                )),
            }
        })?;
        if metadata.id != self.task_id || metadata.storage_layout != TaskStorageLayout::ExecutionV1
        {
            bail!(
                "task '{}' was not found under the execution-v1 storage layout",
                self.task_id
            );
        }
        metadata.validate_execution_identities()?;
        Ok(metadata)
    }

    pub(super) fn ensure_metadata_matches_store(&self, metadata: &TaskMetadata) -> Result<()> {
        if metadata.id != self.task_id {
            bail!(
                "metadata task id '{}' does not match store task '{}'",
                metadata.id,
                self.task_id
            );
        }
        metadata.validate_execution_identities()
    }

    fn persist_step_pointer(
        &self,
        step_id: &str,
        update: impl FnOnce(&mut StepTaskMetadata),
    ) -> Result<()> {
        self.mutate_current_metadata(|metadata| {
            Ok(update_step_pointer(metadata, step_id, update))
        })?;
        Ok(())
    }

    fn patch_execution(
        &self,
        metadata: &TaskMetadata,
        saved: &TaskMetadata,
        step_id: &str,
    ) -> Result<ExecutionArtifactStore> {
        let execution = self.latest_execution_from(saved, step_id)?;
        // A prior snapshot can still describe a valid earlier attempt. Verify
        // its identity against history, then select from the saved executions.
        let snapshot = metadata
            .latest_step_execution(step_id)
            .unwrap_or(&execution.record);
        if !saved
            .execution(snapshot.sequence)
            .is_some_and(|record| record.same_identity(snapshot))
        {
            bail!("inconsistent patch execution for step '{step_id}'");
        }
        for (source, record) in [(metadata, snapshot), (saved, &execution.record)] {
            if let Some(pointer) = source.step(step_id).and_then(|step| step.patch.as_deref())
                && pointer
                    != relative_to_task(&self.root, &execution_patch_path(&self.root, record))
            {
                bail!("inconsistent patch pointer '{pointer}' for step '{step_id}'");
            }
        }
        Ok(execution)
    }

    fn latest_step_patch_path(
        &self,
        metadata: &TaskMetadata,
        saved: &TaskMetadata,
    ) -> Result<Utf8PathBuf> {
        for step in metadata.steps.iter().filter(|step| step.patch.is_some()) {
            if saved.step(&step.id).is_none_or(|step| step.patch.is_none()) {
                bail!("inconsistent patch pointer for step '{}'", step.id);
            }
        }
        let mut latest: Option<ExecutionArtifactStore> = None;
        for step in saved.steps.iter().filter(|step| step.patch.is_some()) {
            validate_step_id(&step.id)?;
            let execution = self.patch_execution(metadata, saved, &step.id)?;
            if latest
                .as_ref()
                .is_none_or(|old| execution.record.sequence > old.record.sequence)
            {
                latest = Some(execution);
            }
        }
        latest
            .map(|execution| execution.patch_path())
            .ok_or_else(|| anyhow!("run '{}' does not contain a patch artifact", metadata.id))
    }

    pub(crate) fn sync_parent_subtask(&self, metadata: &TaskMetadata) -> Result<()> {
        let Some(parent_subtask) = metadata.parent_subtask.as_ref() else {
            return Ok(());
        };
        let base = self.storage_base()?;
        if parent_subtask.workflow.is_some() {
            return Ok(());
        }
        let parent_store = match ArtifactStore::find_from(&base, parent_subtask.parent_task_id) {
            Ok(store) => store,
            Err(error) if error.is::<UnsupportedRecord>() => return Ok(()),
            Err(error) => return Err(error),
        };
        // Queue claims and cancellation take the enqueue lock before task metadata.
        // Keep that order and exclude claims until the new aggregate is published.
        let queue = crate::queue::QueueStore::new(base.clone());
        let claim = queue.acquire_task_delivery_enqueue_lock()?;
        let mut completed_without_patch = false;
        let parent = parent_store.mutate_current_metadata(|parent| {
            if !matches!(parent.kind, TaskKind::SubtaskGroup { .. }) {
                return Ok(false);
            }
            let Some(subtasks) = parent.subtasks.as_ref() else {
                return Ok(false);
            };

            let mut first_non_completed = None;
            let mut latest_completed_patch = None;
            for child in &subtasks.children {
                let child_metadata = ArtifactStore::open(&base, child.task_id)?.read_metadata()?;
                if child_metadata.status == TaskStatus::Completed
                    && child_metadata.no_change().is_some()
                {
                    latest_completed_patch.get_or_insert(None);
                    continue;
                }
                if child_metadata.status == TaskStatus::Completed {
                    let patch_path = task_final_patch_path(&task_root(&base, child.task_id));
                    latest_completed_patch = Some(patch_path.try_exists()?.then_some(patch_path));
                } else if first_non_completed.is_none() {
                    first_non_completed = Some(child_metadata.status);
                }
            }

            match latest_completed_patch {
                Some(Some(patch_path)) => {
                    copy_file_atomic(&patch_path, parent_store.final_patch_path()).with_context(
                        || {
                            format!(
                                "copying subtask patch {patch_path} to parent task {}",
                                parent.id
                            )
                        },
                    )?;
                }
                Some(None) => {
                    crate::queue::cancel_active_task_delivery_items_locked(
                        &queue,
                        &claim,
                        parent.id,
                        "Subtask group no longer has a patch to deliver",
                    )?;
                    remove_file_if_exists(parent_store.final_patch_path())?;
                    completed_without_patch = first_non_completed.is_none();
                }
                None => {}
            }

            let mut next_status = first_non_completed.unwrap_or(TaskStatus::Completed);
            if next_status == TaskStatus::Completed
                && crate::checkout_gate::has_patch(&parent_store)?
            {
                crate::task_runner::archive_previous_delivery(&parent_store, parent)?;
                crate::checkout_gate::register(&base, parent)?;
                next_status = TaskStatus::CompletedPendingDelivery;
            }
            if parent.status != next_status {
                parent.set_status(next_status);
            } else {
                parent.touch();
            }
            Ok(true)
        })?;
        if completed_without_patch {
            crate::checkout_gate::finish(&base, &parent, false)?;
        }
        Ok(())
    }

    fn append_numbered_json_record<T>(
        &self,
        step_id: &str,
        build: impl FnOnce(usize) -> T,
    ) -> Result<T>
    where
        T: DeserializeOwned + NumberedJsonRecord + Serialize,
    {
        self.with_locked_metadata(|mut metadata| {
            let execution = self.ensure_execution_locked(&mut metadata, step_id, None)?;
            let index = next_index(self.scan_records::<T>(&metadata, true, |_, _, _, _| {})?)?;
            let record = build(index);
            write_numbered_json(&execution.root(), T::PREFIX, index, &record)?;
            Ok(record)
        })
    }

    fn latest_numbered_entry<T>(&self, mut matches: impl FnMut(&T) -> bool) -> Result<Option<T>>
    where
        T: DeserializeOwned + NumberedJsonRecord,
    {
        let mut latest: Option<T> = None;
        self.scan_records(&self.read_metadata()?, false, |_, _, _, record: T| {
            if matches(&record)
                && latest
                    .as_ref()
                    .is_none_or(|old| record.index() >= old.index())
            {
                latest = Some(record);
            }
        })?;
        Ok(latest)
    }

    fn matching_numbered_entries<T>(&self, matches: impl FnMut(&T) -> bool) -> Result<Vec<T>>
    where
        T: DeserializeOwned + NumberedJsonRecord,
    {
        Ok(self
            .matching_numbered_entries_with_sequence(matches)?
            .into_iter()
            .map(|(_, record)| record)
            .collect())
    }

    fn matching_numbered_entries_with_sequence<T>(
        &self,
        mut matches: impl FnMut(&T) -> bool,
    ) -> Result<Vec<(Option<u32>, T)>>
    where
        T: DeserializeOwned + NumberedJsonRecord,
    {
        let mut entries = Vec::new();
        self.scan_records(
            &self.read_metadata()?,
            false,
            |sequence, _, _, record: T| {
                if matches(&record) {
                    entries.push((sequence, record));
                }
            },
        )?;
        entries.sort_by_key(|(_, value)| value.index());
        Ok(entries)
    }

    pub(super) fn validate_scanned_history(
        root: &Utf8Path,
        metadata: &TaskMetadata,
    ) -> Result<HashMap<u32, Option<RetryCause>>> {
        metadata
            .validate_execution_identities()
            .map_err(|error| UnsupportedRecord(format!("{root}: {error:#}")))?;
        Self {
            root: root.to_owned(),
            task_id: metadata.id,
            transcript_writes: Default::default(),
        }
        .validate_history(metadata)
    }

    fn validate_history(
        &self,
        metadata: &TaskMetadata,
    ) -> Result<HashMap<u32, Option<RetryCause>>> {
        fn entry_signature(path: &Utf8Path, relative: &str) -> Option<TaskHistorySignatureEntry> {
            let meta = fs::symlink_metadata(path.as_std_path()).ok()?;
            let kind = if crate::path_containment::redirected(&meta) {
                3
            } else if meta.is_dir() {
                1
            } else {
                2
            };
            Some(TaskHistorySignatureEntry {
                path: relative.to_owned(),
                kind,
                len: meta.len(),
                modified: meta
                    .modified()
                    .ok()
                    .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|duration| duration.as_nanos()),
            })
        }
        fn push_dir_entries(
            entries: &mut Vec<TaskHistorySignatureEntry>,
            dir: &Utf8Path,
            label: &str,
        ) {
            if let Some(dir_entry) = entry_signature(dir, label) {
                entries.push(dir_entry);
            }
            let Ok(read_dir) = dir.read_dir_utf8() else {
                entries.push(TaskHistorySignatureEntry {
                    path: format!("{label}:missing"),
                    kind: 0,
                    len: 0,
                    modified: None,
                });
                return;
            };
            let mut children = Vec::new();
            for child in read_dir.flatten() {
                let name = child.file_name().to_owned();
                let relative = format!("{label}/{name}");
                children.push(entry_signature(child.path(), &relative).unwrap_or(
                    TaskHistorySignatureEntry {
                        path: relative,
                        kind: 0,
                        len: 0,
                        modified: None,
                    },
                ));
            }
            children.sort_by(|left, right| left.path.cmp(&right.path));
            entries.extend(children);
        }
        fn validation_metadata_fingerprint(metadata: &TaskMetadata) -> u64 {
            use std::hash::{Hash, Hasher};

            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            metadata.id.hash(&mut hasher);
            metadata.workflow_id.hash(&mut hasher);
            metadata.claude_acp_backed.hash(&mut hasher);
            metadata.step_executions.len().hash(&mut hasher);
            for execution in &metadata.step_executions {
                execution.sequence.hash(&mut hasher);
                execution.step_id.hash(&mut hasher);
                execution.attempt.hash(&mut hasher);
                execution.execution_dir.hash(&mut hasher);
                execution
                    .started_at
                    .unix_timestamp_nanos()
                    .hash(&mut hasher);
                execution
                    .retry_cause
                    .as_ref()
                    .map(std::mem::discriminant)
                    .hash(&mut hasher);
                execution.transcripts.len().hash(&mut hasher);
                for transcript in &execution.transcripts {
                    transcript.request.filename().hash(&mut hasher);
                }
            }
            if let Some(graph) = &metadata.graph {
                graph.steps().len().hash(&mut hasher);
                for step in graph.steps() {
                    step.id.hash(&mut hasher);
                    if !step.output_schema.is_null() {
                        step.output_schema.to_string().hash(&mut hasher);
                    }
                }
            }
            hasher.finish()
        }
        fn history_signature(root: &Utf8Path, metadata: &TaskMetadata) -> TaskHistorySignature {
            let mut entries = Vec::new();
            if let Some(root_entry) = entry_signature(root, ".") {
                entries.push(root_entry);
            }
            if let Ok(read_dir) = root.read_dir_utf8() {
                let mut root_children = Vec::new();
                for child in read_dir.flatten() {
                    let name = child.file_name().to_owned();
                    if let Some(entry) = entry_signature(child.path(), &name) {
                        root_children.push(entry);
                    }
                }
                root_children.sort_by(|left, right| left.path.cmp(&right.path));
                entries.extend(root_children);
            }
            push_dir_entries(&mut entries, &task_history_dir(root), "history");
            for execution in &metadata.step_executions {
                let dir = task_execution_path(root, &execution.execution_dir);
                push_dir_entries(&mut entries, &dir, &execution.execution_dir);
            }
            TaskHistorySignature {
                metadata_fingerprint: validation_metadata_fingerprint(metadata),
                entries,
            }
        }
        let root_redirected = self
            .root
            .symlink_metadata()
            .is_ok_and(|meta| crate::path_containment::redirected(&meta));
        let cache_key = (!root_redirected).then(|| {
            std::fs::canonicalize(self.root.as_std_path())
                .ok()
                .and_then(|path| path.to_str().map(str::to_owned))
                .unwrap_or_else(|| self.root.as_str().to_owned())
        });
        let signature = cache_key
            .as_ref()
            .map(|_| history_signature(&self.root, metadata));
        if let (Some(cache_key), Some(signature)) = (cache_key.as_deref(), signature.as_ref()) {
            let cache = super::store::validation_cache()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some((cached_signature, retries)) = cache.get(cache_key)
                && cached_signature == signature
            {
                return Ok(retries.clone());
            }
        }
        // Opening the store itself reads history, before a caller can check
        // an individual execution path. Check each component before descent.
        let containment_roots = crate::path_containment::ContainmentRoots::from_existing_dirs([(
            self.root(),
            "task directory",
        )])?;
        let check = |path: &Utf8Path| -> Result<bool> {
            match path.symlink_metadata() {
                Ok(meta) if crate::path_containment::redirected(&meta) => {
                    bail!("Redirected task history: {path}")
                }
                Ok(_) => Ok(true),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
                Err(e) => Err(e.into()),
            }
        };
        let mut retries = HashMap::new();
        for entry in self.root.read_dir_utf8()? {
            let entry = entry?;
            if entry.file_name().starts_with("muse-") && entry.path().extension() == Some("json") {
                check(entry.path())?;
                crate::muse::Recovery::validate(entry.path())?;
            }
            if entry.file_name().starts_with("acp-") && entry.path().extension() == Some("json") {
                check(entry.path())?;
                let provider = crate::harness_adapters::AcpRecovery::validate_record(entry.path())?;
                if provider == Some(crate::workflows::types::HarnessKind::Claude)
                    && !metadata.claude_acp_backed
                {
                    return Err(super::UnsupportedRecord(format!(
                        "{}: Claude Code recovery requires a marked task",
                        entry.path()
                    ))
                    .into());
                }
            }
        }
        let mut tests_indexes = std::collections::HashSet::new();
        for (sequence, dir) in self.numbered_record_dirs(metadata) {
            if !check(&dir)? {
                continue;
            }
            let execution = sequence.and_then(|seq| metadata.execution(seq));
            for entry in dir.read_dir_utf8()? {
                let entry = entry?;
                let path = entry.path();
                let name = entry.file_name();
                if matches!(path.extension(), Some("json" | "md")) {
                    check(path)?;
                }
                let validate_owner = |step: &str| -> Result<()> {
                    if step == "checks" || execution.is_none_or(|e| e.step_id != step) {
                        return Err(
                            UnsupportedRecord(format!("{path}: inconsistent step {step}")).into(),
                        );
                    }
                    Ok(())
                };
                match name {
                    GIT_CONFLICT_CONTINUATION_FILE => {
                        read_json::<GitConflictResolutionContinuation>(path)?;
                        continue;
                    }
                    "post_conflict_tests.json" => {
                        read_json::<crate::workflows::types::RunTestsResult>(path)?;
                        continue;
                    }
                    name if name == "transcript.md"
                        || execution.is_some_and(|e| {
                            e.transcripts.iter().any(|t| t.request.filename() == name)
                        }) =>
                    {
                        let file = containment_roots.resolve_existing_relative_file(
                            &dir,
                            Utf8Path::new(name),
                            "transcript",
                        )?;
                        super::transcript::validate_transcript_file(&File::open(file)?, path)?;
                        continue;
                    }
                    "output.json" => {
                        let value: Value = read_json(path)?;
                        if let Some(step) = execution.and_then(|e| {
                            metadata.graph.as_ref()?.step(configuration_id(&e.step_id))
                        }) && !step.output_schema.is_null()
                        {
                            validate_json(&value, &step.output_schema)
                                .map_err(|error| UnsupportedRecord(format!("{path}: {error}")))?;
                        }
                        continue;
                    }
                    _ => {}
                }
                if name == "post_conflict_checks.json" {
                    return Err(UnsupportedRecord(path.to_string()).into());
                }
                if name == "harness-invocations.json" {
                    let history: Value = read_json(path)?;
                    super::json::validate_claude_references(
                        path,
                        &history,
                        metadata.claude_acp_backed,
                    )?;
                    serde_json::from_value::<Vec<HarnessInvocationAudit>>(history)
                        .map_err(|error| UnsupportedRecord(format!("{path}: {error}")))?;
                    continue;
                }
                let Some((prefix, _)) = super::records::numbered_json_name(name) else {
                    continue;
                };
                match prefix {
                    "question" => {
                        let question =
                            read_json::<crate::user_questions::QueuedUserQuestion>(path)?;
                        if question.task_id != metadata.id
                            || sequence
                                .and_then(|seq| metadata.execution(seq))
                                .is_some_and(|e| e.step_id != question.step_id)
                        {
                            return Err(UnsupportedRecord(format!(
                                "{path}: inconsistent question identity"
                            ))
                            .into());
                        }
                    }
                    PlanRevision::PREFIX => {
                        read_json::<PlanRevision>(path)?;
                    }
                    ReviewRework::PREFIX => {
                        let record = read_json::<ReviewRework>(path)?;
                        let review: crate::workflows::types::ReviewResultV3 =
                            serde_json::from_value(record.review)
                                .map_err(|error| UnsupportedRecord(format!("{path}: {error}")))?;
                        if review.blockers.len() > 20
                            || review
                                .blockers
                                .iter()
                                .any(|blocker| blocker.issue.trim().is_empty())
                            || record.selected_indices.is_some_and(|indices| {
                                indices.iter().any(|i| *i >= review.blockers.len())
                            })
                        {
                            return Err(UnsupportedRecord(format!(
                                "{path}: invalid review selection"
                            ))
                            .into());
                        }
                    }
                    TestRework::PREFIX => {
                        let record = read_json::<TestRework>(path)?;
                        if record.tests_step == "checks" || !tests_indexes.insert(record.index) {
                            return Err(UnsupportedRecord(format!(
                                "{path}: invalid test rework identity"
                            ))
                            .into());
                        }
                        serde_json::from_value::<crate::workflows::types::RunTestsResult>(
                            record.tests,
                        )
                        .map_err(|error| UnsupportedRecord(format!("{path}: {error}")))?;
                    }
                    FailureRetry::PREFIX => {
                        let retry = read_json::<FailureRetry>(path)?;
                        validate_owner(&retry.step)?;
                        // Only an unambiguous record owned by the preceding attempt
                        // establishes why the next implementation started.
                        if metadata.workflow_id == "plan_implement_review"
                            && configuration_id(&retry.step) == "implement"
                            && let Some(previous) = execution
                            && let Some(next) = metadata
                                .step_execution(&retry.step, previous.attempt.saturating_add(1))
                            && next.retry_cause.is_none()
                            && previous.started_at <= retry.requested_at
                            && retry.requested_at <= next.started_at
                        {
                            let cause = if retry.automatic {
                                RetryCause::Automatic
                            } else {
                                RetryCause::Manual
                            };
                            retries
                                .entry(next.sequence)
                                .and_modify(|value| *value = None)
                                .or_insert(Some(cause));
                        }
                    }
                    StepRetryFeedback::PREFIX => {
                        validate_owner(&read_json::<StepRetryFeedback>(path)?.step)?;
                    }
                    StepUserAnswer::PREFIX => {
                        validate_owner(&read_json::<StepUserAnswer>(path)?.step)?;
                    }
                    "event" => {
                        read_json::<TaskHistoryEvent>(path)?;
                    }
                    "check-rework" | "dependency-check" => {
                        return Err(UnsupportedRecord(path.to_string()).into());
                    }
                    _ => {}
                }
            }
        }
        if let (Some(cache_key), Some(signature)) = (cache_key, signature) {
            let mut cache = super::store::validation_cache()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if cache.len() >= 1024 {
                cache.clear();
            }
            cache.insert(cache_key, (signature, retries.clone()));
        }
        Ok(retries)
    }

    fn scan_records<T: DeserializeOwned + NumberedJsonRecord>(
        &self,
        metadata: &TaskMetadata,
        allocating: bool,
        mut visit: impl FnMut(Option<u32>, usize, &Utf8Path, T),
    ) -> Result<usize> {
        let mut highest = 0;
        let mut paths = Vec::new();
        let mut indexes = HashMap::new();
        for (sequence, dir) in self.numbered_record_dirs(metadata) {
            let files = scan_numbered_files(&dir, T::PREFIX, allocating, |index, path| {
                if T::PREFIX == TestRework::PREFIX
                    && let Some(other) = indexes.insert(index, path.to_owned())
                {
                    bail!(
                        "duplicate test rework index {index} at {} and {}",
                        other.display(),
                        path.display()
                    );
                }
                let path = Utf8Path::from_path(path).context("non-UTF-8 history path")?;
                paths.push((sequence, index, path.to_owned()));
                Ok(())
            })?;
            highest = highest.max(files);
        }
        // Detect collisions before a malformed file can be quarantined.
        let mut records = HashMap::new();
        for (sequence, file_index, path) in paths {
            if let Some(record) = super::json::try_read_json_or_quarantine::<T>(
                path.as_std_path(),
                "numbered history",
            )? {
                let index = record.index();
                if T::PREFIX == TestRework::PREFIX
                    && let Some(other) = records.insert(index, path.clone())
                {
                    bail!("duplicate test rework record index {index} at {other} and {path}");
                }
                highest = highest.max(index);
                if metadata
                    .plan_member()
                    .is_none_or(|p| sequence.is_none_or(|n| n > p.superseded_through))
                {
                    visit(sequence, file_index, &path, record);
                }
            }
        }
        Ok(highest)
    }

    fn numbered_record_dirs(
        &self,
        metadata: &TaskMetadata,
    ) -> impl Iterator<Item = (Option<u32>, Utf8PathBuf)> {
        metadata
            .step_executions
            .iter()
            .map(|execution| {
                (
                    Some(execution.sequence),
                    task_execution_path(&self.root, &execution.execution_dir),
                )
            })
            .chain(std::iter::once((None, task_history_dir(&self.root))))
    }

    fn numbered_record_path<T: NumberedJsonRecord>(
        &self,
        index: usize,
        fallback_step: Option<&str>,
    ) -> Utf8PathBuf {
        let file_name = format!("{}-{index:04}.json", T::PREFIX);
        if let Ok(metadata) = self.read_metadata() {
            for (_, dir) in self.numbered_record_dirs(&metadata) {
                let path = dir.join(&file_name);
                if path.exists() {
                    return path;
                }
            }
            if let Some(record) =
                fallback_step.and_then(|step| metadata.latest_step_execution(step))
            {
                return task_execution_file_path(&self.root, &record.execution_dir, &file_name);
            }
        }
        task_history_dir(&self.root).join(file_name)
    }
}

fn update_step_pointer(
    metadata: &mut TaskMetadata,
    step_id: &str,
    update: impl FnOnce(&mut StepTaskMetadata),
) -> bool {
    let Some(step) = metadata.steps.iter_mut().find(|step| step.id == step_id) else {
        return false;
    };
    update(step);
    metadata.touch();
    true
}

fn preserve_user_owned_metadata_fields(metadata: &mut TaskMetadata, current: TaskMetadata) {
    for execution in &mut metadata.step_executions {
        if let Some(previous) = current.execution(execution.sequence) {
            execution
                .transcripts
                .retain(|t| !matches!(t.request, TranscriptRequest::Explain { .. }));
            execution.transcripts.extend(
                previous
                    .transcripts
                    .iter()
                    .filter(|t| matches!(t.request, TranscriptRequest::Explain { .. }))
                    .cloned(),
            );
        }
    }
    for previous in current.steps {
        if let Ok(step) = metadata.step_mut(&previous.id) {
            step.explanation_usage = previous.explanation_usage;
        }
    }
    metadata.labels = current.labels;
    metadata.favorite = current.favorite;
    if metadata.github_issue_closure.is_none() {
        metadata.github_issue_closure = current.github_issue_closure;
    }
    if metadata.tracker_source.is_none() && current.tracker_source.is_some() {
        metadata.tracker_source = current.tracker_source.clone();
        if metadata.github_source.is_none() {
            metadata.github_source = current.github_source.clone();
        }
    } else if let (Some(target_source), Some(current_source)) = (
        metadata.tracker_source.as_mut(),
        current.tracker_source.as_ref(),
    ) && target_source.provider == current_source.provider
        && target_source.remote_id == current_source.remote_id
    {
        target_source
            .original_labels
            .clone_from(&current_source.original_labels);
        target_source.labels.clone_from(&current_source.labels);
        target_source
            .label_colors
            .clone_from(&current_source.label_colors);
        if metadata.github_source.is_none() && current.github_source.is_some() {
            metadata.github_source = current.github_source.clone();
        } else if let (Some(target_gh), Some(current_gh)) = (
            metadata.github_source.as_mut(),
            current.github_source.as_ref(),
        ) && target_gh.issue_id == current_gh.issue_id
        {
            target_gh
                .original_labels
                .clone_from(&current_gh.original_labels);
            target_gh.labels.clone_from(&current_gh.labels);
            target_gh.label_colors.clone_from(&current_gh.label_colors);
        }
    }
    if metadata.tracker_claim.is_none() && current.tracker_claim.is_some() {
        metadata.tracker_claim = current.tracker_claim;
        if let (Some(target_source), Some(current_source)) = (
            metadata.tracker_source.as_mut(),
            current.tracker_source.as_ref(),
        ) && target_source.provider == current_source.provider
            && target_source.remote_id == current_source.remote_id
        {
            target_source
                .remote_status
                .clone_from(&current_source.remote_status);
            target_source
                .remote_assignees
                .clone_from(&current_source.remote_assignees);
        }
    }
    if let Some(current_sync) = current.tracker_plan_sync {
        let take_current = match metadata.tracker_plan_sync.as_ref() {
            None => true,
            Some(target_sync) => {
                (current_sync.synced_at, current_sync.synced_sequence)
                    >= (target_sync.synced_at, target_sync.synced_sequence)
            }
        };
        if take_current {
            metadata.tracker_plan_sync = Some(current_sync);
        }
    }
    if let Some(options) = metadata.runtime_options.as_mut() {
        if let Some(source) = metadata.tracker_source.as_ref()
            && options.tracker_source().is_none_or(|existing| {
                existing.provider == source.provider && existing.remote_id == source.remote_id
            })
        {
            *options = options.clone().with_tracker_source(source.clone());
        }
        if let Some(github) = metadata.github_source.as_ref()
            && options
                .github_source()
                .is_none_or(|existing| existing.issue_id == github.issue_id)
        {
            *options = options.clone().with_github_source(github.clone());
        }
    }
}

fn read_text_or_empty(path: &Utf8Path, description: &str) -> Result<String> {
    if !path.exists() {
        return Ok(String::new());
    }
    fs::read_to_string(path).with_context(|| format!("reading {description} {path}"))
}

fn write_optional_text(path: Utf8PathBuf, text: &str) -> Result<()> {
    if text.trim().is_empty() {
        remove_file_if_exists(path)
    } else {
        write_atomic_text(path, text)
    }
}

fn latest_prefixed_file(dir: &Utf8Path, prefix: &str) -> Option<Utf8PathBuf> {
    let mut latest = None;
    scan_numbered_files(dir, prefix, false, |index, path| {
        if latest.as_ref().is_none_or(|(old, _)| index >= *old) {
            latest = Some((index, path.to_owned()));
        }
        Ok(())
    })
    .ok()?;
    Utf8PathBuf::from_path_buf(latest?.1).ok()
}

fn append_text_file(path: &Utf8Path, text: &str) -> Result<()> {
    if text.is_empty() {
        return Ok(());
    }
    ensure_parent_dir(path.as_std_path())?;
    use std::io::Write as _;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    file.write_all(text.as_bytes())?;
    file.flush()?;
    Ok(())
}

#[cfg(test)]
mod execution_path_tests {
    fn tempdir() -> std::io::Result<crate::test_support::TestTempDir> {
        crate::test_support::TestTempDir::new()
    }

    use super::*;

    #[test]
    fn execution_artifact_paths_preserve_v1_layout_and_filenames() {
        let temp = tempdir().unwrap();
        let target = utf8_path_buf(temp.path().to_path_buf(), "test temp directory").unwrap();
        let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
        let store = ArtifactStore::create(&target, &metadata).unwrap();
        let plan = store.acquire_execution_for_write("plan", None).unwrap();

        assert_eq!(plan.root(), store.root().join("01-plan"));
        assert_eq!(plan.prompt_path(), plan.root().join("prompt.md"));
        assert_eq!(plan.stdout_path(), plan.root().join("stdout.log"));
        assert_eq!(plan.stderr_path(), plan.root().join("stderr.log"));
        assert_eq!(plan.transcript_path(), plan.root().join("transcript.md"));
        assert_eq!(
            plan.harness_invocations_path(),
            plan.root().join("harness-invocations.json")
        );
        assert_eq!(
            plan.output_path(StepArtifactFormat::Json),
            plan.root().join("output.json")
        );
        assert_eq!(
            plan.output_path(StepArtifactFormat::Markdown),
            plan.root().join("plan.md")
        );
        assert_eq!(plan.patch_path(), plan.root().join("patch.patch"));
        assert_eq!(
            plan.auxiliary_path("diagnostics.log").unwrap(),
            plan.root().join("diagnostics.log")
        );
        assert_eq!(
            plan.auxiliary_path("nested/diagnostics.log")
                .unwrap_err()
                .to_string(),
            "artifact file name cannot contain path separators: nested/diagnostics.log"
        );

        let implement = store
            .acquire_execution_for_write("implement", None)
            .unwrap();
        assert_eq!(implement.root(), store.root().join("02-implement"));
        assert_eq!(
            implement.output_path(StepArtifactFormat::Markdown),
            implement.root().join("output.md")
        );
    }

    #[test]
    fn validate_history_cache_rejects_corrupt_or_modified_records() {
        let temp = tempdir().unwrap();
        let target = utf8_path_buf(temp.path().to_path_buf(), "test temp directory").unwrap();
        let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
        let store = ArtifactStore::create(&target, &metadata).unwrap();
        let plan = store.acquire_execution_for_write("plan", None).unwrap();
        std::fs::create_dir_all(plan.root()).unwrap();
        let valid_transcript = crate::artifacts::encode_transcript_event(
            &crate::artifacts::TranscriptEvent::agent("hello"),
        )
        .unwrap();
        std::fs::write(plan.transcript_path(), &valid_transcript).unwrap();

        // First open validates and seeds the signature cache; second open hits cache cleanly.
        assert!(ArtifactStore::open(&target, metadata.id).is_ok());
        assert!(ArtifactStore::open(&target, metadata.id).is_ok());

        // Introducing a retired v2 transcript marker must immediately invalidate the cache
        // and reject without rewriting the unsupported file.
        let corrupt = "<!-- forgra:transcript-v2 {} -->\nlegacy\n";
        std::fs::write(plan.transcript_path(), corrupt).unwrap();
        assert!(ArtifactStore::open(&target, metadata.id).is_err());
        assert_eq!(
            std::fs::read_to_string(plan.transcript_path()).unwrap(),
            corrupt
        );
    }
}

#[cfg(test)]
#[path = "tests/store.rs"]
mod ownership_tests;
