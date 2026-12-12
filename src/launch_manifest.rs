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
    version: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    serial_predecessors: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) audit_codebase: Option<serde_json::Value>,
    #[serde(flatten)]
    pub(crate) operation: TuiLaunchOperation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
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
        Self {
            version: TUI_LAUNCH_MANIFEST_VERSION,
            serial_predecessors: Vec::new(),
            audit_codebase: None,
            operation,
        }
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
        self.operation = TuiLaunchOperation::Resume { options };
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
            audit_codebase,
            ..
        } = self;
        let mut recovered = Self::new(operation.recovered_running_operation());
        recovered.audit_codebase = audit_codebase;
        recovered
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
    let manifest = TuiLaunchManifest::start_workflow(workflow_id.to_owned(), input, jobs, options);
    write_tui_launch_manifest(&outcome.task_dir, &manifest).context(LaunchStorageError)?;
    Ok((outcome, manifest))
}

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
    let store = ArtifactStore::find_from(&base, task_id).context(LaunchStorageError)?;
    let lock = match execution_lock {
        Some(lock) => lock,
        None => store.acquire_execution_lock().context(LaunchStorageError)?,
    };
    let metadata = store.read_metadata().context(LaunchStorageError)?;
    if metadata.status == TaskStatus::Blocked {
        return Ok(TaskOutcome::from_store(&store, &metadata));
    }
    let options = crate::task_options::restore_task_options(&metadata);
    let runner = TaskRunner::new(built_in_registry()?, adapters);
    let result = match &manifest.operation {
        TuiLaunchOperation::Start { .. } => {
            runner
                .start_prepared_with_options_locked(&base, task_id, control, options, &lock)
                .await
        }
        TuiLaunchOperation::Resume { .. } => {
            runner
                .resume_controlled_with_options_locked(&base, task_id, control, options, &lock)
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
        Err(error) if error.is::<LaunchStorageError>() => Err(error),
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

#[cfg(test)]
pub(crate) async fn execute_tui_launch_manifest_with_test_adapters(
    base: Utf8PathBuf,
    task_id: Uuid,
    manifest: TuiLaunchManifest,
    control: TaskControl,
    adapters: HarnessAdapterMap,
) -> Result<TaskOutcome> {
    execute_tui_launch_manifest_with_lock(base, task_id, manifest, control, adapters, None).await
}

fn tui_launch_manifest_after_run(
    outcome: &TaskOutcome,
    manifest: TuiLaunchManifest,
) -> Result<Option<TuiLaunchManifest>> {
    Ok(match outcome.status {
        TaskStatus::WaitingForUser => Some(manifest.recovered_running_manifest()),
        TaskStatus::Blocked | TaskStatus::Stopped
            if launch_was_dependency_blocked_before_execution(outcome)? =>
        {
            Some(manifest)
        }
        _ => None,
    })
}

fn launch_was_dependency_blocked_before_execution(outcome: &TaskOutcome) -> Result<bool> {
    let base = task_base_from_task_dir(&outcome.task_dir, outcome.task_id)?;
    let metadata = ArtifactStore::open(&base, outcome.task_id)?.read_metadata()?;
    Ok(!metadata.depends_on.is_empty()
        && metadata
            .steps
            .iter()
            .all(|step| matches!(step.status, StepStatus::Pending | StepStatus::Skipped)))
}

pub fn cleanup_failed_tui_launch(base: &Utf8Path, task_id: Uuid) -> Result<()> {
    let store = ArtifactStore::find_from(base, task_id)?;
    let mut metadata = store.read_metadata()?;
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
    let path = tui_launch_manifest_path(task_dir);
    let bytes = fs::read(&path).with_context(|| format!("reading {path}"))?;
    let mut value: serde_json::Value =
        serde_json::from_slice(&bytes).with_context(|| format!("parsing {path}"))?;
    // A future version may use an entirely different operation or options schema.
    if let Some(version) = value.get("version").and_then(serde_json::Value::as_u64)
        && version > u64::from(TUI_LAUNCH_MANIFEST_VERSION)
    {
        return Err(NewerLaunchManifest(version).into());
    }
    normalize_historical_launch_manifest(&mut value);
    let mut harnesses = crate::artifacts::SavedHarnessValidation::default();
    if let Some(options) = value.get_mut("options") {
        harnesses.inspect_options(options);
    }
    let manifest: TuiLaunchManifest =
        serde_json::from_value(value).with_context(|| format!("parsing {path}"))?;
    if manifest.version != TUI_LAUNCH_MANIFEST_VERSION {
        bail!(
            "unsupported TUI launch manifest version {}",
            manifest.version
        );
    }
    harnesses.require_supported()?;
    Ok(manifest)
}

/// Leave unrelated manifest errors to the existing launch/recovery path. A
/// manifest error must never cause its sibling task.json to be quarantined.
pub(crate) fn unsupported_manifest_harness(
    task_dir: &Utf8Path,
) -> Option<crate::artifacts::UnsupportedHarness> {
    if tui_launch_manifest_path(task_dir).is_file() {
        return read_tui_launch_manifest(task_dir).err()?.downcast().ok();
    }
    None
}

fn normalize_historical_launch_manifest(value: &mut serde_json::Value) {
    if value
        .pointer("/options/automation")
        .and_then(serde_json::Value::as_str)
        == Some("automatic")
        && let Some(automation) = value.pointer_mut("/options/automation")
    {
        *automation = serde_json::Value::String("auto".to_owned());
    }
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
        let outcome = TaskOutcome {
            task_id: Uuid::new_v4(),
            status: TaskStatus::WaitingForUser,
            task_dir: Utf8PathBuf::from("task"),
        };

        let retained = tui_launch_manifest_after_run(&outcome, manifest)
            .unwrap()
            .unwrap();

        let TuiLaunchOperation::Resume { options } = retained.operation else {
            panic!("expected resume manifest");
        };
        assert_eq!(
            options.automation(),
            crate::workflows::types::TaskAutomationMode::Automatic
        );
        assert_eq!(retained.audit_codebase, Some(audit_codebase));
    }

    #[test]
    fn historical_subtask_planner_state_is_ignored() {
        let manifest = TuiLaunchManifest::start_workflow(
            "ask".to_owned(),
            sample_workflow_input("Question"),
            1,
            TaskOptions::default(),
        );
        let mut value = serde_json::to_value(manifest).unwrap();
        value["subtask_planner"] = serde_json::json!({"source_goal": "split the work"});

        let parsed: TuiLaunchManifest = serde_json::from_value(value).unwrap();
        let serialized = serde_json::to_value(parsed).unwrap();

        assert!(serialized.get("subtask_planner").is_none());
    }

    #[test]
    fn launch_manifest_accepts_legacy_automatic_task_automation_mode() {
        let temp = tempfile::tempdir().unwrap();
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
        let parsed = read_tui_launch_manifest(&task_dir).unwrap();

        let TuiLaunchOperation::Resume { options } = parsed.operation else {
            panic!("expected resume manifest");
        };
        assert_eq!(
            options.automation(),
            crate::workflows::types::TaskAutomationMode::Automatic
        );
    }
}
