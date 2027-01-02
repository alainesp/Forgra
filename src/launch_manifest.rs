use std::fs;
use std::io;

use anyhow::{Context, Result, anyhow, bail};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::artifacts::{
    ArtifactStore, StepStatus, TaskDeliveryOptions, TaskExecutionLock, TaskStatus, write_json,
};
use crate::connectors::ConnectorConfig;
use crate::github::GitHubPrMode;
use crate::harness_adapters::HarnessAdapterMap;
use crate::runtime_config::tui_document::{GitConfig, read_strict};
use crate::task_dependencies::EffectivePrerequisites;
use crate::task_options::TaskOptions;
use crate::task_runner::{TaskControl, TaskOutcome, TaskRunner};
use crate::workflows::built_in_registry;
use crate::workflows::types::WorkflowInput;

pub const TUI_LAUNCH_MANIFEST: &str = "tui-launch.json";
const TUI_LAUNCH_MANIFEST_VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
#[error("unsupported TUI launch manifest version {0}")]
pub(crate) struct NewerLaunchManifest(pub u64);

#[derive(Debug, thiserror::Error)]
#[error("persisting or coordinating task launch")]
pub(crate) struct LaunchStorageError;

impl LaunchStorageError {
    // The runner also returns workflow and input errors. Keep those local to
    // the task. Lock timeouts and JSON persistence hooks carry context only.
    pub(crate) fn classify(error: anyhow::Error) -> anyhow::Error {
        if error.is::<io::Error>()
            || error.chain().any(|cause| {
                let context = cause.to_string();
                context.starts_with("writing JSON file ")
                    || context.starts_with("timed out waiting for task metadata lock ")
                    || context.starts_with("timed out waiting for task delivery enqueue lock ")
            })
        {
            error.context(Self)
        } else {
            error
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TuiLaunchManifest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) launch_id: Option<Uuid>,
    version: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    acp_backed: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    claude_acp_backed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    serial_predecessors: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) answer_order: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) audit_codebase: Option<serde_json::Value>,
    #[serde(flatten)]
    pub(crate) operation: TuiLaunchOperation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum TuiLaunchOperation {
    Start {
        workflow_id: String,
        input: WorkflowInput,
        jobs: usize,
        options: TaskOptions,
    },
    Resume {
        options: TaskOptions,
    },
}

impl TuiLaunchOperation {
    fn recovered_running_operation(self) -> Self {
        match self {
            Self::Start { options, .. } | Self::Resume { options } => Self::Resume { options },
        }
    }
}

impl TuiLaunchManifest {
    fn new(operation: TuiLaunchOperation) -> Self {
        let mut manifest = Self {
            launch_id: Some(Uuid::new_v4()),
            version: TUI_LAUNCH_MANIFEST_VERSION,
            acp_backed: false,
            claude_acp_backed: false,
            serial_predecessors: Vec::new(),
            answer_order: None,
            audit_codebase: None,
            operation,
        };
        manifest.refresh_acp_backed();
        manifest
    }

    fn refresh_acp_backed(&mut self) {
        self.acp_backed = self
            .workflow_options()
            .is_some_and(TaskOptions::requires_acp_marker);
        self.claude_acp_backed = self.workflow_options().is_some_and(|options| {
            options.uses_provider(|kind| {
                kind.real_kind() == crate::workflows::types::HarnessKind::Claude
            })
        });
    }

    pub fn start_workflow(
        workflow_id: String,
        input: WorkflowInput,
        jobs: usize,
        options: TaskOptions,
    ) -> Self {
        Self::new(TuiLaunchOperation::Start {
            workflow_id,
            input,
            jobs,
            options,
        })
    }

    pub fn resume_workflow(options: TaskOptions) -> Self {
        Self::new(TuiLaunchOperation::Resume { options })
    }

