use super::*;
use std::{
    fs::{File, OpenOptions, TryLockError},
    thread,
    time::{Duration, Instant},
};

use crate::id_validation::validate_step_id;

const METADATA_LOCKS_DIR: &str = "task-locks";
const EXECUTION_LOCK_FILE: &str = "execution.lock";
const METADATA_LOCK_POLL: Duration = Duration::from_millis(10);
const METADATA_LOCK_TIMEOUT: Duration = Duration::from_secs(10);

struct MetadataWriteLock {
    file: File,
}

impl Drop for MetadataWriteLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

pub(crate) struct TaskExecutionLock {
    file: File,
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
    transcript_format: TaskTranscriptFormat,
}

#[derive(Debug, Clone)]
pub struct ExecutionArtifactStore {
    task_root: Utf8PathBuf,
    record: StepExecutionRecord,
    transcript_format: TaskTranscriptFormat,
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
        let encoded = encode_transcript_event_for_format(event, self.transcript_format)?;
        append_text_file(&self.transcript_path(), &encoded)
    }

    pub fn harness_invocations_path(&self) -> Utf8PathBuf {
        self.file_path("harness-invocations.json")
    }

    pub fn output_path(&self, format: StepArtifactFormat) -> Utf8PathBuf {
        let file_name = match format {
            StepArtifactFormat::Json => "output.json",
            StepArtifactFormat::Markdown if self.record.step_id == "plan" => "plan.md",
            StepArtifactFormat::Markdown => "output.md",
        };
        self.file_path(file_name)
    }

    pub fn patch_path(&self) -> Utf8PathBuf {
        self.file_path("patch.patch")
    }

    pub(crate) fn delivery_rework_patch_path(&self) -> Utf8PathBuf {
        self.file_path("delivery-rework.patch")
    }

    pub fn auxiliary_path(&self, file_name: &str) -> Result<Utf8PathBuf> {
        if file_name.contains('/') || file_name.contains('\\') {
            bail!("artifact file name cannot contain path separators: {file_name}");
        }
        Ok(self.file_path(file_name))
    }
}

impl ArtifactStore {
    fn load_execution_v1(root: Utf8PathBuf, task_id: Uuid) -> Result<Self> {
        let mut store = Self {
            root,
            task_id,
            transcript_format: TaskTranscriptFormat::LegacyV2,
        };
        store.transcript_format = store.ensure_execution_layout_task()?.transcript_format;
        Ok(store)
    }

    fn execution_store(&self, record: StepExecutionRecord) -> ExecutionArtifactStore {
        ExecutionArtifactStore {
            task_root: self.root.clone(),
            record,
            transcript_format: self.transcript_format,
        }
    }

    pub fn create(target: &Utf8Path, metadata: &TaskMetadata) -> Result<Self> {
        let root = task_root(target, metadata.id);
        fs::create_dir_all(&root)?;
        let existing_metadata_path = task_metadata_path(&root);
        if existing_metadata_path.is_file()
            && let Ok(existing) = read_json::<TaskMetadata>(&existing_metadata_path)
            && existing.transcript_format != metadata.transcript_format
        {
            bail!(
                "cannot change task '{}' transcript format from {:?} to {:?}",
                metadata.id,
                existing.transcript_format,
                metadata.transcript_format
            );
        }

        let store = Self {
            root,
            task_id: metadata.id,
            transcript_format: metadata.transcript_format,
        };
        store.replace_metadata(metadata)?;
        Ok(store)
    }

    pub fn open(base: &Utf8Path, task_id: Uuid) -> Result<Self> {
        let root = task_root(base, task_id);
        if !root.exists() {
            bail!("task '{task_id}' was not found under {}", base);
        }

        Self::load_execution_v1(root, task_id)
    }