    pub(crate) fn into_resume_workflow(mut self, options: TaskOptions) -> Self {
        self.launch_id = Some(Uuid::new_v4());
        self.operation = TuiLaunchOperation::Resume { options };
        self.refresh_acp_backed();
        self
    }

    pub fn serial_predecessors(&self) -> &[Uuid] {
        &self.serial_predecessors
    }

    pub fn with_serial_predecessors(
        mut self,
        serial_predecessors: impl IntoIterator<Item = Uuid>,
    ) -> Self {
        self.serial_predecessors = serial_predecessors.into_iter().collect();
        self
    }

    pub fn recovered_running_manifest(self) -> Self {
        let Self {
            operation,
            serial_predecessors,
            audit_codebase,
            ..
        } = self;
        let mut recovered = Self::new(operation.recovered_running_operation());
        recovered.serial_predecessors = serial_predecessors;
        recovered.audit_codebase = audit_codebase;
        recovered
    }

    // Preparation resolves project preferences against the target, which may
    // differ from the workspace that built the launch request.
    pub(crate) fn with_prepared_minimum(mut self, base: &Utf8Path, task_id: Uuid) -> Result<Self> {
        // Both enqueue and resume prepare a new launch, even when reusing a
        // saved manifest. Hydration and Git deferrals keep the existing ID.
        self.launch_id = Some(Uuid::new_v4());
        let metadata = ArtifactStore::find_from(base, task_id)?.read_metadata()?;
        let saved = crate::task_options::normalized_saved_options(&metadata);
        self.restore_saved_options(saved.as_ref());
        if let TuiLaunchOperation::Start { options, .. } = &mut self.operation {
            options.restore_review_settings(&metadata);
        }
        Ok(self)
    }

    fn restore_saved_options(&mut self, saved: Option<&TaskOptions>) {
        let options = match &mut self.operation {
            TuiLaunchOperation::Start { options, .. } | TuiLaunchOperation::Resume { options } => {
                options
            }
        };
        if let Some(saved) = saved {
            options.clone_from(saved);
        }
        self.refresh_acp_backed();
    }

    pub fn workflow_options(&self) -> Option<&TaskOptions> {
        match &self.operation {
            TuiLaunchOperation::Start { options, .. } | TuiLaunchOperation::Resume { options } => {
                Some(options)
            }
        }
    }
}

pub(crate) fn prepare_triggered_workflow_launch(
    base: &Utf8Path,
    workflow_id: &str,
    input: WorkflowInput,
    jobs: usize,
    mut options: TaskOptions,
) -> Result<(TaskOutcome, TuiLaunchManifest)> {
    if options.git_delivery().is_none() {
        let delivery = match read_strict(base) {
            Ok(Some(document)) => {
                let connectors = ConnectorConfig::from(document.connectors).normalized()?;
                let mode = connectors
                    .default_code_host_config()
                    .map(|host| host.config.pr_mode)
                    .unwrap_or_default();
                mode.workflow_delivery(
                    document.workflow_git_delivery.get(workflow_id).copied(),
                    document.git.remote_push_after_task_delivery,
                )
            }
            Ok(None) => GitHubPrMode::default()
                .workflow_delivery(None, GitConfig::default().remote_push_after_task_delivery),
            Err(error) if error.is::<io::Error>() => return Err(error.context(LaunchStorageError)),
            Err(_) => TaskDeliveryOptions::current_branch(false),
        };
        options = options.with_git_delivery(delivery);
    }
    if !input.target.try_exists().context(LaunchStorageError)? {
        bail!("target path does not exist: {}", input.target);
    }
    let outcome = TaskRunner::new(built_in_registry()?, HarnessAdapterMap::real())
        .prepare_start_with_storage_base(
            workflow_id,
            input.clone(),
            jobs,
            options.clone(),
            Some(base),
        )
        .map_err(LaunchStorageError::classify)?;
    let manifest = TuiLaunchManifest::start_workflow(workflow_id.to_owned(), input, jobs, options)
        .with_prepared_minimum(base, outcome.task_id)
        .context(LaunchStorageError)?;
    write_tui_launch_manifest(&outcome.task_dir, &manifest).context(LaunchStorageError)?;
    Ok((outcome, manifest))
}

#[allow(dead_code)]
pub async fn execute_tui_launch_manifest(
    base: Utf8PathBuf,
    task_id: Uuid,
    manifest: TuiLaunchManifest,
    control: TaskControl,
) -> Result<TaskOutcome> {
    execute_tui_launch_manifest_with_lock(
        base,
        task_id,
        manifest,
        control,
        HarnessAdapterMap::real(),
        None,
    )
    .await
}

/// Scheduler starts pass the exact effective serial predecessor list they
/// evaluated. Recovery starts use the durable manifest recorded predecessors.
pub(crate) async fn execute_tui_launch_manifest_with_predecessors(
    base: Utf8PathBuf,
    task_id: Uuid,
    manifest: TuiLaunchManifest,
    control: TaskControl,
    serial_predecessors: &[Uuid],
    #[cfg(test)] adapters: Option<HarnessAdapterMap>,
) -> Result<TaskOutcome> {
    #[cfg(test)]
    let adapters = adapters.unwrap_or_else(HarnessAdapterMap::real);
    #[cfg(not(test))]
    let adapters = HarnessAdapterMap::real();
    execute_tui_launch_manifest_with_lock_and_predecessors(
        base,
        task_id,
        manifest,
        control,
        adapters,
        None,
        Some(serial_predecessors.to_vec()),
    )
    .await
}

/// Recovery passes its execution lock here to keep ownership continuous
/// from the metadata re-read through the final manifest update.
pub(crate) async fn execute_tui_launch_manifest_with_lock(
    base: Utf8PathBuf,
    task_id: Uuid,
    manifest: TuiLaunchManifest,
    control: TaskControl,
    adapters: HarnessAdapterMap,
    execution_lock: Option<TaskExecutionLock>,
) -> Result<TaskOutcome> {
    execute_tui_launch_manifest_with_lock_and_predecessors(
        base,
        task_id,
        manifest,
        control,
        adapters,
        execution_lock,
        None,
    )
    .await
}