    pub fn find_from(base: &Utf8Path, task_id: Uuid) -> Result<Self> {
        let direct = task_root(base, task_id);
        if direct.exists() {
            return Self::load_execution_v1(direct, task_id);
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
        let mut metadata = self.read_metadata()?;
        let attempt = attempt.unwrap_or_else(|| {
            metadata
                .step(step_id)
                .map(|step| step.attempts.max(1))
                .unwrap_or(1)
        });
        if let Some(record) = metadata.step_execution(step_id, attempt).cloned() {
            return Ok(self.execution_store(record));
        }
        metadata.record_artifact_execution_start(
            step_id,
            attempt,
            None,
            None,
            Vec::new(),
            OffsetDateTime::now_utc(),
        );
        let record = metadata
            .step_execution(step_id, attempt)
            .cloned()
            .expect("newly recorded execution must be present");
        self.write_runtime_metadata_preserving_user_fields(&mut metadata)?;
        Ok(self.execution_store(record))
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
        self.latest_execution(step_id)
            .expect("transcript path requires a recorded execution")
            .transcript_path()
    }

    pub fn attempt_transcript_artifact_path(&self, step_id: &str, attempt: u32) -> Utf8PathBuf {
        self.step_execution(step_id, attempt)
            .expect("attempt transcript path requires a recorded execution")
            .transcript_path()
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
        let existing = self.numbered_record_path::<PlanRevision>(index);
        if existing.exists() {
            return existing;
        }
        self.latest_execution("plan")
            .map(|execution| execution.root().join(format!("revision-{index:04}.json")))
            .unwrap_or(existing)
    }

    pub fn review_rework_path(&self, index: usize) -> Utf8PathBuf {
        self.numbered_record_path::<ReviewRework>(index)
    }

    pub fn check_rework_path(&self, index: usize) -> Utf8PathBuf {
        self.numbered_record_path::<CheckRework>(index)
    }

    pub fn failure_retry_path(&self, index: usize) -> Utf8PathBuf {
        self.numbered_record_path::<FailureRetry>(index)
    }

    pub fn step_retry_feedback_path(&self, index: usize) -> Utf8PathBuf {
        self.numbered_record_path::<StepRetryFeedback>(index)
    }

    pub fn step_user_answer_path(&self, index: usize) -> Utf8PathBuf {
        self.numbered_record_path::<StepUserAnswer>(index)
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
        if step_id == FINAL_PATCH_SELECTOR {
            let path = self.final_patch_path();
            if path.exists() {
                return Ok(path);
            }
            return self.latest_step_patch_path(metadata);
        }
        validate_step_id(step_id)?;
        Ok(self.patch_path(step_id))
    }

    pub fn read_metadata(&self) -> Result<TaskMetadata> {
        super::json::read_task_metadata(&self.metadata_path())
    }

    pub fn replace_metadata(&self, metadata: &TaskMetadata) -> Result<()> {
        let _lock = self.acquire_metadata_write_lock()?;
        self.ensure_metadata_matches_store(metadata)?;
        write_json(self.metadata_path(), metadata)
    }

    pub(crate) fn replace_metadata_and_sync_parent_subtask(
        &self,
        metadata: &TaskMetadata,
    ) -> Result<()> {
        self.replace_metadata(metadata)?;
        self.sync_parent_subtask(metadata)
    }

    pub(crate) fn try_acquire_execution_lock(&self) -> Result<Option<TaskExecutionLock>> {
        let path = self.root.join(EXECUTION_LOCK_FILE);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .with_context(|| format!("opening task execution lock {path}"))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(TaskExecutionLock { file })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => {
                Err(error).with_context(|| format!("locking task execution {path}"))
            }
        }
    }

    pub(crate) fn acquire_execution_lock(&self) -> Result<TaskExecutionLock> {
        self.try_acquire_execution_lock()?.ok_or_else(|| {
            anyhow!(
                "task '{}' already has an active execution owner",
                self.task_id
            )
        })
    }