pub(crate) async fn execute_tui_launch_manifest_with_lock_and_predecessors(
    base: Utf8PathBuf,
    task_id: Uuid,
    mut manifest: TuiLaunchManifest,
    control: TaskControl,
    adapters: HarnessAdapterMap,
    execution_lock: Option<TaskExecutionLock>,
    serial_predecessors: Option<Vec<Uuid>>,
) -> Result<TaskOutcome> {
    let store = ArtifactStore::find_from(&base, task_id).context(LaunchStorageError)?;
    let lock = match execution_lock {
        Some(lock) => lock,
        None => store.acquire_execution_lock().context(LaunchStorageError)?,
    };
    // A confirmed stop can withdraw a launch while the worker waits for ownership.
    let saved = read_tui_launch_manifest(store.root()).context(LaunchStorageError)?;
    anyhow::ensure!(
        serde_json::to_value(&saved)? == serde_json::to_value(&manifest)?,
        "launch manifest changed before execution for {task_id}"
    );
    let metadata = store.read_metadata().context(LaunchStorageError)?;
    anyhow::ensure!(
        control.tui_owned || metadata.automatic_split_recovery().is_none(),
        "Resume automatic splitting in the owning TUI"
    );
    if metadata.status == TaskStatus::Blocked {
        return Ok(TaskOutcome::from_store(&store, &metadata));
    }
    // A prerequisite can change while a continuation awaits capacity or
    // confirmation. Return it to the scheduler instead of polling in a worker.
    if metadata.in_plan_group() {
        anyhow::ensure!(control.tui_owned, "Group execution requires the owning TUI");
        crate::task_runner::plan_subtasks::baseline(&base, &metadata)?;
    }
    if control.tui_owned
        && (manifest.answer_order.is_some() || metadata.in_plan_group())
        && !metadata.depends_on.is_empty()
    {
        let evaluation = crate::task_dependencies::evaluate_task_dependencies(&base, &metadata);
        if !evaluation.is_satisfied() && evaluation.problem_message().is_none() {
            let mut metadata = metadata;
            let cancelled = control.cancellation_token.is_cancelled();
            let status = if cancelled {
                TaskStatus::Stopped
            } else {
                TaskStatus::WaitingForDependencies
            };
            store
                .set_task_status(&mut metadata, status)
                .context(LaunchStorageError)?;
            if cancelled {
                remove_tui_launch_manifest(store.root()).context(LaunchStorageError)?;
            }
            return Ok(TaskOutcome::from_store(&store, &metadata));
        }
    }
    let prerequisites = EffectivePrerequisites::from_metadata(
        &metadata,
        serial_predecessors
            .as_deref()
            .unwrap_or_else(|| manifest.serial_predecessors()),
    );
    let saved_options = crate::task_options::normalized_saved_options(&metadata);
    manifest.restore_saved_options(saved_options.as_ref());
    let options = saved_options.unwrap_or_default();
    let runner = TaskRunner::new(built_in_registry()?, adapters);
    let result = match &manifest.operation {
        TuiLaunchOperation::Start { .. } => {
            runner
                .start_prepared_with_options_locked_with_prerequisites(
                    &base,
                    task_id,
                    control,
                    options,
                    &lock,
                    &prerequisites,
                )
                .await
        }
        TuiLaunchOperation::Resume { .. } => {
            runner
                .resume_controlled_with_options_locked_with_prerequisites(
                    &base,
                    task_id,
                    control,
                    options,
                    &lock,
                    &prerequisites,
                )
                .await
        }
    };

    match result.map_err(LaunchStorageError::classify) {
        Ok(outcome) => {
            if let Some(manifest) =
                tui_launch_manifest_after_run(&outcome, manifest).context(LaunchStorageError)?
            {
                write_tui_launch_manifest(&outcome.task_dir, &manifest)
                    .context(LaunchStorageError)?;
            } else {
                remove_tui_launch_manifest(&outcome.task_dir).context(LaunchStorageError)?;
            }
            Ok(outcome)
        }
        // Cleanup consumes the launch manifest. A storage failure may have
        // interrupted a metadata transition, so keep it available for retry.
        Err(error)
            if error.is::<LaunchStorageError>() || error.is::<crate::checkout_gate::Deferred>() =>
        {
            Err(error)
        }
        Err(error) => {
            if let Err(cleanup_error) = cleanup_failed_tui_launch(&base, task_id) {
                return Err(error)
                    .context(format!(
                        "failed to clean queued launch {task_id}: {cleanup_error:#}"
                    ))
                    .context(LaunchStorageError);
            }
            Err(error)
        }
    }
}

fn tui_launch_manifest_after_run(
    outcome: &TaskOutcome,
    mut manifest: TuiLaunchManifest,
) -> Result<Option<TuiLaunchManifest>> {
    Ok(match outcome.status {
        TaskStatus::WaitingForDependencies => Some(manifest),
        TaskStatus::WaitingForUser => Some(manifest.recovered_running_manifest()),
        TaskStatus::Blocked | TaskStatus::Stopped => {
            let base = task_base_from_task_dir(&outcome.task_dir, outcome.task_id)?;
            let metadata = ArtifactStore::open(&base, outcome.task_id)?.read_metadata()?;
            if metadata.automatic_split_recovery().is_some() {
                Some(manifest.recovered_running_manifest())
            } else if !metadata.depends_on.is_empty()
                && metadata
                    .steps
                    .iter()
                    .all(|step| matches!(step.status, StepStatus::Pending | StepStatus::Skipped))
            {
                manifest.answer_order = None;
                Some(manifest)
            } else {
                None
            }
        }
        _ => None,
    })
}

pub fn cleanup_failed_tui_launch(base: &Utf8Path, task_id: Uuid) -> Result<()> {
    let store = ArtifactStore::find_from(base, task_id)?;
    let mut metadata = store.read_metadata()?;
    if metadata.automatic_split_recovery().is_some() {
        return Ok(());
    }
    if matches!(
        metadata.status,
        TaskStatus::Queued | TaskStatus::WaitingForDependencies
    ) {
        store.set_task_status(&mut metadata, TaskStatus::Stopped)?;
    }
    remove_tui_launch_manifest(store.root())
}

pub fn tui_launch_manifest_path(task_dir: &Utf8Path) -> Utf8PathBuf {
    task_dir.join(TUI_LAUNCH_MANIFEST)
}

pub fn write_tui_launch_manifest(task_dir: &Utf8Path, manifest: &TuiLaunchManifest) -> Result<()> {
    write_json(tui_launch_manifest_path(task_dir), manifest)
}

pub(crate) fn resume_tui_launch_manifest(
    task_dir: &Utf8Path,
    options: TaskOptions,
) -> Result<TuiLaunchManifest> {
    if tui_launch_manifest_path(task_dir).is_file() {
        Ok(read_tui_launch_manifest(task_dir)?.into_resume_workflow(options))
    } else {
        Ok(TuiLaunchManifest::resume_workflow(options))
    }
}

pub fn read_tui_launch_manifest(task_dir: &Utf8Path) -> Result<TuiLaunchManifest> {
    #[cfg(test)]
    crate::tui::guarded_fs::check();
    let path = tui_launch_manifest_path(task_dir);
    let bytes = fs::read(&path).with_context(|| format!("reading {path}"))?;
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).with_context(|| format!("parsing {path}"))?;
    // A future version may use an entirely different operation or options schema.
    if let Some(version) = value.get("version").and_then(serde_json::Value::as_u64)
        && version > u64::from(TUI_LAUNCH_MANIFEST_VERSION)
    {
        return Err(NewerLaunchManifest(version).into());
    }
    crate::artifacts::validate_claude_marker(&path, &value)?;
    let legacy_opencode =
        crate::artifacts::pre_removal_opencode_harness_id(value.get("options").unwrap_or(&value))
            .map(str::to_owned);
    let manifest: TuiLaunchManifest =
        serde_json::from_value(value).with_context(|| format!("parsing {path}"))?;
    if !manifest.acp_backed
        && let Some(id) = legacy_opencode
    {
        return Err(crate::artifacts::UnsupportedRecord(format!(
            "{path}: unsupported harness '{id}' in pre-removal OpenCode launch manifest"
        ))
        .into());
    }
    if manifest.version != TUI_LAUNCH_MANIFEST_VERSION {
        bail!(
            "unsupported TUI launch manifest version {}",
            manifest.version
        );
    }
    Ok(manifest)
}

pub fn remove_tui_launch_manifest(task_dir: &Utf8Path) -> Result<()> {
    let path = tui_launch_manifest_path(task_dir);
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).context(format!("removing {path}")),
    }
}

pub fn preserve_tui_launch_manifest_for_recovered_task(task_dir: &Utf8Path) -> Result<()> {
    if !tui_launch_manifest_path(task_dir).exists() {
        return Ok(());
    }
    let manifest = read_tui_launch_manifest(task_dir)?.recovered_running_manifest();
    write_tui_launch_manifest(task_dir, &manifest)
}