    pub fn write_runtime_metadata_preserving_user_fields(
        &self,
        metadata: &mut TaskMetadata,
    ) -> Result<()> {
        let _lock = self.acquire_metadata_write_lock()?;
        self.ensure_metadata_matches_store(metadata)?;
        let path = self.metadata_path();
        let current = read_json::<TaskMetadata>(&path)
            .with_context(|| format!("reading existing task metadata {}", path.as_str()))?;
        if current.id != metadata.id {
            bail!(
                "existing metadata for task '{}' cannot be overwritten by task '{}'",
                current.id,
                metadata.id
            );
        }
        for execution in current.step_executions.iter().cloned() {
            if !metadata
                .step_executions
                .iter()
                .any(|candidate| candidate.sequence == execution.sequence)
            {
                metadata.step_executions.push(execution);
            }
        }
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
        write_json(path, metadata)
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

    fn mutate_current_metadata(
        &self,
        update: impl FnOnce(&mut TaskMetadata) -> Result<bool>,
    ) -> Result<TaskMetadata> {
        let _lock = self.acquire_metadata_write_lock()?;
        let path = self.metadata_path();
        let mut metadata = read_json::<TaskMetadata>(&path)
            .with_context(|| format!("reading existing task metadata {}", path.as_str()))?;
        self.ensure_metadata_matches_store(&metadata)?;
        if update(&mut metadata)? {
            write_json(path, &metadata)?;
        }
        Ok(metadata)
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

    pub fn set_task_status(&self, metadata: &mut TaskMetadata, status: TaskStatus) -> Result<()> {
        metadata.set_status(status);
        self.write_runtime_metadata_preserving_user_fields_and_sync_parent_subtask(metadata)
    }

    pub fn write_prompt(&self, step_id: &str, prompt: &str) -> Result<()> {
        validate_step_id(step_id)?;
        let execution = self.acquire_execution_for_write(step_id, None)?;
        write_atomic_text(execution.prompt_path(), prompt)?;
        Ok(())
    }

    pub fn write_logs(&self, step_id: &str, stdout: &str, stderr: &str) -> Result<()> {
        validate_step_id(step_id)?;
        if stdout.trim().is_empty() && stderr.trim().is_empty() {
            return Ok(());
        }
        let execution = self.acquire_execution_for_write(step_id, None)?;
        write_optional_text(execution.stdout_path(), stdout)?;
        write_optional_text(execution.stderr_path(), stderr)?;
        Ok(())
    }

    pub fn append_stdout_log(&self, step_id: &str, text: &str) -> Result<()> {
        validate_step_id(step_id)?;
        if text.is_empty() {
            return Ok(());
        }
        let execution = self.acquire_execution_for_write(step_id, None)?;
        append_text_file(&execution.stdout_path(), text)
    }

    pub fn append_stderr_log(&self, step_id: &str, text: &str) -> Result<()> {
        validate_step_id(step_id)?;
        if text.is_empty() {
            return Ok(());
        }
        let execution = self.acquire_execution_for_write(step_id, None)?;
        append_text_file(&execution.stderr_path(), text)
    }

    pub fn read_logs(&self, step_id: &str) -> Result<(String, String)> {
        validate_step_id(step_id)?;
        let execution = self.latest_execution(step_id)?;
        Ok((
            read_text_or_empty(&execution.stdout_path(), "stdout log")?,
            read_text_or_empty(&execution.stderr_path(), "stderr log")?,
        ))
    }

    pub fn read_log_tails(&self, step_id: &str) -> Result<(String, String)> {
        validate_step_id(step_id)?;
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

    pub fn append_step_transcript_artifact(
        &self,
        step_id: &str,
        attempt: u32,
        stdout: &str,
        stderr: &str,
    ) -> Result<String> {
        validate_step_id(step_id)?;
        let path = self
            .acquire_execution_for_write(step_id, Some(attempt))?
            .transcript_path();
        let is_new = !path.exists();
        ensure_parent_dir(path.as_std_path())?;
        use std::io::Write as _;
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)?;
        if is_new {
            writeln!(file, "# {step_id} Transcript\n")?;
        }
        writeln!(file, "## Attempt {attempt}\n")?;
        write_transcript_stream_section(&mut file, "stdout", stdout)?;
        write_transcript_stream_section(&mut file, "stderr", stderr)?;
        file.flush()?;
        Ok(relative_to_task(&self.root, &path))
    }

    pub fn ensure_attempt_transcript_artifact(
        &self,
        step_id: &str,
        attempt: u32,
    ) -> Result<String> {
        validate_step_id(step_id)?;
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
        let path = self
            .acquire_execution_for_write(step_id, Some(attempt))?
            .transcript_path();
        append_text_file(
            &path,
            &format!("{}{text}{TRANSCRIPT_END_MARKER}", kind.marker()),
        )
    }

    pub(crate) fn append_attempt_transcript_event(
        &self,
        step_id: &str,
        attempt: u32,
        event: &TranscriptEvent,
    ) -> Result<()> {
        validate_step_id(step_id)?;
        let path = self
            .acquire_execution_for_write(step_id, Some(attempt))?
            .transcript_path();
        let encoded = encode_transcript_event_for_format(event, self.transcript_format)?;
        if try_coalesce_attempt_transcript_event(&path, event, self.transcript_format)
            .unwrap_or(false)
        {
            return Ok(());
        }
        append_text_file(&path, &encoded)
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
        validate_step_id(step_id)?;
        let execution = self.acquire_execution_for_write(step_id, attempt)?;
        let path = execution.auxiliary_path(file_name)?;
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
        self.persist_step_artifact_pointer(step_id, Some(relative.clone()))?;
        Ok(relative)
    }

    pub fn read_artifact(&self, step_id: &str) -> Result<Value> {
        validate_step_id(step_id)?;
        read_json(
            self.latest_execution(step_id)?
                .output_path(StepArtifactFormat::Json),
        )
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
        validate_step_id(step_id)?;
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
        validate_step_id(step_id)?;
        let markdown = markdown.trim();
        if markdown.is_empty() {
            bail!("markdown artifact '{step_id}' cannot be empty");
        }
        let execution = self.acquire_execution_for_write(step_id, None)?;
        let path = execution.output_path(StepArtifactFormat::Markdown);
        write_atomic_text(&path, markdown)?;
        let relative = relative_to_task(&self.root, &path);
        self.persist_step_artifact_pointer(step_id, Some(relative.clone()))?;
        Ok(relative)
    }

    pub fn read_markdown_artifact(&self, step_id: &str) -> Result<String> {
        validate_step_id(step_id)?;
        let path = self
            .latest_execution(step_id)?
            .output_path(StepArtifactFormat::Markdown);
        Ok(fs::read_to_string(path)?)
    }

    pub fn write_question<T: Serialize>(&self, step_id: &str, value: &T) -> Result<String> {
        validate_step_id(step_id)?;
        let execution = self.acquire_execution_for_write(step_id, None)?;
        let dir = execution.root();
        let index = next_prefixed_file_index(&dir, "question")?;
        let path = dir.join(format!("question-{index:04}.json"));
        write_json(&path, value)?;
        let relative = relative_to_task(&self.root, &path);
        self.mutate_current_metadata(|metadata| {
            let Some(step) = metadata.steps.iter_mut().find(|step| step.id == step_id) else {
                return Ok(false);
            };
            step.pending_question = Some(relative.clone());
            metadata.touch();
            Ok(true)
        })?;
        Ok(relative)
    }

    pub fn remove_question(&self, step_id: &str) -> Result<()> {
        validate_step_id(step_id)?;
        self.mutate_current_metadata(|metadata| {
            let Some(step) = metadata.steps.iter_mut().find(|step| step.id == step_id) else {
                return Ok(false);
            };
            step.pending_question = None;
            metadata.touch();
            Ok(true)
        })?;
        Ok(())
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
        self.append_numbered_json_record(Some(plan_step), |index| PlanRevision {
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
        self.append_numbered_json_record(Some(review_step), |index| ReviewRework {
            index,
            review_step: review_step.to_owned(),
            implement_step: implement_step.to_owned(),
            feedback: feedback.to_owned(),
            automatic,
            review,
            requested_at: OffsetDateTime::now_utc(),
        })
    }

    pub fn latest_review_rework(&self, implement_step: &str) -> Result<Option<ReviewRework>> {
        validate_step_id(implement_step)?;
        self.latest_numbered_entry(|rework: &ReviewRework| rework.implement_step == implement_step)
    }

    pub fn review_reworks_for_step(&self, implement_step: &str) -> Result<Vec<ReviewRework>> {
        validate_step_id(implement_step)?;
        self.matching_numbered_entries(|rework: &ReviewRework| {
            rework.implement_step == implement_step
        })
    }

    pub fn review_reworks_with_sequence_for_step(
        &self,
        implement_step: &str,
    ) -> Result<Vec<(Option<u32>, ReviewRework)>> {
        validate_step_id(implement_step)?;
        self.matching_numbered_entries_with_sequence(|rework: &ReviewRework| {
            rework.implement_step == implement_step
        })
    }

    pub fn append_check_rework(
        &self,
        check_step: &str,
        implement_step: &str,
        feedback: &str,
        automatic: bool,
    ) -> Result<CheckRework> {
        validate_step_id(check_step)?;
        validate_step_id(implement_step)?;
        let checks = self.read_artifact(check_step)?;
        self.append_check_rework_from_value(check_step, implement_step, feedback, automatic, checks)
    }

    pub fn append_check_rework_from_value(
        &self,
        check_step: &str,
        implement_step: &str,
        feedback: &str,
        automatic: bool,
        checks: Value,
    ) -> Result<CheckRework> {
        validate_step_id(check_step)?;
        validate_step_id(implement_step)?;
        self.append_numbered_json_record(Some(check_step), |index| CheckRework {
            index,
            check_step: check_step.to_owned(),
            implement_step: implement_step.to_owned(),
            feedback: feedback.to_owned(),
            automatic,
            checks,
            requested_at: OffsetDateTime::now_utc(),
        })
    }

    pub fn latest_check_rework(&self, implement_step: &str) -> Result<Option<CheckRework>> {
        validate_step_id(implement_step)?;
        self.latest_numbered_entry(|rework: &CheckRework| rework.implement_step == implement_step)
    }

    pub fn check_reworks_for_step(&self, check_step: &str) -> Result<Vec<CheckRework>> {
        validate_step_id(check_step)?;
        self.matching_numbered_entries(|entry: &CheckRework| entry.check_step == check_step)
    }

    pub(crate) fn automatic_check_reworks_with_sequence(
        &self,
    ) -> Result<Vec<(Option<u32>, CheckRework)>> {
        self.matching_numbered_entries_with_sequence(|entry: &CheckRework| entry.automatic)
    }

    pub fn append_failure_retry(
        &self,
        step: &str,
        feedback: &str,
        error: &str,
        automatic: bool,
    ) -> Result<FailureRetry> {
        validate_step_id(step)?;
        self.append_numbered_json_record(Some(step), |index| FailureRetry {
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
        validate_step_id(step)?;
        let artifact = self.read_artifact(step)?;
        self.append_numbered_json_record(Some(step), |index| StepRetryFeedback {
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
        self.append_numbered_json_record(Some(step), |index| StepUserAnswer {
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

    pub fn write_patch_artifacts(&self, step_id: &str, patch: &str) -> Result<Option<String>> {
        validate_step_id(step_id)?;
        let execution = self.acquire_execution_for_write(step_id, None)?;
        let step_path = execution.patch_path();
        if patch.trim().is_empty() {
            remove_file_if_exists(&step_path)?;
            remove_file_if_exists(self.final_patch_path())?;
            self.persist_step_patch_pointer(step_id, None)?;
            return Ok(None);
        }
        let patch_rel = self.write_optional_patch(step_path, patch)?;
        self.write_optional_patch(self.final_patch_path(), patch)?;
        self.persist_step_patch_pointer(step_id, patch_rel.clone())?;
        Ok(patch_rel)
    }

    pub fn write_final_patch(&self, patch: &str) -> Result<Option<String>> {
        let path = self.final_patch_path();
        if patch.trim().is_empty() {
            remove_file_if_exists(path)?;
            return Ok(None);
        }
        self.write_optional_patch(path, patch)
    }

    pub fn write_execution_patch_file(
        &self,
        step_id: &str,
        file_name: &str,
        patch: &str,
    ) -> Result<Option<String>> {
        validate_step_id(step_id)?;
        let execution = self.acquire_execution_for_write(step_id, None)?;
        self.write_optional_patch(execution.auxiliary_path(file_name)?, patch)
    }

    fn write_optional_patch(&self, path: Utf8PathBuf, patch: &str) -> Result<Option<String>> {
        if patch.trim().is_empty() {
            return Ok(None);
        }
        write_atomic_text(&path, patch)?;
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
        let _lock = self.acquire_metadata_write_lock()?;
        let dir = task_history_dir(&self.root);
        let index = next_prefixed_file_index(&dir, "event")?;
        let event = TaskHistoryEvent {
            timestamp: OffsetDateTime::now_utc(),
            kind: kind.to_owned(),
            message: message.to_owned(),
            related_step_id: related_step_id.map(str::to_owned),
        };
        write_json(dir.join(format!("event-{index:04}.json")), &event)
    }

    fn ensure_execution_layout_task(&self) -> Result<TaskMetadata> {
        let path = self.metadata_path();
        let metadata = super::json::read_task_metadata(&path).map_err(|error| {
            if let Ok(unsupported) = error.downcast::<UnsupportedHarness>() {
                return unsupported.into();
            }
            anyhow!(
                "task '{}' was not found under the execution-v1 storage layout",
                self.task_id
            )
        })?;
        if metadata.id != self.task_id || metadata.storage_layout != TaskStorageLayout::ExecutionV1
        {
            bail!(
                "task '{}' was not found under the execution-v1 storage layout",
                self.task_id
            );
        }
        Ok(metadata)
    }

    fn ensure_metadata_matches_store(&self, metadata: &TaskMetadata) -> Result<()> {
        if metadata.id != self.task_id {
            bail!(
                "cannot write metadata for task '{}' through store for task '{}'",
                metadata.id,
                self.task_id
            );
        }
        if metadata.transcript_format != self.transcript_format {
            bail!(
                "cannot change task '{}' transcript format from {:?} to {:?}",
                self.task_id,
                self.transcript_format,
                metadata.transcript_format
            );
        }
        Ok(())
    }

    fn persist_step_artifact_pointer(&self, step_id: &str, path: Option<String>) -> Result<()> {
        self.mutate_current_metadata(|metadata| {
            let Some(step) = metadata.steps.iter_mut().find(|step| step.id == step_id) else {
                return Ok(false);
            };
            step.artifact = path;
            metadata.touch();
            Ok(true)
        })?;
        Ok(())
    }

    fn persist_step_patch_pointer(&self, step_id: &str, path: Option<String>) -> Result<()> {
        self.mutate_current_metadata(|metadata| {
            let Some(step) = metadata.steps.iter_mut().find(|step| step.id == step_id) else {
                return Ok(false);
            };
            step.patch = path;
            metadata.touch();
            Ok(true)
        })?;
        Ok(())
    }

    fn latest_step_patch_path(&self, metadata: &TaskMetadata) -> Result<Utf8PathBuf> {
        for step in metadata.steps.iter().rev() {
            if step.patch.is_none() {
                continue;
            }
            validate_step_id(&step.id)?;
            let path = self.patch_path(&step.id);
            if path.exists() {
                return Ok(path);
            }
        }
        Err(anyhow!(
            "run '{}' does not contain a patch artifact",
            metadata.id
        ))
    }

    fn sync_parent_subtask(&self, metadata: &TaskMetadata) -> Result<()> {
        let Some(parent_subtask) = metadata.parent_subtask.as_ref() else {
            return Ok(());
        };
        let base = self.storage_base()?;
        let parent_store = match ArtifactStore::find_from(&base, parent_subtask.parent_task_id) {
            Ok(store) => store,
            Err(error) if error.is::<UnsupportedHarness>() => return Ok(()),
            Err(error) => return Err(error),
        };
        let mut parent = parent_store.read_metadata()?;
        if !matches!(parent.kind, TaskKind::SubtaskGroup { .. }) {
            return Ok(());
        }
        let Some(subtasks) = parent.subtasks.as_ref() else {
            return Ok(());
        };

        let mut first_non_completed = None;
        let mut latest_completed_patch = None;
        for child in &subtasks.children {
            let child_metadata = read_task_dependency_metadata(&base, child.task_id)?;
            if child_metadata.status == TaskStatus::Completed {
                let patch_path = task_final_patch_path(&task_root(&base, child.task_id));
                latest_completed_patch = Some(patch_path.exists().then_some(patch_path));
            } else if first_non_completed.is_none() {
                first_non_completed = Some(child_metadata.status);
            }
        }

        match latest_completed_patch {
            Some(Some(patch_path)) => {
                copy_file_atomic(&patch_path, parent_store.final_patch_path()).with_context(
                    || {
                        format!(
                            "copying latest completed subtask patch {patch_path} to parent task {}",
                            parent.id
                        )
                    },
                )?;
            }
            Some(None) => {
                remove_file_if_exists(parent_store.final_patch_path())?;
            }
            None => {}
        }

        let mut next_status = first_non_completed.unwrap_or(TaskStatus::Completed);
        if next_status == TaskStatus::Completed && parent_store.final_patch_path().exists() {
            next_status = TaskStatus::CompletedPendingDelivery;
        }
        if parent.status != next_status {
            parent.set_status(next_status);
        } else {
            parent.touch();
        }
        parent_store.write_runtime_metadata_preserving_user_fields(&mut parent)?;
        Ok(())
    }

    fn append_numbered_json_record<T>(
        &self,
        step_id: Option<&str>,
        build: impl FnOnce(usize) -> T,
    ) -> Result<T>
    where
        T: DeserializeOwned + NumberedJsonRecord + Serialize,
    {
        let execution_dir = step_id
            .map(|step_id| {
                self.acquire_execution_for_write(step_id, None)
                    .map(|store| store.root())
            })
            .transpose()?;
        let _lock = self.acquire_metadata_write_lock()?;
        let index = self.next_numbered_index::<T>()?;
        let record = build(index);
        let dir = execution_dir.unwrap_or_else(|| task_history_dir(&self.root));
        write_json(dir.join(format!("{}-{index:04}.json", T::PREFIX)), &record)?;
        Ok(record)
    }

    fn next_numbered_index<T>(&self) -> Result<usize>
    where
        T: DeserializeOwned + NumberedJsonRecord,
    {
        let max_record_index = self
            .read_numbered_json_dir::<T>()?
            .into_iter()
            .map(|record| record.index())
            .max();
        let max_file_index = self.max_numbered_json_file_index::<T>()?;
        Ok(max_record_index
            .into_iter()
            .chain(max_file_index)
            .max()
            .map_or(1, |index| index.saturating_add(1)))
    }

    fn latest_numbered_entry<T>(&self, matches: impl FnMut(&T) -> bool) -> Result<Option<T>>
    where
        T: DeserializeOwned + NumberedJsonRecord,
    {
        Ok(self
            .read_numbered_json_dir::<T>()?
            .into_iter()
            .filter(matches)
            .max_by_key(NumberedJsonRecord::index))
    }

    fn matching_numbered_entries<T>(&self, matches: impl FnMut(&T) -> bool) -> Result<Vec<T>>
    where
        T: DeserializeOwned + NumberedJsonRecord,
    {
        let mut entries = self
            .read_numbered_json_dir::<T>()?
            .into_iter()
            .filter(matches)
            .collect::<Vec<_>>();
        entries.sort_by_key(NumberedJsonRecord::index);
        Ok(entries)
    }

    fn matching_numbered_entries_with_sequence<T>(
        &self,
        mut matches: impl FnMut(&T) -> bool,
    ) -> Result<Vec<(Option<u32>, T)>>
    where
        T: DeserializeOwned + NumberedJsonRecord,
    {
        let mut entries = self
            .read_numbered_json_dir_with_sequence::<T>()?
            .into_iter()
            .filter(|(_, value)| matches(value))
            .collect::<Vec<_>>();
        entries.sort_by_key(|(_, value)| value.index());
        Ok(entries)
    }

    fn read_numbered_json_dir<T>(&self) -> Result<Vec<T>>
    where
        T: DeserializeOwned + NumberedJsonRecord,
    {
        Ok(self
            .read_numbered_json_dir_with_sequence::<T>()?
            .into_iter()
            .map(|(_, value)| value)
            .collect())
    }

    fn read_numbered_json_dir_with_sequence<T>(&self) -> Result<Vec<(Option<u32>, T)>>
    where
        T: DeserializeOwned + NumberedJsonRecord,
    {
        let mut values = Vec::new();
        for (sequence, dir) in self.numbered_record_dirs_with_sequence()? {
            if !dir.exists() {
                continue;
            }
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                if !entry.file_type()?.is_file() {
                    continue;
                }
                let file_name = entry.file_name();
                let Some(file_name) = file_name.to_str() else {
                    continue;
                };
                if !file_name.starts_with(&format!("{}-", T::PREFIX))
                    || !file_name.ends_with(".json")
                {
                    continue;
                }
                if let Some(value) = read_json_or_quarantine(entry.path(), "numbered history") {
                    values.push((sequence, value));
                }
            }
        }
        Ok(values)
    }

    fn max_numbered_json_file_index<T>(&self) -> Result<Option<usize>>
    where
        T: NumberedJsonRecord,
    {
        let mut max_index = None;
        for dir in self.numbered_record_dirs()? {
            max_index = max_index.max(max_numbered_json_file_index_in_dir(&dir, T::PREFIX)?);
            if dir.exists() {
                max_index = max_index.max(max_numbered_json_file_index_in_dir(
                    &dir.join(".corrupt"),
                    T::PREFIX,
                )?);
            }
        }
        Ok(max_index)
    }

    fn numbered_record_dirs(&self) -> Result<Vec<Utf8PathBuf>> {
        Ok(self
            .numbered_record_dirs_with_sequence()?
            .into_iter()
            .map(|(_, dir)| dir)
            .collect())
    }

    fn numbered_record_dirs_with_sequence(&self) -> Result<Vec<(Option<u32>, Utf8PathBuf)>> {
        let metadata = self.read_metadata()?;
        let mut dirs = metadata
            .step_executions
            .iter()
            .map(|execution| {
                (
                    Some(execution.sequence),
                    task_execution_path(&self.root, &execution.execution_dir),
                )
            })
            .collect::<Vec<_>>();
        dirs.push((None, task_history_dir(&self.root)));
        Ok(dirs)
    }

    fn numbered_record_path<T: NumberedJsonRecord>(&self, index: usize) -> Utf8PathBuf {
        let file_name = format!("{}-{index:04}.json", T::PREFIX);
        self.numbered_record_dirs()
            .unwrap_or_default()
            .into_iter()
            .map(|dir| dir.join(&file_name))
            .find(|path| path.exists())
            .unwrap_or_else(|| task_history_dir(&self.root).join(file_name))
    }
}

fn preserve_user_owned_metadata_fields(metadata: &mut TaskMetadata, current: TaskMetadata) {
    metadata.transcript_format = current.transcript_format;
    metadata.labels = current.labels;
    metadata.favorite = current.favorite;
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

fn next_prefixed_file_index(dir: &Utf8Path, prefix: &str) -> Result<usize> {
    Ok(
        max_numbered_json_file_index_in_dir(dir, prefix)?
            .map_or(1, |index| index.saturating_add(1)),
    )
}

fn latest_prefixed_file(dir: &Utf8Path, prefix: &str) -> Option<Utf8PathBuf> {
    fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| {
            let name = entry.file_name();
            numbered_json_file_index(&name, prefix).map(|index| (index, entry.path()))
        })
        .max_by_key(|(index, _)| *index)
        .and_then(|(_, path)| Utf8PathBuf::from_path_buf(path).ok())
}

fn max_numbered_json_file_index_in_dir(dir: &Utf8Path, prefix: &str) -> Result<Option<usize>> {
    if !dir.exists() {
        return Ok(None);
    }
    let mut max_index = None;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        max_index = max_index.max(numbered_json_file_index(&entry.file_name(), prefix));
    }
    Ok(max_index)
}

fn numbered_json_file_index(name: &std::ffi::OsStr, prefix: &str) -> Option<usize> {
    let name = name.to_str()?;
    let name = name.strip_prefix(prefix)?.strip_prefix('-')?;
    let index = name
        .strip_suffix(".json")
        .or_else(|| name.split_once(".json.").map(|(index, _)| index))?;
    index.parse().ok()
}

fn try_coalesce_attempt_transcript_event(
    path: &Utf8Path,
    event: &TranscriptEvent,
    format: TaskTranscriptFormat,
) -> Result<bool> {
    if !path.exists() {
        return Ok(false);
    }
    let source =
        fs::read_to_string(path).with_context(|| format!("reading attempt transcript {}", path))?;
    let Some(coalesced) = coalesced_attempt_transcript_source(&source, event, format)? else {
        return Ok(false);
    };
    write_atomic_text(path, &coalesced)
        .with_context(|| format!("replacing coalesced attempt transcript {}", path))?;
    Ok(true)
}

fn coalesced_attempt_transcript_source(
    source: &str,
    event: &TranscriptEvent,
    format: TaskTranscriptFormat,
) -> Result<Option<String>> {
    let Some(block) = final_transcript_event_block(source)? else {
        return Ok(None);
    };
    if !block.lossless_body {
        return Ok(None);
    }
    let mut previous = block.event;
    if !previous.coalesces_with(event) {
        return Ok(None);
    }
    previous.push_body(event.body());

    let mut replaced = String::with_capacity(source.len().saturating_add(event.body().len()));
    replaced.push_str(&source[..block.range.start]);
    replaced.push_str(&encode_transcript_event_for_format(&previous, format)?);
    Ok(Some(replaced))
}

fn final_transcript_event_block(source: &str) -> Result<Option<DecodedTranscriptEventBlock>> {
    let Some(mut blocks) = decode_transcript_event_blocks(source)? else {
        return Ok(None);
    };
    let Some(mut block) = blocks.pop() else {
        return Ok(None);
    };
    if !source[block.range.end..].trim().is_empty() {
        return Ok(None);
    }
    block.range = block.range.start..source.len();
    Ok(Some(block))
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

fn write_transcript_stream_section(file: &mut fs::File, label: &str, text: &str) -> Result<()> {
    use std::io::Write as _;
    writeln!(file, "### {label}")?;
    if text.is_empty() {
        writeln!(file, "\n_No {label} captured._\n")?;
        return Ok(());
    }
    let fence = markdown_code_fence(text);
    writeln!(file, "\n{fence}text")?;
    write!(file, "{text}")?;
    if !text.ends_with('\n') {
        writeln!(file)?;
    }
    writeln!(file, "{fence}\n")?;
    Ok(())
}

fn markdown_code_fence(text: &str) -> String {
    let mut longest = 0;
    let mut current = 0;
    for ch in text.chars() {
        if ch == '`' {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    "`".repeat(longest.max(2) + 1)
}

#[cfg(test)]
mod execution_path_tests {
    use tempfile::tempdir;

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
}

#[cfg(test)]
#[path = "tests/store.rs"]
mod ownership_tests;