pub fn task_base_from_task_dir(task_dir: &Utf8Path, task_id: Uuid) -> Result<Utf8PathBuf> {
    let run_name = task_dir
        .file_name()
        .ok_or_else(|| anyhow!("task directory has no final component: {task_dir}"))?;
    if run_name != task_id.to_string() {
        bail!("task directory {task_dir} does not match task id {task_id}");
    }
    let tasks_dir = task_dir
        .parent()
        .ok_or_else(|| anyhow!("task directory has no tasks parent: {task_dir}"))?;
    if tasks_dir.file_name() != Some("tasks") {
        bail!("task directory {task_dir} is not under a tasks directory");
    }
    let forgra_dir = tasks_dir
        .parent()
        .ok_or_else(|| anyhow!("task directory has no .forgra parent: {task_dir}"))?;
    if forgra_dir.file_name() != Some(".forgra") {
        bail!("task directory {task_dir} is not under a .forgra directory");
    }
    forgra_dir
        .parent()
        .map(Utf8Path::to_path_buf)
        .ok_or_else(|| anyhow!("task directory has no workspace parent: {task_dir}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_workflow_input(prompt: &str) -> WorkflowInput {
        WorkflowInput {
            user_prompt: prompt.to_owned(),
            target: Utf8PathBuf::from("."),
            input: None,
            image_attachments: Vec::new(),
        }
    }

    #[test]
    fn start_manifest_serialized_shape_is_flattened() {
        let manifest = TuiLaunchManifest::start_workflow(
            "ask".to_owned(),
            sample_workflow_input("Question"),
            1,
            TaskOptions::default(),
        );

        let value = serde_json::to_value(manifest).unwrap();
        let object = value.as_object().unwrap();

        assert_eq!(value["version"], TUI_LAUNCH_MANIFEST_VERSION);
        assert_eq!(value["operation"], "start");
        assert_eq!(value["workflow_id"], "ask");
        assert_eq!(value["jobs"], 1);
        assert!(object.contains_key("input"));
        assert!(object.contains_key("options"));
        assert!(!object.contains_key("serial_predecessors"));
        assert!(!object.contains_key("subtask_planner"));
        assert!(!object.contains_key("audit_codebase"));
        assert!(!object.contains_key("answer_order"));
        assert_eq!(
            serde_json::from_value::<TuiLaunchManifest>(value)
                .unwrap()
                .answer_order,
            None
        );
    }

    #[test]
    fn removed_generate_manifest_is_rejected() {
        let value = serde_json::json!({
            "version": TUI_LAUNCH_MANIFEST_VERSION,
            "operation": "generate",
            "workflow_id": "generated",
            "prompt": "build a workflow",
            "options": {}
        });

        assert!(serde_json::from_value::<TuiLaunchManifest>(value).is_err());
    }

    #[tokio::test]
    async fn automatic_split_retains_resume_and_rejects_unattended_launch() -> Result<()> {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let mut metadata = crate::artifacts::TaskMetadata::new(
            "plan_implement_review",
            root.clone(),
            None,
            crate::artifacts::TaskKind::Workflow,
            1,
        );
        metadata.status = TaskStatus::Blocked;
        metadata.mark_test_split_failure();
        let store = ArtifactStore::create(&root, &metadata)?;
        let predecessor = Uuid::new_v4();
        let mut manifest = TuiLaunchManifest::start_workflow(
            metadata.workflow_id.clone(),
            sample_workflow_input("Plan"),
            1,
            TaskOptions::default(),
        )
        .with_serial_predecessors([predecessor]);
        manifest.answer_order = Some(9);
        let outcome = TaskOutcome::from_store(&store, &metadata);
        let retained = tui_launch_manifest_after_run(&outcome, manifest)?.unwrap();
        assert!(matches!(
            retained.operation,
            TuiLaunchOperation::Resume { .. }
        ));
        assert_eq!(retained.serial_predecessors(), [predecessor]);
        assert!(retained.answer_order.is_none());
        write_tui_launch_manifest(store.root(), &retained)?;
        let expected = serde_json::to_value(&retained)?;
        let error = execute_tui_launch_manifest_with_lock(
            root.clone(),
            metadata.id,
            retained,
            TaskControl::default(),
            HarnessAdapterMap::new(),
            None,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("owning TUI"));
        cleanup_failed_tui_launch(&root, metadata.id)?;
        assert_eq!(
            serde_json::to_value(read_tui_launch_manifest(store.root())?)?,
            expected
        );
        Ok(())
    }

    #[test]
    fn waiting_for_user_retains_resume_manifest_with_run_options() {
        let mut manifest = TuiLaunchManifest::start_workflow(
            "ask".to_owned(),
            sample_workflow_input("Question"),
            1,
            TaskOptions::default()
                .with_automation(crate::workflows::types::TaskAutomationMode::Automatic),
        );
        let audit_codebase = serde_json::json!({"focus": "queue apply"});
        manifest.audit_codebase = Some(audit_codebase.clone());
        manifest.answer_order = Some(7);
        let predecessor = Uuid::new_v4();
        manifest = manifest.with_serial_predecessors([predecessor]);
        let outcome = TaskOutcome {
            task_id: Uuid::new_v4(),
            status: TaskStatus::WaitingForUser,
            task_dir: Utf8PathBuf::from("task"),
        };

        let retained = tui_launch_manifest_after_run(&outcome, manifest)
            .unwrap()
            .unwrap();

        assert_eq!(retained.serial_predecessors(), [predecessor]);
        assert_eq!(retained.answer_order, None);
        assert_eq!(retained.audit_codebase, Some(audit_codebase));
        let TuiLaunchOperation::Resume { options } = retained.operation else {
            panic!("expected resume manifest");
        };
        assert_eq!(
            options.automation(),
            crate::workflows::types::TaskAutomationMode::Automatic
        );
    }

    #[test]
    fn retired_planner_is_rejected() {
        let manifest = TuiLaunchManifest::start_workflow(
            "ask".to_owned(),
            sample_workflow_input("Question"),
            1,
            TaskOptions::default(),
        );
        let mut value = serde_json::to_value(manifest).unwrap();
        value["subtask_planner"] = serde_json::json!({"source_goal": "split the work"});

        assert!(serde_json::from_value::<TuiLaunchManifest>(value).is_err());
    }

    #[test]
    fn launch_manifest_rejects_obsolete_automation_mode() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let task_dir = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let manifest = TuiLaunchManifest::resume_workflow(
            TaskOptions::default()
                .with_automation(crate::workflows::types::TaskAutomationMode::Automatic),
        );
        let mut value = serde_json::to_value(&manifest).unwrap();
        assert_eq!(value["options"]["automation"], "auto");
        value["options"]["automation"] = serde_json::json!("automatic");
        fs::write(
            tui_launch_manifest_path(&task_dir),
            serde_json::to_vec(&value).unwrap(),
        )
        .unwrap();

        assert!(serde_json::from_value::<TuiLaunchManifest>(value).is_err());
        assert!(read_tui_launch_manifest(&task_dir).is_err());
    }

    #[test]
    fn subtasks_minimum_round_trips_through_start_and_resume_manifests() {
        use crate::harness_config::RefactorMinimum;
        use crate::workflows::types::TaskAutomationMode;
        let mut options = TaskOptions::default().with_automation(TaskAutomationMode::Automatic);
        options.subtasks_minimum = RefactorMinimum::Medium;
        for manifest in [
            TuiLaunchManifest::start_workflow(
                "ask".to_owned(),
                sample_workflow_input("Question"),
                1,
                options.clone(),
            ),
            TuiLaunchManifest::resume_workflow(options.clone()),
        ] {
            let value = serde_json::to_value(&manifest).unwrap();
            assert_eq!(value["options"]["subtasks_minimum"], "medium");
            let restored: TuiLaunchManifest = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(
                restored.workflow_options().unwrap().subtasks_minimum,
                RefactorMinimum::Medium
            );
            // Older manifests without the field deserialize to High.
            let mut legacy = value.clone();
            legacy["options"]
                .as_object_mut()
                .unwrap()
                .remove("subtasks_minimum");
            let restored: TuiLaunchManifest = serde_json::from_value(legacy).unwrap();
            assert_eq!(
                restored.workflow_options().unwrap().subtasks_minimum,
                RefactorMinimum::High
            );
            // Explicit invalid values remain errors.
            let mut bogus = value;
            bogus["options"]["subtasks_minimum"] = serde_json::json!("bogus");
            assert!(serde_json::from_value::<TuiLaunchManifest>(bogus).is_err());
        }
        // Recovered Start manifests become Resume manifests with the
        // original threshold and preserved launch settings.
        let recovered = TuiLaunchManifest::start_workflow(
            "ask".to_owned(),
            sample_workflow_input("Question"),
            1,
            options,
        )
        .recovered_running_manifest();
        let TuiLaunchOperation::Resume { options } = recovered.operation else {
            panic!("expected resume manifest");
        };
        assert_eq!(options.subtasks_minimum, RefactorMinimum::Medium);
        assert_eq!(options.automation(), TaskAutomationMode::Automatic);
    }

    #[test]
    fn plan_classification_round_trips_through_start_and_resume_manifests() {
        let mut options = TaskOptions::default();
        options.plan_classification_enabled = false;
        for manifest in [
            TuiLaunchManifest::start_workflow(
                "ask".to_owned(),
                sample_workflow_input("Question"),
                1,
                options.clone(),
            ),
            TuiLaunchManifest::resume_workflow(options.clone()),
        ] {
            let value = serde_json::to_value(&manifest).unwrap();
            assert_eq!(value["options"]["plan_classification_enabled"], false);
            let restored: TuiLaunchManifest = serde_json::from_value(value.clone()).unwrap();
            assert!(
                !restored
                    .workflow_options()
                    .unwrap()
                    .plan_classification_enabled
            );
            // Older manifests without the field resolve to enabled.
            let mut legacy = value.clone();
            legacy["options"]
                .as_object_mut()
                .unwrap()
                .remove("plan_classification_enabled");
            let restored: TuiLaunchManifest = serde_json::from_value(legacy).unwrap();
            assert!(
                restored
                    .workflow_options()
                    .unwrap()
                    .plan_classification_enabled
            );
            // Explicit invalid values remain errors.
            for invalid in [
                serde_json::json!("bogus"),
                serde_json::json!(1),
                serde_json::Value::Null,
            ] {
                let mut bogus = value.clone();
                bogus["options"]["plan_classification_enabled"] = invalid;
                assert!(serde_json::from_value::<TuiLaunchManifest>(bogus).is_err());
            }
        }
    }

    #[test]
    fn plan_labeling_round_trips_through_start_and_resume_manifests() {
        let mut options = TaskOptions::default();
        options.plan_labeling_enabled = false;
        for manifest in [
            TuiLaunchManifest::start_workflow(
                "plan_implement_review".to_owned(),
                sample_workflow_input("Plan"),
                1,
                options.clone(),
            ),
            TuiLaunchManifest::resume_workflow(options.clone()),
        ] {
            let value = serde_json::to_value(&manifest).unwrap();
            assert_eq!(value["options"]["plan_labeling_enabled"], false);
            let restored: TuiLaunchManifest = serde_json::from_value(value.clone()).unwrap();
            assert!(!restored.workflow_options().unwrap().plan_labeling_enabled);
            let mut legacy = value.clone();
            legacy["options"]
                .as_object_mut()
                .unwrap()
                .remove("plan_labeling_enabled");
            let restored: TuiLaunchManifest = serde_json::from_value(legacy).unwrap();
            assert!(restored.workflow_options().unwrap().plan_labeling_enabled);
            for invalid in [
                serde_json::json!("bogus"),
                serde_json::json!(1),
                serde_json::Value::Null,
            ] {
                let mut bogus = value.clone();
                bogus["options"]["plan_labeling_enabled"] = invalid;
                assert!(serde_json::from_value::<TuiLaunchManifest>(bogus).is_err());
            }
        }
    }
}
