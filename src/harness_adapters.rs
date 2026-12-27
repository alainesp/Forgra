mod deps {
    pub(super) use std::collections::{BTreeMap, VecDeque};
    pub(super) use std::fs;
    #[cfg(test)]
    pub(super) use std::sync::Arc;
    pub(super) use std::sync::Mutex;
    pub(super) use std::time::Duration;

    pub(super) use anyhow::{Context, Result, anyhow, bail};
    pub(super) use async_trait::async_trait;
    pub(super) use camino::{Utf8Path, Utf8PathBuf};
    pub(super) use serde_json::Value;
    #[cfg(test)]
    pub(super) use tokio_util::sync::CancellationToken;

    pub(super) use crate::skills::apply_skill_prompt;
    #[cfg(test)]
    pub(super) use crate::workflows::types::StepMode;
    pub(super) use crate::workflows::types::{
        HarnessImageAttachment, HarnessKind, HarnessRole, PermissionPosture, StepArtifactFormat,
        UserQuestionOption,
    };
}

pub(crate) const PLAN_DIFFICULTY_INVOCATION: &str = "plan_difficulty";

pub(crate) mod acp_workflow;
pub(crate) mod approval;
mod codex_app;
mod muse_workflow;
pub(crate) use codex_app::CodexFinalMessageTracker;
mod codex_approval;
pub(crate) use codex_approval::sensitive_path_within_workspace;
mod codex_questions;
mod common;
mod fake;
mod routing;
mod stream_display;
mod types;

pub use self::acp_workflow::AcpRecovery;
pub(crate) use self::acp_workflow::{AmbiguousAcpPlan, LiveAcpPermissionRequired};
pub(crate) use self::codex_app::CodexUsageTracker;
pub(crate) use self::codex_approval::{codex_approval_command_display, codex_approval_decision};
pub(crate) use self::codex_questions::{
    CodexAsyncQuestions, codex_answer_text as codex_live_answer_text,
    codex_approval_answer_approved, codex_approval_answer_text, codex_approval_options,
    codex_approval_question, codex_approval_response_payload, codex_elicitation_response_payload,
    codex_harness_user_questions, codex_user_input_questions, codex_user_question_id,
    codex_user_question_options, codex_user_question_text,
};
pub use self::fake::{FakeAction, FakeEffect, FakeHarnessAdapter, FakeHarnessCall};
pub use self::routing::{
    AntigravityAdapter, ClaudeAdapter, CodexAdapter, CopilotAdapter, MuseAdapter, OpenCodeAdapter,
};
pub(crate) use self::stream_display::{
    CodexJsonlDisplayFormatter, normalize_codex_jsonl_display_text,
};
pub use self::types::*;

use self::codex_app::*;
use self::common::*;
#[cfg(all(test, feature = "tui-harness-tests"))]
pub(crate) use tests::{opencode_acp_shim, streaming_acp_shim};

#[cfg(test)]
mod tests {
    use std::env;
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};
    use std::sync::MutexGuard;

    use serde::Deserialize;
    use serde_json::json;
    use tempfile::{TempDir, tempdir};
    use tokio::sync::mpsc;

    use crate::artifacts::{
        TRANSCRIPT_CONTEXT_COMPACTION_BODY, TRANSCRIPT_CONTEXT_COMPACTION_METHOD,
        TRANSCRIPT_CONTEXT_COMPACTION_NAME, TranscriptEvent,
    };
    use crate::codex_process_pool::CodexProcessPool;
    use crate::harness_output::HARNESS_OUTPUT_TAIL_CAP;
    use crate::skills::PinnedSkillSource;
    use crate::test_support::{ENV_LOCK, temp_utf8_dir};

    use super::deps::*;
    use super::*;

    mod acp_plan;

    const TEST_PROMPT: &str = "test prompt";
    // Allow for process startup on loaded Windows hosts, below the hanging shim's 30s sleep.
    const SHIM_COMPLETION_TIMEOUT: Duration = Duration::from_secs(20);

    #[derive(Debug, Clone, Copy)]
    enum ShimMode {
        SuccessJson,
        AcpQuestions,
        #[cfg(feature = "tui-harness-tests")]
        OpenCodeAcp,
        AsyncInterrupt,
        AsyncWorkflow,
        AsyncRepair,
        AsyncHeartbeatTimeout,
        AsyncRace,
        AsyncSummary,
        NonzeroStderr,
        WindowsSandboxFailure,
        ExitMidTurn,
        #[cfg(not(windows))]
        SleepForTimeout,
        CodexAppIdleRecovery,
        CodexAppIdleRecoveryStaleTurn,
        CodexAppRateLimit,
        CodexAppHeartbeatRateLimit,
        CodexAppHeartbeatStalls,
        CodexAppHeartbeatActiveCompletes,
        CodexAppHeartbeatInterleavedCompleted,
        CodexAppHeartbeatTruncatedPlan,
        CodexAppHeartbeatInterleavedUserInput,
        CodexAppHeartbeatInterleavedApproval,
        CodexAppHeartbeatTimeoutUserInput,
        CodexAppHeartbeatTimeoutApproval,
        CodexAppHeartbeatTimeoutProgress,
        CodexAppHeartbeatTimeoutYield,
        CodexAppHeartbeatReadError,
        CodexAppHeartbeatSystemErrorRestart,
        CodexAppContextCompaction,
        CodexAppThreadEffortError,
        CodexAppEffortError,
        CodexAppEffortMissing,
        CodexAppEffortMismatch,
        CodexAppServiceTierError,
        NotLoadedMixedOutput,
        StreamedJsonNoTurnCompleted,
        RequestUserInput,
        RequestPermissionsApproval,
        RequestMcpElicitation,
        CodexAppLargeRawStream,
        CodexAppLargeStderr,
    }

    impl ShimMode {
        fn as_str(self) -> &'static str {
            match self {
                Self::SuccessJson => "success-json",
                Self::AcpQuestions => "acp-questions",
                #[cfg(feature = "tui-harness-tests")]
                Self::OpenCodeAcp => "opencode-acp",
                Self::AsyncInterrupt => "async-interrupt",
                Self::AsyncWorkflow => "async-workflow",
                Self::AsyncRepair => "async-repair",
                Self::AsyncHeartbeatTimeout => "codex-app-heartbeat-timeout-async",
                Self::AsyncRace => "async-race",
                Self::AsyncSummary => "async-summary",
                Self::NonzeroStderr => "nonzero-stderr",
                Self::WindowsSandboxFailure => "windows-sandbox-failure",
                Self::ExitMidTurn => "exit-mid-turn",
                #[cfg(not(windows))]
                Self::SleepForTimeout => "sleep-for-timeout",
                Self::CodexAppIdleRecovery => "codex-app-idle-recovery",
                Self::CodexAppIdleRecoveryStaleTurn => "codex-app-idle-recovery-stale-turn",
                Self::CodexAppRateLimit => "codex-app-rate-limit",
                Self::CodexAppHeartbeatRateLimit => "codex-app-heartbeat-rate-limit",
                Self::CodexAppHeartbeatStalls => "codex-app-heartbeat-stalls",
                Self::CodexAppHeartbeatActiveCompletes => "codex-app-heartbeat-active-completes",
                Self::CodexAppHeartbeatInterleavedCompleted => {
                    "codex-app-heartbeat-interleaved-completed"
                }
                Self::CodexAppHeartbeatTruncatedPlan => "codex-app-heartbeat-truncated-plan",
                Self::CodexAppHeartbeatInterleavedUserInput => {
                    "codex-app-heartbeat-interleaved-user-input"
                }
                Self::CodexAppHeartbeatInterleavedApproval => {
                    "codex-app-heartbeat-interleaved-approval"
                }
                Self::CodexAppHeartbeatTimeoutUserInput => "codex-app-heartbeat-timeout-user-input",
                Self::CodexAppHeartbeatTimeoutApproval => "codex-app-heartbeat-timeout-approval",
                Self::CodexAppHeartbeatTimeoutProgress => "codex-app-heartbeat-timeout-progress",
                Self::CodexAppHeartbeatTimeoutYield => "codex-app-heartbeat-timeout-yield",
                Self::CodexAppHeartbeatReadError => "codex-app-heartbeat-read-error",
                Self::CodexAppHeartbeatSystemErrorRestart => {
                    "codex-app-heartbeat-system-error-restart"
                }
                Self::CodexAppContextCompaction => "codex-app-context-compaction",
                Self::CodexAppThreadEffortError => "codex-app-thread-effort-error",
                Self::CodexAppEffortError => "codex-app-effort-error",
                Self::CodexAppEffortMissing => "codex-app-effort-missing",
                Self::CodexAppEffortMismatch => "codex-app-effort-mismatch",
                Self::CodexAppServiceTierError => "codex-app-service-tier-error",
                Self::NotLoadedMixedOutput => "notloaded-mixed-output",
                Self::StreamedJsonNoTurnCompleted => "streamed-json-no-turn-completed",
                Self::RequestUserInput => "request-user-input",
                Self::RequestPermissionsApproval => "request-permissions-approval",
                Self::RequestMcpElicitation => "request-mcp-elicitation",
                Self::CodexAppLargeRawStream => "codex-app-large-raw-stream",
                Self::CodexAppLargeStderr => "codex-app-large-stderr",
            }
        }
    }

    #[derive(Debug, Deserialize)]
    struct ShimRecord {
        harness: String,
        cwd: String,
        args: Vec<String>,
        stdin: Option<String>,
    }

    struct PathEnvGuard {
        _lock: MutexGuard<'static, ()>,
        originals: Vec<(&'static str, Option<OsString>)>,
    }

    impl PathEnvGuard {
        fn prepend(path: &Path, record_path: &Path, mode: ShimMode) -> Self {
            let lock = ENV_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let original_path = env::var_os("PATH");
            let mut paths = vec![path.to_path_buf()];
            if let Some(original_path) = &original_path {
                paths.extend(env::split_paths(original_path));
            }
            let joined_path = env::join_paths(paths).expect("join PATH entries");
            let originals = vec![
                #[cfg(windows)]
                ("PATHEXT", env::var_os("PATHEXT")),
                ("PATH", original_path),
                (
                    "FORGRA_FAKE_AGENT_RECORD",
                    env::var_os("FORGRA_FAKE_AGENT_RECORD"),
                ),
                (
                    "FORGRA_FAKE_AGENT_MODE",
                    env::var_os("FORGRA_FAKE_AGENT_MODE"),
                ),
            ];

            // SAFETY: This test serializes environment mutation and restores the
            // original values in Drop before releasing ENV_LOCK.
            unsafe {
                env::set_var("PATH", joined_path);
                env::set_var("FORGRA_FAKE_AGENT_RECORD", record_path);
                env::set_var("FORGRA_FAKE_AGENT_MODE", mode.as_str());
            }

            #[cfg(windows)]
            {
                // SAFETY: This is covered by the same serialized environment
                // mutation as PATH above.
                unsafe {
                    env::set_var("PATHEXT", ".COM;.EXE;.BAT;.CMD");
                }
            }

            Self {
                _lock: lock,
                originals,
            }
        }
    }

    impl Drop for PathEnvGuard {
        fn drop(&mut self) {
            for (name, value) in &self.originals {
                restore_env(name, value.as_ref());
            }
        }
    }

    fn restore_env(name: &str, value: Option<&OsString>) {
        // SAFETY: PathEnvGuard holds ENV_LOCK for the entire mutation window.
        unsafe {
            if let Some(value) = value {
                env::set_var(name, value);
            } else {
                env::remove_var(name);
            }
        }
    }

    struct HarnessCliShim {
        _env_guard: PathEnvGuard,
        _temp: TempDir,
        record_path: PathBuf,
    }

    #[cfg(feature = "tui-harness-tests")]
    pub(crate) fn streaming_acp_shim() -> impl Sized {
        let shim = HarnessCliShim::new(ShimMode::AcpQuestions);
        fs::write(
            shim.record_path.with_extension("stream"),
            "x".repeat(32_000),
        )
        .unwrap();
        shim
    }

    #[cfg(feature = "tui-harness-tests")]
    pub(crate) fn opencode_acp_shim() -> impl Fn() -> Vec<String> {
        let shim = HarnessCliShim::new(ShimMode::OpenCodeAcp);
        move || {
            shim.records()
                .into_iter()
                .filter(|record| record.harness == "opencode" && record.args == ["acp"])
                .map(|record| record.cwd)
                .collect()
        }
    }

    impl HarnessCliShim {
        fn new(mode: ShimMode) -> Self {
            let temp = tempdir().unwrap();
            for name in ["codex", "agy"] {
                expose_fake_harness(temp.path(), name);
            }
            #[cfg(feature = "tui-harness-tests")]
            if matches!(mode, ShimMode::OpenCodeAcp) {
                expose_fake_harness(temp.path(), "opencode");
            }
            let record_path = temp.path().join("records.jsonl");
            let env_guard = PathEnvGuard::prepend(temp.path(), &record_path, mode);

            Self {
                _env_guard: env_guard,
                _temp: temp,
                record_path,
            }
        }

        fn path(&self) -> &Path {
            self._temp.path()
        }

        fn records(&self) -> Vec<ShimRecord> {
            let text = fs::read_to_string(&self.record_path).unwrap_or_default();
            text.lines()
                .map(|line| serde_json::from_str(line).expect("parse shim record"))
                .collect()
        }
    }

    fn expose_fake_harness(dir: &Path, name: &str) {
        let shim = dir.join(format!("{name}{}", env::consts::EXE_SUFFIX));
        fs::write(&shim, crate::test_support::fixtures::FAKE_HARNESS).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let mut permissions = fs::metadata(&shim).unwrap().permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&shim, permissions).unwrap();
        }
    }

    #[tokio::test]
    async fn acp_plan_questions_save_two_answers_and_reply_once_to_each_request() -> Result<()> {
        use crate::artifacts::{ArtifactStore, TaskStatus, read_json};
        use crate::task_runner::{
            StepHarnessOverride, TaskControl, TaskEvent, TaskOptions, TaskRunner,
        };
        use crate::user_questions::{QueuedUserQuestion, user_question_answer_payload};
        use crate::workflows::types::WorkflowInput;

        let shim = HarnessCliShim::new(ShimMode::AcpQuestions);
        let (_temp, target) = crate::test_support::temp_git_repo();
        let runner = TaskRunner::new(
            crate::workflows::built_in_registry()?,
            HarnessAdapterMap::real(),
        );
        let (events, mut dialogs) = mpsc::unbounded_channel();
        let (answers, receiver) = mpsc::unbounded_channel();
        let run = runner.start_controlled_with_options(
            "ask",
            WorkflowInput {
                user_prompt: "Replay Plan questions".into(),
                target: target.clone(),
                input: None,
                image_attachments: vec![],
            },
            1,
            TaskControl {
                event_sender: Some(events),
                live_answer_receiver: Some(Arc::new(tokio::sync::Mutex::new(receiver))),
                ..Default::default()
            },
            TaskOptions::with_step_harness_overrides([(
                "ask".into(),
                StepHarnessOverride {
                    harness: Some(HarnessKind::Antigravity),
                    ..Default::default()
                },
            )]),
        );
        let requests: Vec<Value> =
            include_str!("../tests/fixtures/antigravity-plan-questions.jsonl")
                .lines()
                .map(serde_json::from_str)
                .collect::<serde_json::Result<_>>()?;
        let select = async {
            let mut seen = vec![];
            while let Some(event) = dialogs.recv().await {
                if let TaskEvent::Harness(HarnessStreamEvent::UserQuestion {
                    batch: HarnessQuestionBatch { first: q, .. },
                    ..
                }) = event
                {
                    let index = seen.len();
                    let field = &requests[index]["params"]["requestedSchema"]["properties"]["q1"];
                    assert_eq!(
                        crate::acp::strip_question_request_token(&q.question),
                        field["title"]
                    );
                    assert_eq!(q.options[index].label, field["oneOf"][index]["title"]);
                    let mut answer = user_question_answer_payload(index, &q.options[index], None);
                    answer["acpRequest"] =
                        json!(crate::acp::question_request_token(&q.question).unwrap());
                    answers
                        .send(HarnessLiveAnswer {
                            selected_index: index,
                            selected_indices: Vec::new(),
                            answer: answer.clone(),
                            notes: None,
                        })
                        .unwrap();
                    seen.push((q.question, answer));
                }
            }
            seen
        };
        // This deadline includes Git worktree setup and cleanup as well as the ACP exchange.
        let (outcome, seen) =
            tokio::time::timeout(Duration::from_secs(90), async { tokio::join!(run, select) })
                .await?;
        let outcome = outcome?;
        assert_eq!(outcome.status, TaskStatus::Completed, "{outcome:?}");
        assert_eq!(seen.len(), 2);
        let store = ArtifactStore::open(&target, outcome.task_id)?;
        let directory = store.latest_execution("ask")?.root();
        let saved = store.step_user_answers("ask")?;
        assert_eq!(saved.len(), 2);
        for (i, (question, answer)) in seen.iter().enumerate() {
            let path = directory.join(format!("question-{:04}.json", i + 1));
            assert_eq!(read_json::<QueuedUserQuestion>(path)?.question, *question);
            assert_eq!((&saved[i].question, &saved[i].answer), (question, answer));
        }
        assert!(!directory.join("question-0003.json").exists());
        let replies = fs::read_to_string(shim.record_path.with_extension("replies"))?;
        let replies: Vec<Value> = replies
            .lines()
            .map(serde_json::from_str)
            .collect::<serde_json::Result<_>>()?;
        assert_eq!(
            replies,
            [
                json!({"jsonrpc":"2.0","id":11,"result":{"action":"accept","content":{"q1":"1"}}}),
                json!({"jsonrpc":"2.0","id":14,"result":{"action":"accept","content":{"q1":"2"}}}),
            ]
        );
        Ok(())
    }

    #[test]
    fn codex_forwards_the_pre_normalized_output_schema_unchanged() {
        let schema = crate::structured_output::normalize_schema(json!({
            "type": "object",
            "properties": {
                "changed_files": {
                    "type": "array",
                    "items": { "type": "string" }
                },
                "details": {
                    "type": ["object", "null"],
                    "properties": {
                        "summary": { "type": "string" }
                    }
                }
            },
            "definitions": {
                "Finding": {
                    "type": "object",
                    "properties": {
                        "message": { "type": "string" }
                    }
                }
            }
        }))
        .expect("normalize schema");

        let strict = codex_strict_output_schema(&schema);

        assert_eq!(strict, schema);
        assert_eq!(strict["additionalProperties"], false);
        assert_eq!(
            strict["properties"]["details"]["additionalProperties"],
            false
        );
        assert_eq!(strict.get("definitions"), None);
        assert_eq!(strict["required"], json!(["changed_files", "details"]));
        assert_eq!(
            strict["properties"]["details"]["required"],
            json!(["summary"])
        );
        assert_eq!(
            strict["properties"]["changed_files"]["items"].get("additionalProperties"),
            None
        );
    }

    #[test]
    fn parse_harness_json_extracts_codex_agent_message_payload() {
        let stdout = concat!(
            "{\"type\":\"thread.started\",\"thread_id\":\"abc\"}\n",
            "{\"type\":\"agent_message\",\"text\":\"{\\\"changed_files\\\":[\\\"src/lib.rs\\\"],\\\"validation_summary\\\":\\\"ok\\\"}\"}\n",
            "{\"type\":\"turn.completed\"}\n",
        );

        let parsed = parse_harness_json(stdout).unwrap().unwrap();

        assert_eq!(parsed["changed_files"], json!(["src/lib.rs"]));
        assert_eq!(parsed["validation_summary"], "ok");
    }

    #[test]
    fn parse_harness_json_extracts_nested_codex_agent_message_payload() {
        let stdout = concat!(
            "{\"type\":\"item.completed\",\"item\":{\"id\":\"item_1\",\"type\":\"agent_message\",\"text\":\"{\\\"changed_files\\\":[\\\"C:\\\\\\\\repo\\\\\\\\src\\\\\\\\lib.rs\\\"],\\\"patch_artifact\\\":null,\\\"validation_summary\\\":\\\"ok\\\"}\"}}\n",
            "{\"type\":\"turn.completed\"}\n",
        );

        let parsed = parse_harness_json(stdout).unwrap().unwrap();

        assert_eq!(parsed["changed_files"], json!(["C:\\repo\\src\\lib.rs"]));
        assert_eq!(parsed["patch_artifact"], Value::Null);
        assert_eq!(parsed["validation_summary"], "ok");
    }

    #[test]
    fn parse_harness_json_keeps_plain_json_output() {
        let parsed = parse_harness_json("{\"ok\":true}\n").unwrap().unwrap();

        assert_eq!(parsed, json!({"ok": true}));
    }

    async fn execute_adapter(
        adapter: &dyn HarnessAdapter,
        harness: HarnessKind,
        cwd: &Utf8PathBuf,
        options: HarnessOptions,
        mode: StepMode,
        permission: PermissionPosture,
        timeout: Duration,
    ) -> Result<HarnessResponse> {
        execute_adapter_with_role(
            adapter, harness, None, cwd, options, mode, permission, timeout,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_adapter_with_role(
        adapter: &dyn HarnessAdapter,
        harness: HarnessKind,
        harness_role: Option<HarnessRole>,
        cwd: &Utf8PathBuf,
        options: HarnessOptions,
        mode: StepMode,
        permission: PermissionPosture,
        timeout: Duration,
    ) -> Result<HarnessResponse> {
        execute_adapter_with_format(
            adapter,
            harness,
            harness_role,
            cwd,
            options,
            mode,
            permission,
            timeout,
            None,
            StepArtifactFormat::Json,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_adapter_with_format(
        adapter: &dyn HarnessAdapter,
        harness: HarnessKind,
        harness_role: Option<HarnessRole>,
        cwd: &Utf8PathBuf,
        options: HarnessOptions,
        mode: StepMode,
        permission: PermissionPosture,
        timeout: Duration,
        skill: Option<String>,
        output_format: StepArtifactFormat,
    ) -> Result<HarnessResponse> {
        let skill_source = skill
            .as_ref()
            .filter(|_| {
                matches!(
                    harness.real_kind(),
                    HarnessKind::Codex | HarnessKind::FakeCodex
                )
            })
            .map(|skill| {
                PinnedSkillSource::from_skill_file(
                    skill.clone(),
                    &cwd.join(format!(".agents/skills/{skill}/SKILL.md")),
                )
            })
            .transpose()?;
        adapter
            .execute(HarnessRequest {
                harness,
                harness_role,
                step_id: harness.display_name().into(),
                skill,
                skill_source,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format,
                timeout,
                mode,
                permission,
                options,
                execution: HarnessExecution::default(),
            })
            .await
    }

    fn workdir(shim: &HarnessCliShim) -> Utf8PathBuf {
        let workdir = shim.path().join("work");
        fs::create_dir_all(&workdir).unwrap();
        Utf8PathBuf::from_path_buf(workdir).unwrap()
    }

    fn arg_vec(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    pub(super) fn harness_request_for_command_contract(
        cwd: Utf8PathBuf,
        harness_role: Option<HarnessRole>,
        options: HarnessOptions,
        permission: PermissionPosture,
        output_format: StepArtifactFormat,
    ) -> HarnessRequest {
        HarnessRequest {
            harness: HarnessKind::Codex,
            harness_role,
            step_id: "codex".to_owned(),
            skill: None,
            skill_source: None,
            prompt: TEST_PROMPT.to_owned(),
            image_attachments: Vec::new(),
            cwd,
            output_schema: json!({}),
            output_format,
            timeout: SHIM_COMPLETION_TIMEOUT,
            mode: StepMode::ReadOnly,
            permission,
            options,
            execution: HarnessExecution::default(),
        }
    }

    fn short_idle_execution() -> HarnessExecution {
        HarnessExecution {
            idle_recovery: HarnessExecutionIdleRecovery::new(HarnessIdleRecoveryPolicy {
                idle_timeout: Duration::from_millis(100),
                max_recoveries: 1,
            }),
            ..HarnessExecution::default()
        }
    }

    fn execution_with_event_sender(
        event_sender: mpsc::UnboundedSender<HarnessStreamEvent>,
    ) -> HarnessExecution {
        HarnessExecution {
            output: HarnessExecutionOutput::new(Some(event_sender), None, None, None),
            ..HarnessExecution::default()
        }
    }

    fn execution_with_live_answer_receiver(
        answer_receiver: std::sync::mpsc::Receiver<HarnessLiveAnswer>,
    ) -> HarnessExecution {
        HarnessExecution {
            control: HarnessExecutionControl {
                live_answer_receiver: Some(HarnessExecutionControl::live_answer_receiver(
                    answer_receiver,
                )),
                ..HarnessExecutionControl::default()
            },
            ..HarnessExecution::default()
        }
    }

    fn execution_with_event_sender_and_live_answer_receiver(
        event_sender: mpsc::UnboundedSender<HarnessStreamEvent>,
        answer_receiver: std::sync::mpsc::Receiver<HarnessLiveAnswer>,
    ) -> HarnessExecution {
        HarnessExecution {
            control: HarnessExecutionControl {
                live_answer_receiver: Some(HarnessExecutionControl::live_answer_receiver(
                    answer_receiver,
                )),
                ..HarnessExecutionControl::default()
            },
            output: HarnessExecutionOutput::new(Some(event_sender), None, None, None),
            ..HarnessExecution::default()
        }
    }

    fn assert_record(record: &ShimRecord, harness: &str, cwd: &Utf8PathBuf, args: Vec<String>) {
        assert_eq!(record.harness, harness);
        assert_eq!(
            fs::canonicalize(PathBuf::from(&record.cwd)).unwrap(),
            fs::canonicalize(cwd.as_std_path()).unwrap()
        );
        assert_eq!(record.args, args);
    }

    fn assert_codex_app_server_record(record: &ShimRecord, cwd: &Utf8PathBuf) {
        assert_record(record, "codex", cwd, arg_vec(&["app-server", "--stdio"]));
        assert_eq!(record.stdin, None);
    }

    fn is_context_compaction_notice(event: &TranscriptEvent) -> bool {
        matches!(
            event,
            TranscriptEvent::ToolOutput {
                method: Some(method),
                name: Some(name),
                body,
                ..
            } if method == TRANSCRIPT_CONTEXT_COMPACTION_METHOD
                && name == TRANSCRIPT_CONTEXT_COMPACTION_NAME
                && body == TRANSCRIPT_CONTEXT_COMPACTION_BODY
        )
    }

    #[test]
    fn codex_app_server_plan_mode_is_passed_only_to_turn_settings() {
        let (_temp, cwd) = temp_utf8_dir();
        let request = harness_request_for_command_contract(
            cwd,
            Some(HarnessRole::WorkflowPlan),
            HarnessOptions {
                opencode_agent: None,
                model: Some("codex-model".to_owned()),
                effort: Some("high".to_owned()),
                codex_service_tier: None,
                codex_sandbox: None,
                approval_policy: None,
            },
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Markdown,
        );
        let input = vec![json!({
            "type": "text",
            "text": TEST_PROMPT,
            "text_elements": []
        })];

        let thread_params = codex_thread_start_params(&request);
        let turn_params = codex_turn_start_params(&request, "thread_fake", input);

        assert!(thread_params.get("reasoningEffort").is_none());
        assert_eq!(
            thread_params["config"]["model_reasoning_effort"],
            turn_params["effort"]
        );
        assert!(turn_params.get("reasoningEffort").is_none());
        assert_eq!(turn_params["effort"], json!("high"));
        assert_eq!(
            turn_params["collaborationMode"]["settings"]["reasoning_effort"],
            turn_params["effort"]
        );
        assert!(thread_params.get("effort").is_none());
        assert_eq!(turn_params["collaborationMode"]["mode"], json!("plan"));
        assert_eq!(
            turn_params["collaborationMode"]["settings"]["model"],
            json!("codex-model")
        );
        assert_eq!(
            turn_params["collaborationMode"]["settings"]["reasoning_effort"],
            json!("high")
        );
        assert_eq!(
            turn_params["collaborationMode"]["settings"]["developer_instructions"],
            Value::Null
        );
    }

    #[test]
    fn explain_codex_provider_defaults_skip_forgra_effort() {
        let (_temp, cwd) = temp_utf8_dir();
        let mut request = harness_request_for_command_contract(
            cwd,
            None,
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        request.execution.workspace.explanation = true;
        request.execution.workspace.provider_defaults = true;
        let thread = codex_thread_start_params(&request);
        let turn = codex_turn_start_params(&request, "thread", Vec::new());
        assert!(thread.pointer("/config/model_reasoning_effort").is_none());
        assert!(thread.get("model").is_none());
        assert!(turn.get("collaborationMode").is_none());
        assert!(turn.get("effort").is_none());
        assert!(turn.get("model").is_none());
    }

    #[test]
    fn codex_app_server_service_tier_params_override_global_defaults() {
        let (_temp, cwd) = temp_utf8_dir();
        for (tier, expected) in [
            (None, Some(serde_json::Value::Null)),
            (
                Some(CodexServiceTierOverride::UltraFast),
                Some(serde_json::json!("ultrafast")),
            ),
            (Some(CodexServiceTierOverride::Standard), Some(Value::Null)),
            (
                Some(CodexServiceTierOverride::Fast),
                Some(Value::String("fast".to_owned())),
            ),
        ] {
            let request = harness_request_for_command_contract(
                cwd.clone(),
                Some(HarnessRole::WorkflowPlan),
                HarnessOptions {
                    codex_service_tier: tier,
                    ..HarnessOptions::default()
                },
                PermissionPosture::ReadOnly,
                StepArtifactFormat::Markdown,
            );
            let thread = codex_thread_start_params(&request);
            let turn = codex_turn_start_params(&request, "thread", Vec::new());

            assert_eq!(thread.get("serviceTier").cloned(), expected);
            assert_eq!(turn.get("serviceTier").cloned(), expected);
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_effort_warnings_use_target_catalog_outside_worktree() -> Result<()> {
        use crate::harness_catalog::{
            HarnessCatalog, parse_codex_debug_models, save_tui_model_catalog,
        };

        let shim = HarnessCliShim::new(ShimMode::CodexAppEffortMismatch);
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut catalog = HarnessCatalog::default();
        let entry =
            parse_codex_debug_models(r#"[{"model":"limited","supported_efforts":["low"]}]"#)?;
        catalog.harnesses.insert(HarnessKind::Codex, entry);
        save_tui_model_catalog(&root, &catalog)?;

        let mut request = codex_markdown_request(&shim, HarnessRole::Git);
        request.options.model = Some("limited".into());
        request.options.effort = Some("medium".into());
        request.execution.workspace.catalog_root = Some(root);
        let (warnings, mut received) = mpsc::unbounded_channel();
        request.execution.output.effort_warnings = Some(warnings);
        let response = CodexAdapter.execute(request).await?;
        for expected in ["not advertised", "provider reported effort low"] {
            let note = received.try_recv()?;
            assert!(note.contains(expected) && note.contains("requested effort medium"));
            assert!(response.stderr.contains(&note));
        }
        assert!(response.output.is_some());
        Ok(())
    }

    #[tokio::test]
    async fn codex_effort_provider_results() {
        for mode in [
            ShimMode::CodexAppThreadEffortError,
            ShimMode::CodexAppEffortError,
            ShimMode::CodexAppEffortMissing,
            ShimMode::CodexAppEffortMismatch,
        ] {
            let shim = HarnessCliShim::new(mode);
            let cwd = workdir(&shim);
            let result = execute_adapter(
                &CodexAdapter,
                HarnessKind::Codex,
                &cwd,
                HarnessOptions {
                    model: Some("codex-model".into()),
                    effort: Some("medium".into()),
                    ..Default::default()
                },
                StepMode::ReadOnly,
                PermissionPosture::ReadOnly,
                SHIM_COMPLETION_TIMEOUT,
            )
            .await;
            match mode {
                ShimMode::CodexAppThreadEffortError | ShimMode::CodexAppEffortError => {
                    let error = format!("{:#}", result.unwrap_err());
                    assert!(error.contains("unsupported effort"), "{error}");
                    assert!(error.contains("codex-model") && error.contains("medium"));
                }
                _ => {
                    let response = result.unwrap();
                    let mismatch = matches!(mode, ShimMode::CodexAppEffortMismatch);
                    assert_eq!(
                        response.actual_invocation.unwrap().effort.as_deref(),
                        mismatch.then_some("low")
                    );
                    assert_eq!(
                        response.stderr.contains("provider reported effort"),
                        mismatch
                    );
                }
            }
            let records = shim.records();
            let expected = fs::canonicalize(&cwd).unwrap();
            let count = records
                .iter()
                .filter(|r| fs::canonicalize(&r.cwd).is_ok_and(|path| path == expected))
                .count();
            assert_eq!(count, 1);
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_service_tier_rejection_is_not_retried_or_downgraded() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppServiceTierError);
        let cwd = workdir(&shim);
        let error = CodexAdapter
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowPlan),
                step_id: "plan".to_owned(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.to_owned(),
                image_attachments: Vec::new(),
                cwd,
                output_schema: json!({}),
                output_format: StepArtifactFormat::Markdown,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions {
                    codex_service_tier: Some(CodexServiceTierOverride::Fast),
                    ..HarnessOptions::default()
                },
                execution: HarnessExecution::default(),
            })
            .await
            .unwrap_err();

        assert!(
            format!("{error:#}").contains("fast service tier unavailable"),
            "{error:#}"
        );
        assert_eq!(shim.records().len(), 1);
    }

    #[test]
    fn codex_app_server_ask_review_and_no_role_use_ephemeral_default_mode() {
        for (role, permission, format) in [
            (
                Some(HarnessRole::WorkflowReview),
                PermissionPosture::ReadOnly,
                StepArtifactFormat::Json,
            ),
            (
                Some(HarnessRole::WorkflowAsk),
                PermissionPosture::WorkspaceWrite,
                StepArtifactFormat::Json,
            ),
            (
                None,
                PermissionPosture::ReadOnly,
                StepArtifactFormat::Markdown,
            ),
        ] {
            let (_temp, cwd) = temp_utf8_dir();
            let request = harness_request_for_command_contract(
                cwd,
                role,
                HarnessOptions {
                    opencode_agent: None,
                    model: Some("codex-model".to_owned()),
                    effort: Some("medium".to_owned()),
                    codex_service_tier: None,
                    codex_sandbox: None,
                    approval_policy: None,
                },
                permission,
                format,
            );
            let input = vec![json!({
                "type": "text",
                "text": TEST_PROMPT,
                "text_elements": []
            })];

            let thread_params = codex_thread_start_params(&request);
            let turn_params = codex_turn_start_params(&request, "thread_fake", input);

            assert_eq!(thread_params["ephemeral"], true, "{role:?}");
            assert!(thread_params.get("reasoningEffort").is_none());
            assert_eq!(
                thread_params["config"]["model_reasoning_effort"],
                turn_params["effort"]
            );
            assert!(turn_params.get("reasoningEffort").is_none());
            assert_eq!(turn_params["effort"], json!("medium"));
            assert_eq!(
                turn_params["collaborationMode"]["settings"]["reasoning_effort"],
                turn_params["effort"]
            );
            assert!(thread_params.get("effort").is_none());
            let mode = &turn_params["collaborationMode"];
            assert_eq!(mode["mode"], json!("default"), "{role:?}");
            assert_eq!(mode["settings"]["model"], json!("codex-model"), "{role:?}");
            assert_eq!(
                mode["settings"]["reasoning_effort"],
                json!("medium"),
                "{role:?}"
            );
        }
    }

    #[test]
    fn codex_app_server_infers_role_default_effort_when_unset() {
        let (_temp, cwd) = temp_utf8_dir();
        for (role, expected_effort) in [
            (HarnessRole::WorkflowAsk, "xhigh"),
            (HarnessRole::WorkflowPlan, "xhigh"),
            (HarnessRole::WorkflowImplement, "medium"),
            (HarnessRole::WorkflowReview, "high"),
            (HarnessRole::Git, "high"),
            (HarnessRole::ConflictResolution, "xhigh"),
        ] {
            let request = harness_request_for_command_contract(
                cwd.clone(),
                Some(role),
                HarnessOptions {
                    opencode_agent: None,
                    model: Some("codex-model".to_owned()),
                    effort: None,
                    codex_service_tier: None,
                    codex_sandbox: None,
                    approval_policy: None,
                },
                PermissionPosture::WorkspaceWrite,
                StepArtifactFormat::Json,
            );
            let input = vec![json!({
                "type": "text",
                "text": TEST_PROMPT,
                "text_elements": []
            })];

            let thread_params = codex_thread_start_params(&request);
            let turn_params = codex_turn_start_params(&request, "thread_fake", input);

            assert!(thread_params.get("reasoningEffort").is_none());
            assert_eq!(
                thread_params["config"]["model_reasoning_effort"],
                turn_params["effort"]
            );
            assert!(turn_params.get("reasoningEffort").is_none());
            assert_eq!(turn_params["effort"], json!(expected_effort));
            assert_eq!(
                turn_params["collaborationMode"]["settings"]["reasoning_effort"],
                turn_params["effort"]
            );
        }
    }

    #[test]
    fn codex_app_server_turn_keeps_process_cwd_separate_from_writable_root() {
        let (_temp, workspace_root) = temp_utf8_dir();
        let process_cwd = workspace_root.join("nested");
        fs::create_dir_all(&process_cwd).unwrap();
        let mut request = harness_request_for_command_contract(
            process_cwd.clone(),
            Some(HarnessRole::WorkflowImplement),
            HarnessOptions {
                codex_sandbox: Some(CodexSandboxMode::WorkspaceWrite),
                ..HarnessOptions::default()
            },
            PermissionPosture::WorkspaceWrite,
            StepArtifactFormat::Json,
        );
        request.execution.workspace.workspace_writable_root = Some(workspace_root.clone());
        let input = vec![json!({
            "type": "text",
            "text": TEST_PROMPT,
            "text_elements": []
        })];

        let turn_params = codex_turn_start_params(&request, "thread_fake", input);

        assert_eq!(turn_params["cwd"], json!(process_cwd.as_str()));
        assert_eq!(
            turn_params["sandboxPolicy"]["writableRoots"],
            json!([workspace_root.as_str()])
        );
    }

    #[test]
    fn codex_app_server_turn_input_includes_local_images_after_text() {
        let (_temp, cwd) = temp_utf8_dir();
        let image_path = cwd.join("screenshot.png");
        let mut request = harness_request_for_command_contract(
            cwd,
            None,
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Markdown,
        );
        request.image_attachments = vec![HarnessImageAttachment {
            name: "screenshot.png".to_owned(),
            path: image_path.clone(),
            mime_type: "image/png".to_owned(),
            width: 640,
            height: 480,
            size_bytes: 12_345,
        }];

        let input = codex_turn_input(&request).unwrap();

        assert_eq!(
            input,
            vec![
                json!({
                    "type": "text",
                    "text": TEST_PROMPT,
                    "text_elements": []
                }),
                json!({
                    "type": "localImage",
                    "path": image_path.as_str(),
                    "detail": null
                })
            ]
        );
    }

    #[test]
    fn codex_app_server_turn_input_uses_pinned_skill_source_over_cwd_shadow() {
        let (_temp, root) = temp_utf8_dir();
        let pinned_file = root.join("original/.agents/skills/source-skill/SKILL.md");
        let shadow_file = root.join("work/.agents/skills/source-skill/SKILL.md");
        fs::create_dir_all(pinned_file.parent().unwrap()).unwrap();
        fs::create_dir_all(shadow_file.parent().unwrap()).unwrap();
        fs::write(&pinned_file, "---\nname: source-skill\n---\noriginal\n").unwrap();
        fs::write(&shadow_file, "---\nname: source-skill\n---\nshadow\n").unwrap();
        let pin =
            PinnedSkillSource::from_skill_file("source-skill".to_owned(), &pinned_file).unwrap();
        let mut request = harness_request_for_command_contract(
            root.join("work"),
            None,
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Markdown,
        );
        request.skill = Some("source-skill".to_owned());
        request.skill_source = Some(pin.clone());

        let input = codex_turn_input(&request).unwrap();

        assert_eq!(
            input[0],
            json!({
                "type": "skill",
                "name": "source-skill",
                "path": pin.path.as_str()
            })
        );
    }

    #[test]
    fn codex_app_server_turn_input_errors_when_skill_has_no_pinned_source() {
        let (_temp, cwd) = temp_utf8_dir();
        let mut request = harness_request_for_command_contract(
            cwd,
            None,
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Markdown,
        );
        request.skill = Some("source-skill".to_owned());

        let error = codex_turn_input(&request).unwrap_err().to_string();

        assert!(error.contains("selected skill 'source-skill' has no pinned source"));
    }

    #[test]
    fn codex_app_server_turn_input_errors_when_pinned_skill_hash_changed() {
        let (_temp, root) = temp_utf8_dir();
        let pinned_file = root.join(".agents/skills/source-skill/SKILL.md");
        fs::create_dir_all(pinned_file.parent().unwrap()).unwrap();
        fs::write(&pinned_file, "---\nname: source-skill\n---\noriginal\n").unwrap();
        let pin =
            PinnedSkillSource::from_skill_file("source-skill".to_owned(), &pinned_file).unwrap();
        fs::write(&pinned_file, "---\nname: source-skill\n---\nchanged\n").unwrap();
        let mut request = harness_request_for_command_contract(
            root,
            None,
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Markdown,
        );
        request.skill = Some("source-skill".to_owned());
        request.skill_source = Some(pin);

        let error = format!("{:#}", codex_turn_input(&request).unwrap_err());

        assert!(error.contains("pinned skill source"));
        assert!(error.contains("changed"));
    }

    #[test]
    fn codex_app_server_other_user_input_uses_tui_custom_answer_label() {
        let options = codex_user_question_options(&json!({
            "options": [
                {
                    "label": "Use default",
                    "description": "Use the generated default."
                }
            ],
            "isOther": true
        }));

        assert_eq!(options.len(), 2);
        assert_eq!(options[1].label, "None of the above");
        assert_eq!(
            options[1].description,
            "Provide the answer in notes or type it in the CLI."
        );
    }

    #[test]
    fn codex_app_server_user_input_question_carries_kind() {
        let (_temp, cwd) = temp_utf8_dir();
        let request = harness_request_for_command_contract(
            cwd,
            None,
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        let batch = codex_harness_user_questions(
            &json!({
                "questions": [{
                    "id": "q1",
                    "header": "Question 1/1",
                    "question": "For staged rows, choose how to proceed.",
                    "options": []
                }, {"id":"q2","question":"Private","isSecret":true}]
            }),
            &request,
        )
        .unwrap();
        let question = batch.first;
        let safe = question.explain.unwrap();
        let secret = batch.remaining[0].explain.as_ref().unwrap();
        assert!(safe.batch && !safe.secret && secret.secret);
        assert_ne!(safe.id, secret.id);
        assert_eq!(question.kind, HarnessQuestionKind::CodexAppServerUserInput);
        assert_eq!(
            question.question,
            "Question 1/1\nFor staged rows, choose how to proceed."
        );
    }

    #[test]
    fn codex_ask_thread_retention_is_opt_in() {
        let (_temp, cwd) = temp_utf8_dir();
        let mut request = harness_request_for_command_contract(
            cwd,
            Some(HarnessRole::WorkflowAsk),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Markdown,
        );
        assert_eq!(codex_thread_start_params(&request)["ephemeral"], true);
        request.execution.workspace.retain_thread = true;
        assert_eq!(codex_thread_start_params(&request)["ephemeral"], false);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn real_adapters_record_default_command_contracts() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;

        let response = execute_adapter(
            &codex,
            HarnessKind::Codex,
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap_or_else(|error| panic!("{error:#}; records={:?}", shim.records()));
        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );

        let records = shim.records();
        assert_eq!(records.len(), 1);
        assert_codex_app_server_record(&records[0], &cwd);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn real_adapters_translate_skill_prompts_before_schema_wrapping() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        fs::create_dir_all(cwd.join(".agents/skills/grill-me")).unwrap();
        fs::write(cwd.join(".agents/skills/grill-me/SKILL.md"), "grill").unwrap();
        let codex = CodexAdapter;

        execute_adapter_with_format(
            &codex,
            HarnessKind::Codex,
            None,
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
            Some("grill-me".to_owned()),
            StepArtifactFormat::Json,
        )
        .await
        .unwrap();

        let records = shim.records();
        assert_codex_app_server_record(&records[0], &cwd);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn real_adapters_record_override_command_contracts() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;

        let codex_response = execute_adapter(
            &codex,
            HarnessKind::Codex,
            &cwd,
            HarnessOptions {
                opencode_agent: None,
                model: Some("codex-model".into()),
                effort: Some("medium".into()),
                codex_service_tier: None,
                codex_sandbox: Some(CodexSandboxMode::DangerFullAccess),
                approval_policy: None,
            },
            StepMode::Mutating,
            PermissionPosture::WorkspaceWrite,
            SHIM_COMPLETION_TIMEOUT,
        )
        .await
        .unwrap();
        let codex_actual = codex_response.actual_invocation.unwrap();
        assert_eq!(codex_actual.effort.as_deref(), Some("medium"));

        let records = shim.records();
        assert_eq!(records.len(), 1);
        assert_codex_app_server_record(&records[0], &cwd);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_workflow_plan_uses_app_server() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;

        let response = execute_adapter_with_role(
            &codex,
            HarnessKind::Codex,
            Some(HarnessRole::WorkflowPlan),
            &cwd,
            HarnessOptions {
                opencode_agent: None,
                model: Some("codex-model".into()),
                effort: Some("high".into()),
                codex_service_tier: None,
                codex_sandbox: None,
                approval_policy: None,
            },
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        let actual = response.actual_invocation.unwrap();
        assert_eq!(actual.thread_id.as_deref(), Some("thread_fake"));
        assert_eq!(actual.turn_id.as_deref(), Some("turn_fake_1"));
        assert_eq!(actual.model.as_deref(), Some("shim-codex"));
        assert_eq!(actual.effort.as_deref(), Some("high"));
        assert_eq!(actual.provider.as_deref(), Some("openai"));
        let records = shim.records();
        assert_eq!(records.len(), 1);
        assert_codex_app_server_record(&records[0], &cwd);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_rate_limit_tracks_only_live_retries_until_progress_or_turn_end() {
        check_rate_limit_turn(ShimMode::CodexAppRateLimit).await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_rate_limit_transitions_arrive_before_heartbeat_response() {
        check_rate_limit_turn(ShimMode::CodexAppHeartbeatRateLimit).await;
    }

    async fn check_rate_limit_turn(mode: ShimMode) {
        let shim = HarnessCliShim::new(mode);
        let (sender, mut events) = mpsc::unbounded_channel();
        let mut request = codex_markdown_request(&shim, HarnessRole::WorkflowPlan);
        request.step_id = "plan".into();
        request.execution = execution_with_event_sender(sender);
        let heartbeat = matches!(mode, ShimMode::CodexAppHeartbeatRateLimit);
        if heartbeat {
            request.execution.idle_recovery.policy.idle_timeout = Duration::from_secs(2);
        }
        let cwd = request.cwd.clone();
        let turn = tokio::spawn(async move { CodexAdapter.execute(request).await });

        let mut order = Vec::new();
        let mut starts = Vec::new();
        while let Some(event) = events.recv().await {
            match event {
                HarnessStreamEvent::RateLimit {
                    step_id,
                    started_at,
                } => {
                    assert_eq!(step_id, "plan");
                    if let Some(start) = started_at {
                        starts.push(start);
                        order.push("start");
                    } else {
                        order.push("clear");
                    }
                    // The server withholds recovery and then the thread/read
                    // response until each live transition reaches this receiver.
                    if heartbeat && starts.len() == 1 {
                        let gate = if started_at.is_some() {
                            "retry-visible"
                        } else {
                            "retry-cleared"
                        };
                        fs::write(cwd.join(gate), "").unwrap();
                    }
                }
                HarnessStreamEvent::Stdout { chunk, .. } if chunk.contains("willRetry") => {
                    order.push("quoted");
                }
                HarnessStreamEvent::Usage { .. } => order.push("usage"),
                HarnessStreamEvent::Stderr { chunk, .. } if chunk.contains("resumed") => {
                    order.push("reasoning");
                }
                _ => {}
            }
        }
        let response = turn.await.unwrap().unwrap();
        assert_eq!(response.request_usage.len(), 1);
        assert!(response.stderr.contains("Rejected stale Codex"));
        assert!(response.stderr.contains("Reconnecting... 2/5"));
        assert!(!response.stderr.contains("idle recovery"));
        assert_eq!(
            order,
            [
                "quoted",
                "start",
                "usage",
                "clear",
                "reasoning",
                "start",
                "clear"
            ]
        );
        assert!(starts[1] > starts[0]);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_context_compaction_emits_one_semantic_notice() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppContextCompaction);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let (event_sender, mut event_receiver) = mpsc::unbounded_channel();

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd,
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution: HarnessExecution::new(
                    HarnessExecutionControl::default(),
                    HarnessExecutionOutput::new(Some(event_sender), None, None, None),
                    HarnessExecutionWorkspace::default(),
                ),
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        assert_eq!(response.usage.context_window_compactions, 1);
        assert!(!response.stdout.contains("Context compacted"));
        assert!(!response.stderr.contains("Context compacted"));

        let mut notice_count = 0;
        let mut raw_stream = String::new();
        while let Ok(event) = event_receiver.try_recv() {
            match event {
                HarnessStreamEvent::SemanticTranscript { event, .. }
                    if is_context_compaction_notice(&event) =>
                {
                    notice_count += 1;
                }
                HarnessStreamEvent::Stdout { chunk, .. }
                | HarnessStreamEvent::Stderr { chunk, .. } => raw_stream.push_str(&chunk),
                _ => {}
            }
        }

        assert_eq!(notice_count, 1);
        assert!(!raw_stream.contains("Context compacted"), "{raw_stream}");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_process_pool_reuses_same_directory_process() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        let pool = CodexProcessPool::new();
        let owner = pool.acquire_owner(&cwd).unwrap();
        let codex = CodexAdapter;

        let mut first = harness_request_for_command_contract(
            cwd.clone(),
            Some(HarnessRole::WorkflowReview),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        first.execution.workspace.codex_process_owner = Some(owner.clone());
        let first = codex.execute(first).await.unwrap();

        let mut second = harness_request_for_command_contract(
            cwd.clone(),
            Some(HarnessRole::WorkflowReview),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        second.options.effort = Some("medium".into());
        second.execution.workspace.codex_process_owner = Some(owner.clone());
        let second = codex.execute(second).await.unwrap();

        let records = shim.records();
        assert_eq!(records.len(), 1);
        assert_codex_app_server_record(&records[0], &cwd);
        assert!(first.stderr.contains("Codex app-server process spawned"));
        assert!(second.stderr.contains("Codex app-server process reused"));
        let first_actual = first.actual_invocation.unwrap();
        let second_actual = second.actual_invocation.unwrap();
        assert_eq!(
            first_actual.codex_process_key,
            second_actual.codex_process_key
        );
        assert!(first_actual.codex_pool_instance_id.is_some());
        assert_eq!(
            first_actual.codex_pool_instance_id,
            second_actual.codex_pool_instance_id
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_process_pool_uses_distinct_processes_for_distinct_directories() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let first_cwd = workdir(&shim);
        let second_cwd = Utf8PathBuf::from_path_buf(shim.path().join("other-work")).unwrap();
        fs::create_dir_all(&second_cwd).unwrap();
        let pool = CodexProcessPool::new();
        let first_owner = pool.acquire_owner(&first_cwd).unwrap();
        let second_owner = pool.acquire_owner(&second_cwd).unwrap();
        let codex = CodexAdapter;

        let mut first = harness_request_for_command_contract(
            first_cwd.clone(),
            Some(HarnessRole::WorkflowReview),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        first.execution.workspace.codex_process_owner = Some(first_owner);
        codex.execute(first).await.unwrap();

        let mut second = harness_request_for_command_contract(
            second_cwd.clone(),
            Some(HarnessRole::WorkflowReview),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        second.execution.workspace.codex_process_owner = Some(second_owner);
        codex.execute(second).await.unwrap();

        let records = shim.records();
        assert_eq!(records.len(), 2);
        assert_codex_app_server_record(&records[0], &first_cwd);
        assert_codex_app_server_record(&records[1], &second_cwd);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_process_pool_borrow_only_probe_releases_created_process() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        let pool = CodexProcessPool::new();

        {
            let mut client = pool.borrow(&cwd).await.unwrap();
            client.initialize().await.unwrap();
            assert_eq!(pool.stats().live_workers, 1);
            assert_eq!(pool.stats().borrowers, 1);
        }

        assert_eq!(pool.stats().entries, 0);
        assert_eq!(shim.records().len(), 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_process_pool_releases_owned_process_before_reacquire() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        let pool = CodexProcessPool::new();
        let codex = CodexAdapter;

        let owner = pool.acquire_owner(&cwd).unwrap();
        let mut first = harness_request_for_command_contract(
            cwd.clone(),
            Some(HarnessRole::WorkflowReview),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        first.execution.workspace.codex_process_owner = Some(owner.clone());
        let first = codex.execute(first).await.unwrap();
        drop(owner);
        assert_eq!(pool.stats().entries, 0);

        let owner = pool.acquire_owner(&cwd).unwrap();
        let mut second = harness_request_for_command_contract(
            cwd.clone(),
            Some(HarnessRole::WorkflowReview),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        second.execution.workspace.codex_process_owner = Some(owner);
        let second = codex.execute(second).await.unwrap();

        let records = shim.records();
        assert_eq!(records.len(), 2);
        assert!(first.stderr.contains("Codex app-server process spawned"));
        assert!(second.stderr.contains("Codex app-server process spawned"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_process_owner_shutdown_recreates_process_without_releasing_owner() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        let pool = CodexProcessPool::new();
        let owner = pool.acquire_owner(&cwd).unwrap();
        let codex = CodexAdapter;

        let mut first = harness_request_for_command_contract(
            cwd.clone(),
            Some(HarnessRole::WorkflowReview),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        first.execution.workspace.codex_process_owner = Some(owner.clone());
        let first = codex.execute(first).await.unwrap();
        assert_eq!(pool.stats().entries, 1);
        assert_eq!(pool.stats().owners, 1);
        assert_eq!(pool.stats().live_workers, 1);

        owner.shutdown_worker().unwrap();
        assert_eq!(pool.stats().entries, 1);
        assert_eq!(pool.stats().owners, 1);
        assert_eq!(pool.stats().live_workers, 0);

        let mut second = harness_request_for_command_contract(
            cwd.clone(),
            Some(HarnessRole::WorkflowReview),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        second.execution.workspace.codex_process_owner = Some(owner);
        let second = codex.execute(second).await.unwrap();

        assert_eq!(shim.records().len(), 2);
        assert!(first.stderr.contains("Codex app-server process spawned"));
        assert!(second.stderr.contains("Codex app-server process spawned"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_process_pool_evicts_dead_process_without_replay() {
        let shim = HarnessCliShim::new(ShimMode::ExitMidTurn);
        let cwd = workdir(&shim);
        let pool = CodexProcessPool::new();
        let owner = pool.acquire_owner(&cwd).unwrap();
        let codex = CodexAdapter;

        let mut request = harness_request_for_command_contract(
            cwd.clone(),
            Some(HarnessRole::WorkflowReview),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        request.execution.workspace.codex_process_owner = Some(owner.clone());
        let error = codex.execute(request).await.unwrap_err();

        let message = format!("{error:#}");
        assert!(
            message.contains("fake codex exited mid-turn")
                || message.contains("codex app-server exited without a response"),
            "{message}"
        );
        assert_eq!(shim.records().len(), 1);
        assert_eq!(pool.stats().owners, 1);
        assert_eq!(pool.stats().live_workers, 0);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_adapter_uses_app_server() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;

        execute_adapter_with_role(
            &codex,
            HarnessKind::Codex,
            Some(HarnessRole::WorkflowReview),
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap();

        let records = shim.records();
        assert_eq!(records.len(), 1);
        assert_codex_app_server_record(&records[0], &cwd);
        assert!(!records[0].args.iter().any(|arg| arg == "exec"));
        assert!(!records[0].args.iter().any(|arg| arg == "--output-schema"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_extracts_final_text_without_tool_output() {
        let shim = HarnessCliShim::new(ShimMode::NotLoadedMixedOutput);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;

        let response = execute_adapter_with_role(
            &codex,
            HarnessKind::Codex,
            Some(HarnessRole::WorkflowReview),
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        assert!(response.stdout.contains("tool output before final"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_does_not_complete_from_streamed_json_without_turn_completed() {
        let shim = HarnessCliShim::new(ShimMode::StreamedJsonNoTurnCompleted);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let execution = short_idle_execution();
        let idle_notes = execution.idle_recovery_notes_handle();

        let error = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution,
            })
            .await
            .unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("Codex idle stall"), "{message}");
        assert!(
            message.contains("after 1 idle recovery attempt(s)"),
            "{message}"
        );
        assert_eq!(shim.records().len(), 1);
        assert_eq!(idle_notes.snapshot().len(), 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_queues_user_question_without_live_answer_channel() {
        let shim = HarnessCliShim::new(ShimMode::RequestUserInput);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let (event_sender, mut event_receiver) = mpsc::unbounded_channel();

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution: execution_with_event_sender(event_sender),
            })
            .await
            .unwrap();
        assert_eq!(response.usage.tool_calls, 1);
        assert_eq!(response.usage.tokens_read, 12);
        assert_eq!(response.usage.tokens_written, 5);
        assert_eq!(response.usage.tokens_cached, 3);
        let user_question = response.user_question.unwrap().first;
        assert_eq!(user_question.question, "Need input\nChoose an answer");
        assert_eq!(user_question.options.len(), 2);
        assert_eq!(user_question.options[0].label, "First");
        assert_eq!(user_question.options[1].label, "Second");
        let mut emitted_user_question = false;
        while let Ok(event) = event_receiver.try_recv() {
            emitted_user_question |= matches!(event, HarnessStreamEvent::UserQuestion { .. });
        }
        assert!(!emitted_user_question);
    }

    fn codex_question_request(
        shim: &HarnessCliShim,
        role: HarnessRole,
        event_sender: mpsc::UnboundedSender<HarnessStreamEvent>,
        answer_receiver: std::sync::mpsc::Receiver<HarnessLiveAnswer>,
    ) -> HarnessRequest {
        HarnessRequest {
            timeout: Duration::ZERO,
            execution: execution_with_event_sender_and_live_answer_receiver(
                event_sender,
                answer_receiver,
            ),
            ..harness_request_for_command_contract(
                workdir(shim),
                Some(role),
                HarnessOptions::default(),
                PermissionPosture::ReadOnly,
                StepArtifactFormat::Json,
            )
        }
    }

    #[tokio::test]
    async fn codex_async_plan_workflow_waits_for_each_answer_then_repairs_before_implement()
    -> Result<()> {
        use crate::artifacts::{ArtifactStore, StepStatus, TaskStatus};
        use crate::task_runner::{TaskControl, TaskOptions, TaskRunner, answer_user_step};
        use crate::user_questions::read_queued_user_question;
        use crate::workflows::types::{StepAutomationMode, WorkflowInput};

        for mode in [ShimMode::AsyncWorkflow, ShimMode::SuccessJson] {
            let _shim = HarnessCliShim::new(mode);
            let (_temp, target) = crate::test_support::temp_git_repo();
            let runner = TaskRunner::new(
                crate::workflows::built_in_registry()?,
                HarnessAdapterMap::real(),
            );
            let options = TaskOptions::with_run_test_commands([(
                "tests".into(),
                vec![vec!["git".into(), "status".into()]],
            )])
            .with_step_automation_overrides([("plan".into(), StepAutomationMode::Automatic)])
            .with_serial(true);
            let run = runner
                .start_controlled_with_options(
                    "plan_implement_review",
                    WorkflowInput {
                        user_prompt: "Add a greeting".into(),
                        target: target.clone(),
                        input: None,
                        image_attachments: vec![],
                    },
                    1,
                    TaskControl::default(),
                    options.clone(),
                )
                .await?;
            let store = ArtifactStore::open(&target, run.task_id)?;
            let metadata = store.read_metadata()?;
            assert_eq!(
                run.status,
                TaskStatus::WaitingForUser,
                "{:?}",
                metadata.step("plan")
            );
            assert_eq!(metadata.step("implement").unwrap().attempts, 0);
            assert!(metadata.step("plan").unwrap().artifact.is_none());
            if matches!(mode, ShimMode::SuccessJson) {
                // Assistant text alone, including after repair, is never a plan.
                assert!(metadata.step("plan").unwrap().attempts >= 2);
                assert!(
                    metadata
                        .step("plan")
                        .unwrap()
                        .error
                        .as_deref()
                        .unwrap()
                        .contains("markdown")
                );
                continue;
            }
            let first = read_queued_user_question(&store, "plan")?;
            assert_eq!(first.question, "Which greeting?");
            assert_eq!(first.remaining.len(), 1);
            let next = answer_user_step(&target, run.task_id, "plan", json!({"answer":"Welcome"}))?;
            assert_eq!(next.status, TaskStatus::WaitingForUser);
            assert_eq!(
                runner.resume(&target, run.task_id).await?.status,
                TaskStatus::WaitingForUser
            );
            let second = read_queued_user_question(&store, "plan")?;
            assert_eq!(second.question, "What punctuation?");
            assert!(second.remaining.is_empty());
            assert_eq!(
                store.read_metadata()?.step("implement").unwrap().attempts,
                0
            );
            answer_user_step(&target, run.task_id, "plan", json!({"notes":"Two dots"}))?;
            assert_eq!(
                runner.resume(&target, run.task_id).await?.status,
                TaskStatus::WaitingForUser
            );
            let metadata = store.read_metadata()?;
            let plan = metadata.latest_step_execution("plan").unwrap();
            assert!(
                matches!(&plan.difficulty,Some(crate::artifacts::PlanClassification::Scored(a)) if matches!(a.breakdown,Some(crate::artifacts::Breakdown::Indivisible{..})))
            );
            let classifier = plan.requests.last().unwrap();
            assert_eq!(classifier.selection.step, PLAN_DIFFICULTY_INVOCATION);
            let evidence = classifier.evidence.as_ref().unwrap();
            assert_eq!(evidence.thread_default.as_deref(), Some("shim-codex"));
            assert_eq!(evidence.model.as_deref(), Some("gpt-6.3-astra"));
            assert_eq!(plan.forecast[0].role, Some(HarnessRole::ImplementMedium));
            assert_eq!(
                metadata.step("plan").unwrap().status,
                StepStatus::Completed,
                "{:?}",
                metadata.step("plan")
            );
            assert_eq!(
                store.read_markdown_artifact("plan")?.trim(),
                "Use Welcome with two dots"
            );
            assert_eq!(
                metadata.step("implement").unwrap().status,
                StepStatus::WaitingForUser
            );
            assert!(
                metadata.step("implement").unwrap().artifact.is_some(),
                "{:?}",
                metadata.step("implement")
            );
            assert_eq!(store.step_user_answers("plan")?.len(), 2);
            let mut saved_options = metadata.runtime_options.clone().expect("runtime options");
            assert!(
                saved_options
                    .profile_approvals
                    .values()
                    .all(Option::is_none)
            );
            saved_options.profile_approvals.clear();
            let mut expected_options = options.clone().with_step_automation_overrides([
                ("plan".into(), StepAutomationMode::Automatic),
                ("replan".into(), StepAutomationMode::Manual),
            ]);
            // Preparation froze the subtask threshold from project
            // configuration, whose absent-setting default is now xHigh.
            expected_options.subtasks_minimum = crate::harness_config::RefactorMinimum::XHigh;
            // The absent Replan setting now freezes as Disabled.
            expected_options.replan_minimum = crate::harness_config::RefactorMinimum::Disabled;
            assert_eq!(&saved_options, &expected_options);
        }
        Ok(())
    }

    fn codex_markdown_request(shim: &HarnessCliShim, role: HarnessRole) -> HarnessRequest {
        harness_request_for_command_contract(
            workdir(shim),
            Some(role),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Markdown,
        )
    }

    #[tokio::test]
    async fn codex_live_implement_batch_is_durable_and_replayed_on_repair() -> Result<()> {
        use crate::artifacts::{ArtifactStore, TaskStatus};
        use crate::task_runner::{TaskControl, TaskEvent, TaskOptions, TaskRunner};
        use crate::user_questions::read_queued_user_question;
        use crate::workflows::types::{StepAutomationMode, WorkflowInput};

        let _shim = HarnessCliShim::new(ShimMode::AsyncRepair);
        let (_temp, target) = crate::test_support::temp_git_repo();
        let runner = TaskRunner::new(
            crate::workflows::built_in_registry()?,
            HarnessAdapterMap::real(),
        );
        let (events, mut dialogs) = mpsc::unbounded_channel();
        let (answers, receiver) = mpsc::unbounded_channel();
        let run = runner.start_controlled_with_options(
            "plan_implement_review",
            WorkflowInput {
                user_prompt: "Add a greeting".into(),
                target: target.clone(),
                input: None,
                image_attachments: vec![],
            },
            1,
            TaskControl {
                event_sender: Some(events),
                live_answer_receiver: Some(Arc::new(tokio::sync::Mutex::new(receiver))),
                ..Default::default()
            },
            TaskOptions::default().with_step_automation_overrides([
                ("plan".into(), StepAutomationMode::Automatic),
                ("replan".into(), StepAutomationMode::Automatic),
            ]),
        );
        let respond = async {
            let mut store = None;
            let mut seen = 0;
            while let Some(event) = dialogs.recv().await {
                match event {
                    TaskEvent::Started { task_id, .. } => {
                        store = Some(ArtifactStore::open(&target, task_id).unwrap());
                    }
                    TaskEvent::Harness(HarnessStreamEvent::UserQuestion { step_id, batch }) => {
                        let store = store.as_ref().unwrap();
                        assert_eq!(step_id, "implement");
                        let saved = read_queued_user_question(store, &step_id).unwrap();
                        assert_eq!(saved.question, batch.first.question);
                        assert_eq!(store.step_user_answers(&step_id).unwrap().len(), seen);
                        assert_eq!(
                            store.read_metadata().unwrap().status,
                            TaskStatus::WaitingForUser
                        );
                        let text = match seen {
                            0 => {
                                assert_eq!(saved.remaining[0].question, "What punctuation?");
                                "Welcome"
                            }
                            1 => {
                                assert!(saved.remaining.is_empty());
                                "Two dots"
                            }
                            _ => panic!("repair repeated an answered question"),
                        };
                        answers
                            .send(HarnessLiveAnswer {
                                selected_index: 0,
                                selected_indices: Vec::new(),
                                answer: json!({"answer": text}),
                                notes: None,
                            })
                            .unwrap();
                        seen += 1;
                    }
                    _ => {}
                }
            }
            seen
        };
        let (outcome, seen) = tokio::time::timeout(Duration::from_secs(90), async {
            tokio::join!(run, respond)
        })
        .await?;
        let store = ArtifactStore::open(&target, outcome?.task_id)?;
        let metadata = store.read_metadata()?;
        let step = metadata.step("implement").unwrap();
        assert_eq!(seen, 2, "{step:?}");
        assert_eq!(step.attempts, 2, "{step:?}");
        assert!(step.artifact.is_some(), "{step:?}");
        let repair = std::fs::read_to_string(store.prompt_path("implement"))?;
        for text in [
            "Which greeting?",
            "What punctuation?",
            "Welcome",
            "Two dots",
        ] {
            assert_eq!(repair.matches(text).count(), 1, "{repair}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn codex_async_questions_survive_heartbeat_worker_eviction() -> Result<()> {
        let shim = HarnessCliShim::new(ShimMode::AsyncHeartbeatTimeout);
        let mut request = codex_markdown_request(&shim, HarnessRole::WorkflowPlan);
        request.execution = short_idle_execution();
        let response = CodexAdapter.execute(request).await?;
        let batch = response.user_question.expect("durable question fallback");
        assert_eq!(batch.first.question, "Which greeting?");
        assert_eq!(batch.remaining[0].question, "What punctuation?");
        assert_eq!(shim.records().len(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn codex_async_plan_questions_interrupt_once_and_replace_the_draft() -> Result<()> {
        for (mode, expected) in [
            (ShimMode::AsyncInterrupt, "# Welcome.."),
            (ShimMode::AsyncRace, "# Partial"),
        ] {
            let shim = HarnessCliShim::new(mode);
            let (events, mut dialogs) = mpsc::unbounded_channel();
            let (answers, receiver) = std::sync::mpsc::channel();
            let mut request = codex_markdown_request(&shim, HarnessRole::WorkflowPlan);
            request.execution =
                execution_with_event_sender_and_live_answer_receiver(events, receiver);
            let (warnings, mut received) = mpsc::unbounded_channel();
            request.execution.output.effort_warnings = Some(warnings);
            let mut snapshot = crate::prompt_catalog::PromptCatalog::load_for_target(&request.cwd)?
                .snapshot_for_workflow("plan_implement_review");
            snapshot
                .templates
                .get_mut("callsite.task.question_answers")
                .unwrap()
                .template = "{{prompt}}\nFrozen decisions:\n{{question_answers}}".to_owned();
            request.execution.workspace.prompt_snapshot = Some(Box::new(snapshot));
            let answer = async {
                let mut seen = vec![];
                let mut boundaries = vec![];
                use crate::agent_progress::Update;
                while let Some(event) = dialogs.recv().await {
                    if let HarnessStreamEvent::Progress {
                        update: update @ (Update::Reset | Update::AnswerContinuation),
                        ..
                    } = &event
                    {
                        boundaries.push(update.clone());
                    }
                    let HarnessStreamEvent::UserQuestion { batch, .. } = event else {
                        continue;
                    };
                    for q in std::iter::once(batch.first).chain(batch.remaining) {
                        assert_eq!(q.kind, HarnessQuestionKind::CodexAppServerUserInput);
                        let (index, notes) = match seen.len() {
                            0 => {
                                assert!(q.options[0].recommended);
                                assert!(!q.options[1].recommended);
                                assert_eq!(q.options[1].label, "Welcome");
                                assert_eq!(q.options[2].label, "None of the above");
                                (1, None)
                            }
                            1 => (0, Some("Two dots")),
                            2 if matches!(mode, ShimMode::AsyncRace) => (0, None),
                            _ => panic!("duplicate dialog"),
                        };
                        seen.push(q.question);
                        answers
                            .send(HarnessLiveAnswer {
                                selected_index: index,
                                selected_indices: Vec::new(),
                                answer: crate::user_questions::user_question_answer_payload(
                                    index,
                                    &q.options[index],
                                    notes,
                                ),
                                notes: notes.map(str::to_owned),
                            })
                            .unwrap();
                    }
                }
                assert_eq!(boundaries, [Update::Reset, Update::AnswerContinuation]);
                seen
            };
            let (result, seen) = tokio::time::timeout(Duration::from_secs(60), async {
                tokio::join!(CodexAdapter.execute(request), answer)
            })
            .await?;
            let response = result?;
            let prompt = response.final_prompt.as_deref().unwrap();
            assert!(prompt.contains("Frozen decisions:"));
            assert_eq!(prompt.matches(TEST_PROMPT).count(), 1);
            let mut expected_questions = vec!["Which greeting?", "What punctuation?"];
            if matches!(mode, ShimMode::AsyncRace) {
                expected_questions.push("Ready?");
                assert!(
                    received
                        .try_recv()?
                        .contains("provider reported effort low")
                );
                assert!(received.try_recv().is_err());
                assert_eq!(
                    response
                        .stderr
                        .matches("provider reported effort low")
                        .count(),
                    1
                );
                assert_eq!(
                    response
                        .actual_invocation
                        .as_ref()
                        .unwrap()
                        .effort
                        .as_deref(),
                    Some("xhigh")
                );
            }
            assert_eq!(seen, expected_questions);
            assert_eq!(
                response.output,
                Some(HarnessOutput::Markdown(expected.into()))
            );
            assert_eq!(response.usage.tokens_read, 24);
            assert_eq!(response.request_usage.len(), 2);
            assert_eq!(
                response.actual_invocation.unwrap().turn_id.as_deref(),
                Some("turn_fake_2")
            );
            assert!(
                response
                    .stderr
                    .contains("Rejected stale Codex app-server notification turn/completed")
            );
            assert_eq!(shim.records().len(), 1);
        }
        Ok(())
    }

    #[tokio::test]
    async fn codex_async_plan_unattended_collects_summary_and_batch() -> Result<()> {
        for mode in [ShimMode::AsyncSummary, ShimMode::AsyncRace] {
            let shim = HarnessCliShim::new(mode);
            let response = CodexAdapter
                .execute(codex_markdown_request(&shim, HarnessRole::WorkflowPlan))
                .await?;
            assert!(response.output.is_none());
            let batch = response.user_question.unwrap();
            if matches!(mode, ShimMode::AsyncSummary) {
                assert_eq!(batch.first.question, "Summary only?");
                assert!(batch.remaining.is_empty());
            } else {
                assert_eq!(batch.first.question, "Which greeting?");
                assert_eq!(batch.remaining.len(), 1);
                assert_eq!(batch.remaining[0].question, "What punctuation?");
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn codex_async_plan_cancellation_does_not_continue() {
        let shim = HarnessCliShim::new(ShimMode::AsyncInterrupt);
        let (events, mut dialogs) = mpsc::unbounded_channel();
        let (_answers, receiver) = std::sync::mpsc::channel();
        let mut request = codex_markdown_request(&shim, HarnessRole::WorkflowPlan);
        request.execution = execution_with_event_sender_and_live_answer_receiver(events, receiver);
        let cancel = request.execution.control.cancellation_token.clone();
        let cancel_on_question = async {
            while let Some(event) = dialogs.recv().await {
                if matches!(event, HarnessStreamEvent::UserQuestion { .. }) {
                    cancel.cancel();
                    return;
                }
            }
            panic!("missing dialog")
        };
        let (result, ()) = tokio::join!(CodexAdapter.execute(request), cancel_on_question);
        assert!(result.unwrap_err().to_string().contains("aborted by user"));
    }

    #[tokio::test]
    async fn codex_native_plan_requires_a_plan_item_only_for_markdown_plan_steps() -> Result<()> {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let plan = CodexAdapter
            .execute(codex_markdown_request(&shim, HarnessRole::WorkflowPlan))
            .await?;
        assert_eq!(plan.output, Some(HarnessOutput::Markdown(String::new())));
        let revised = CodexAdapter
            .execute(codex_markdown_request(&shim, HarnessRole::Replan))
            .await?;
        assert_eq!(revised.output, Some(HarnessOutput::Markdown(String::new())));
        let ask = CodexAdapter
            .execute(codex_markdown_request(&shim, HarnessRole::WorkflowAsk))
            .await?;
        assert!(!ask.output.unwrap().markdown().unwrap().is_empty());
        Ok(())
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_live_question_errors_when_event_channel_closed() {
        let shim = HarnessCliShim::new(ShimMode::RequestUserInput);
        let (events, receiver) = mpsc::unbounded_channel();
        drop(receiver);
        let (_answers, answers_rx) = std::sync::mpsc::channel();
        let request =
            codex_question_request(&shim, HarnessRole::WorkflowReview, events, answers_rx);

        let error = tokio::time::timeout(Duration::from_secs(60), CodexAdapter.execute(request))
            .await
            .expect("closed question channel should not hang")
            .unwrap_err();
        assert!(
            format!("{error:#}").contains("live harness event channel closed while sending Codex app-server user input request"),
            "{error:#}"
        );
    }

    #[cfg(feature = "tui-harness-tests")]
    #[tokio::test(flavor = "current_thread")]
    async fn native_approval_denial_survives_successful_codex_turn() {
        let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
        for read_only in [false, true] {
            let (_temp, cwd) = temp_utf8_dir();
            fs::write(cwd.join("native-policy"), "ok").unwrap();
            let mut request = harness_request_for_command_contract(
                cwd,
                Some(HarnessRole::WorkflowImplement),
                HarnessOptions {
                    approval_policy: Some(ApprovalPolicy::ProviderAuto),
                    codex_sandbox: read_only.then_some(CodexSandboxMode::ReadOnly),
                    ..Default::default()
                },
                PermissionPosture::WorkspaceWrite,
                StepArtifactFormat::Markdown,
            );
            request.mode = StepMode::Mutating;
            request.prompt = "native-denial".into();
            let (tx, mut events) = mpsc::unbounded_channel();
            let (answers, rx) = std::sync::mpsc::channel();
            if !read_only {
                answers
                    .send(HarnessLiveAnswer {
                        selected_index: 1,
                        selected_indices: Vec::new(),
                        answer: json!({"index":2}),
                        notes: None,
                    })
                    .unwrap();
            }
            drop(answers);
            request.execution = execution_with_event_sender_and_live_answer_receiver(tx, rx);
            request.execution.workspace.verified_implementation = true;
            let response = CodexAdapter.execute(request).await.unwrap();
            let approval = response.actual_invocation.unwrap().approval.unwrap();
            assert!(approval.review_blocked);
            assert_eq!(
                approval.effective == ApprovalPolicy::ProviderAuto,
                !read_only
            );
            let mut asked = false;
            while let Ok(event) = events.try_recv() {
                asked |= matches!(event, HarnessStreamEvent::UserQuestion { .. });
            }
            assert_eq!(asked, !read_only);
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_grants_requested_permissions_on_approval() {
        let shim = HarnessCliShim::new(ShimMode::RequestPermissionsApproval);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let (answer_sender, answer_receiver) = std::sync::mpsc::channel();
        answer_sender
            .send(HarnessLiveAnswer {
                selected_index: 0,
                selected_indices: Vec::new(),
                answer: json!({"index": 1, "answer": "Deny"}),
                notes: Some("freeform approval notes".to_owned()),
            })
            .unwrap();

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution: execution_with_live_answer_receiver(answer_receiver),
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        assert!(
            !response
                .actual_invocation
                .unwrap()
                .approval
                .unwrap()
                .review_blocked
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_approval_denies_selected_deny_even_when_notes_approve() {
        let shim = HarnessCliShim::new(ShimMode::RequestPermissionsApproval);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let (answer_sender, answer_receiver) = std::sync::mpsc::channel();
        answer_sender
            .send(HarnessLiveAnswer {
                selected_index: 1,
                selected_indices: Vec::new(),
                answer: json!({"index": 2, "answer": "Approve"}),
                notes: Some("approve".to_owned()),
            })
            .unwrap();

        let mut execution = execution_with_live_answer_receiver(answer_receiver);
        let approval = execution.output.track_approval();
        let result = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution,
            })
            .await;

        let error = result.unwrap_err();
        assert!(approval.borrow().as_ref().unwrap().review_blocked);
        assert!(
            format!("{error:#}")
                .contains("permission approval response did not include requested permissions"),
            "{error:#}"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_ask_full_access_accepts_mcp_elicitation() {
        let shim = HarnessCliShim::new(ShimMode::RequestMcpElicitation);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let options = HarnessOptions {
            approval_policy: Some(ApprovalPolicy::FullAccess),
            ..Default::default()
        };

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowAsk),
                step_id: "ask".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options,
                execution: HarnessExecution::default(),
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        assert!(!response.stderr.contains("user rejected MCP tool call"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_ask_user_mcp_elicitation_uses_live_approval() {
        let shim = HarnessCliShim::new(ShimMode::RequestMcpElicitation);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let (event_sender, mut event_receiver) = mpsc::unbounded_channel();
        let (answer_sender, answer_receiver) = std::sync::mpsc::channel();
        answer_sender
            .send(HarnessLiveAnswer {
                selected_index: 0,
                selected_indices: Vec::new(),
                answer: json!({"index": 1, "answer": "Approve"}),
                notes: None,
            })
            .unwrap();
        let options = HarnessOptions {
            approval_policy: Some(ApprovalPolicy::AskUser),
            ..Default::default()
        };

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options,
                execution: execution_with_event_sender_and_live_answer_receiver(
                    event_sender,
                    answer_receiver,
                ),
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        let mut approval_question = None;
        while let Ok(event) = event_receiver.try_recv() {
            if let HarnessStreamEvent::UserQuestion { batch, .. } = event {
                let user_question = batch.first;
                approval_question = Some(user_question);
            }
        }
        let approval_question = approval_question.expect("approval question");
        assert_eq!(
            approval_question.kind,
            HarnessQuestionKind::CodexAppServerApproval
        );
        assert!(
            approval_question
                .question
                .contains("Allow MCP tool to continue?"),
            "{}",
            approval_question.question
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_timeout_pauses_while_waiting_for_live_answer() {
        let response =
            codex_turn_with_delayed_answer(HarnessExecutionIdleRecovery::default()).await;
        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_idle_heartbeat_continues_same_thread_without_interrupt() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppIdleRecovery);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let mut execution = short_idle_execution();
        let (sender, mut events) = mpsc::unbounded_channel();
        execution.output.event_sender = Some(sender);
        let idle_notes = execution.idle_recovery_notes_handle();

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::ZERO,
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution,
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        let actual = response.actual_invocation.unwrap();
        assert_eq!(actual.thread_id.as_deref(), Some("thread_fake"));
        assert_eq!(shim.records().len(), 1);
        assert!(response.stderr.contains("idle recovery 1/1"));
        assert!(!response.stderr.contains("turn interrupt received"));
        use crate::agent_progress::Update;
        let boundaries = std::iter::from_fn(|| events.try_recv().ok())
            .filter_map(|event| match event {
                HarnessStreamEvent::Progress {
                    update: update @ (Update::Reset | Update::AnswerContinuation),
                    ..
                } => Some(update),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(boundaries, [Update::Reset, Update::Reset]);
        assert!(
            response
                .stderr
                .contains("continuation turn on same thread after interrupt: false")
        );
        assert_eq!(idle_notes.snapshot().len(), 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_ignores_stale_turn_notifications_before_continuation_start_response()
    {
        let shim = HarnessCliShim::new(ShimMode::CodexAppIdleRecoveryStaleTurn);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let (event_sender, mut event_receiver) = mpsc::unbounded_channel();
        let mut execution = short_idle_execution();
        execution.output.event_sender = Some(event_sender);

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Markdown,
                timeout: Duration::ZERO,
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution,
            })
            .await
            .unwrap();

        assert_eq!(
            response.output.as_ref().and_then(HarnessOutput::markdown),
            Some("{\"harness\":\"codex\",\"turn\":2}")
        );
        assert_eq!(response.actual_invocation.as_ref().unwrap().effort, None);
        assert_eq!(response.usage.tool_calls, 1);
        assert_eq!(response.usage.tokens_read, 12);
        assert_eq!(response.usage.tokens_written, 5);
        assert_eq!(response.usage.tokens_cached, 3);
        assert!(response.stdout.contains("\"turn\":2"));
        assert!(!response.stdout.contains("stale agent delta from turn 1"));
        assert!(!response.stdout.contains("stale tool output from turn 1"));
        assert!(
            response
                .stderr
                .contains("Rejected stale Codex app-server notification item/agentMessage/delta")
        );
        assert!(response.stderr.contains(
            "Rejected stale Codex app-server notification item/commandExecution/outputDelta"
        ));
        assert!(
            response
                .stderr
                .contains("Rejected stale Codex app-server notification item/completed")
        );
        assert!(
            response
                .stderr
                .contains("Rejected stale Codex app-server notification turn/completed")
        );
        assert!(
            response.stderr.contains(
                "expected threadId=thread_fake turnId=turn_fake_2; actual threadId=thread_fake turnId=turn_fake_1"
            )
        );
        assert!(
            !response
                .stderr
                .contains("\"method\":\"item/agentMessage/delta\"")
        );

        let mut events = Vec::new();
        while let Ok(event) = event_receiver.try_recv() {
            events.push(event);
        }
        let semantic_events = events
            .iter()
            .filter_map(|event| {
                if let HarnessStreamEvent::SemanticTranscript { event, .. } = event {
                    Some(format!("{event:?}"))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            semantic_events.contains("\\\"turn\\\":2"),
            "{semantic_events}"
        );
        assert_eq!(semantic_events.matches("ETA five minutes").count(), 1);
        assert!(
            !semantic_events.contains("stale agent delta from turn 1"),
            "{semantic_events}"
        );
        assert!(
            !semantic_events.contains("stale tool output from turn 1"),
            "{semantic_events}"
        );
        assert!(
            !semantic_events.contains("stale_cmd_fake"),
            "{semantic_events}"
        );

        let stdout_events = events
            .iter()
            .filter_map(|event| {
                if let HarnessStreamEvent::Stdout { chunk, .. } = event {
                    Some(chunk.as_str())
                } else {
                    None
                }
            })
            .collect::<String>();
        assert!(stdout_events.contains("\"turn\":2"), "{stdout_events}");
        assert!(
            !stdout_events.contains("stale agent delta from turn 1"),
            "{stdout_events}"
        );
        assert!(
            !stdout_events.contains("stale tool output from turn 1"),
            "{stdout_events}"
        );

        let max_streamed_tool_calls = events
            .iter()
            .filter_map(|event| {
                if let HarnessStreamEvent::Usage { usage, .. } = event {
                    Some(usage.tool_calls)
                } else {
                    None
                }
            })
            .max()
            .unwrap_or_default();
        assert_eq!(max_streamed_tool_calls, 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_disabled_idle_still_obeys_wall_deadline() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatActiveCompletes);
        let mut request = harness_request_for_command_contract(
            workdir(&shim),
            None,
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        request.execution = short_idle_execution();
        request.execution.idle_recovery.policy.idle_timeout = Duration::ZERO;
        request.timeout = Duration::from_secs(1);
        let notes = request.execution.idle_recovery_notes_handle();
        let error = CodexAdapter.execute(request).await.unwrap_err();
        assert!(
            format!("{error:#}").contains("turn timed out after 1s"),
            "{error:#}"
        );
        assert!(notes.snapshot().is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_heartbeat_rearms_only_after_output() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatStalls);
        let mut request = harness_request_for_command_contract(
            workdir(&shim),
            None,
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        request.execution = short_idle_execution();
        let notes = request.execution.idle_recovery_notes_handle();
        let response = CodexAdapter.execute(request).await.unwrap();
        assert_eq!(response.stderr.matches("Next check in").count(), 1);
        assert!(response.stdout.contains("work"));
        let notes = notes.snapshot();
        assert_eq!(notes.len(), 2);
        assert!(notes[0].contains("still reported active"));
        assert!(notes[1].contains("reported idle"));
        assert!(
            notes
                .iter()
                .all(|note| note.contains("no meaningful progress"))
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_active_heartbeat_waits_without_recovery_note() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatActiveCompletes);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let execution = short_idle_execution();
        let idle_notes = execution.idle_recovery_notes_handle();

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution,
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        assert_eq!(shim.records().len(), 1);
        assert!(response.stderr.contains("Next check in"));
        assert!(!response.stderr.contains("idle recovery"));
        assert!(idle_notes.snapshot().is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn difficulty_idle_stops_before_any_continuation() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatActiveCompletes);
        let mut request = harness_request_for_command_contract(
            workdir(&shim),
            None,
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Json,
        );
        request.step_id = PLAN_DIFFICULTY_INVOCATION.into();
        request.timeout = Duration::ZERO;
        request.execution = short_idle_execution();
        request.execution.idle_recovery.policy.max_recoveries = 0;
        let error = CodexAdapter.execute(request).await.unwrap_err();
        assert!(
            format!("{error:#}").contains("after 0 idle recovery"),
            "{error:#}"
        );
        assert_eq!(shim.records().len(), 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_heartbeat_interleaved_completion_finishes_without_recovery() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatInterleavedCompleted);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let execution = short_idle_execution();
        let idle_notes = execution.idle_recovery_notes_handle();

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution,
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        assert_eq!(response.usage.tokens_read, 12);
        assert_eq!(response.usage.tokens_written, 5);
        assert_eq!(response.usage.tokens_cached, 3);
        assert_eq!(response.usage.tool_calls, 1);
        assert!(response.stdout.contains(r#""harness":"codex""#));
        assert_eq!(shim.records().len(), 1);
        assert!(!response.stderr.contains("idle recovery"));
        assert!(idle_notes.snapshot().is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_heartbeat_preserves_plan_under_pressure_without_turn_items() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatTruncatedPlan);
        let mut request = harness_request_for_command_contract(
            workdir(&shim),
            Some(HarnessRole::WorkflowPlan),
            HarnessOptions::default(),
            PermissionPosture::ReadOnly,
            StepArtifactFormat::Markdown,
        );
        request.execution = short_idle_execution();
        request.execution.idle_recovery.policy.idle_timeout = Duration::from_secs(1);

        let response = CodexAdapter.execute(request).await.unwrap();
        let Some(HarnessOutput::Markdown(plan)) = response.output else {
            panic!("missing plan");
        };
        assert_eq!(plan.len(), 3309);
        assert_eq!(plan, format!("{}Last step", "a".repeat(3300)));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_heartbeat_interleaved_user_input_is_returned() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatInterleavedUserInput);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let execution = short_idle_execution();
        let idle_notes = execution.idle_recovery_notes_handle();

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution,
            })
            .await
            .unwrap();

        let user_question = response.user_question.unwrap().first;
        assert_eq!(user_question.question, "Need input\nChoose an answer");
        assert_eq!(user_question.options.len(), 2);
        assert_eq!(shim.records().len(), 1);
        assert!(!response.stderr.contains("idle recovery"));
        assert!(idle_notes.snapshot().is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_heartbeat_answers_live_requests_without_recovery() {
        for (mode, answer) in [
            (ShimMode::CodexAppHeartbeatTimeoutUserInput, "First"),
            (ShimMode::CodexAppHeartbeatInterleavedApproval, "Approve"),
            (ShimMode::CodexAppHeartbeatTimeoutApproval, "Approve"),
        ] {
            let shim = HarnessCliShim::new(mode);
            let cwd = workdir(&shim);
            let codex = CodexAdapter;
            let (answer_sender, answer_receiver) = std::sync::mpsc::channel();
            answer_sender
                .send(HarnessLiveAnswer {
                    selected_index: 0,
                    selected_indices: Vec::new(),
                    answer: json!({"answer": answer}),
                    notes: None,
                })
                .unwrap();
            let mut execution = short_idle_execution();
            let idle_notes = execution.idle_recovery_notes_handle();
            execution.control.live_answer_receiver = Some(Arc::new(Mutex::new(answer_receiver)));

            let response = codex
                .execute(HarnessRequest {
                    harness: HarnessKind::Codex,
                    harness_role: Some(HarnessRole::WorkflowReview),
                    step_id: "review".into(),
                    skill: None,
                    skill_source: None,
                    prompt: TEST_PROMPT.into(),
                    image_attachments: Vec::new(),
                    cwd: cwd.clone(),
                    output_schema: json!({}),
                    output_format: StepArtifactFormat::Json,
                    timeout: Duration::from_secs(5),
                    mode: StepMode::ReadOnly,
                    permission: PermissionPosture::ReadOnly,
                    options: HarnessOptions::default(),
                    execution,
                })
                .await
                .unwrap_or_else(|error| panic!("{mode:?} {error:#}"));

            assert_eq!(
                response.output,
                Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true}))),
                "{mode:?}"
            );
            assert_eq!(shim.records().len(), 1, "{mode:?}");
            assert!(!response.stderr.contains("idle recovery"), "{mode:?}");
            assert!(idle_notes.snapshot().is_empty(), "{mode:?}");
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_heartbeat_request_failure_recovers_same_server() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatReadError);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let execution = short_idle_execution();
        let idle_notes = execution.idle_recovery_notes_handle();

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution,
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        assert_eq!(shim.records().len(), 1);
        assert!(response.stderr.contains("idle recovery 1/1"));
        assert!(response.stderr.contains("thread read failed"));
        assert!(
            response
                .stderr
                .contains("request-failure recovery after interrupt: true")
        );
        let notes = idle_notes.snapshot();
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("thread read failed"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_heartbeat_progress_cannot_revive_evicted_worker() {
        for mode in [
            ShimMode::CodexAppHeartbeatTimeoutProgress,
            ShimMode::CodexAppHeartbeatTimeoutYield,
        ] {
            let shim = HarnessCliShim::new(mode);
            let mut request = harness_request_for_command_contract(
                workdir(&shim),
                None,
                HarnessOptions::default(),
                PermissionPosture::ReadOnly,
                StepArtifactFormat::Json,
            );
            request.execution = short_idle_execution();
            let notes = request.execution.idle_recovery_notes_handle();
            let response = CodexAdapter.execute(request).await.unwrap();
            assert!(response.stdout.contains("work"));
            assert_eq!(shim.records().len(), 2);
            assert_eq!(notes.snapshot().len(), 1);
            assert!(notes.snapshot()[0].contains("request timed out"));
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_heartbeat_system_error_restarts_after_recovery_failure() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatSystemErrorRestart);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let execution = short_idle_execution();
        let idle_notes = execution.idle_recovery_notes_handle();

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                // A successful recovery starts two processes under the same turn deadline.
                timeout: SHIM_COMPLETION_TIMEOUT * 2,
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution,
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        assert_eq!(shim.records().len(), 2);
        assert!(response.stderr.contains("idle recovery 1/1"));
        assert!(response.stderr.contains("reported status systemError"));
        assert!(response.stderr.contains("turn interrupt received"));
        assert!(response.stderr.contains("same-server continuation failed"));
        assert!(
            response
                .stderr
                .contains("restarting app-server with a continuation prompt")
        );
        assert!(
            response
                .stderr
                .contains("restart fallback continuation prompt received")
        );
        assert_eq!(idle_notes.snapshot().len(), 1);
    }

    async fn codex_turn_with_delayed_answer(
        idle_recovery: HarnessExecutionIdleRecovery,
    ) -> HarnessResponse {
        let shim = HarnessCliShim::new(ShimMode::RequestUserInput);
        let (events, mut receiver) = mpsc::unbounded_channel();
        let (answers, answers_rx) = std::sync::mpsc::channel();
        let mut request =
            codex_question_request(&shim, HarnessRole::WorkflowReview, events, answers_rx);
        request.timeout = SHIM_COMPLETION_TIMEOUT;
        request.execution.idle_recovery = idle_recovery;

        let answer_question = async move {
            loop {
                let event = tokio::time::timeout(SHIM_COMPLETION_TIMEOUT, receiver.recv())
                    .await
                    .expect("timed out waiting for a user question")
                    .expect("event channel closed before the user question");
                if matches!(event, HarnessStreamEvent::UserQuestion { .. }) {
                    break;
                }
            }
            // Advance only the time spent waiting for the answer. Shim startup uses real time.
            tokio::time::pause();
            tokio::time::advance(SHIM_COMPLETION_TIMEOUT + Duration::from_secs(1)).await;
            tokio::time::resume();
            answers
                .send(HarnessLiveAnswer {
                    selected_index: 1,
                    selected_indices: Vec::new(),
                    answer: json!({"answer": "Second"}),
                    notes: None,
                })
                .unwrap();
        };
        let (response, ()) = tokio::time::timeout(Duration::from_secs(60), async {
            tokio::join!(CodexAdapter.execute(request), answer_question)
        })
        .await
        .expect("the turn should complete after its answer");
        response.unwrap()
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_live_question_pauses_idle_recovery() {
        let idle_recovery = short_idle_execution().idle_recovery;
        let idle_notes = idle_recovery.notes_handle();
        let response = codex_turn_with_delayed_answer(idle_recovery).await;
        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        assert!(!response.stderr.contains("idle recovery"));
        assert!(idle_notes.snapshot().is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_honors_sandbox_override() {
        let shim = HarnessCliShim::new(ShimMode::SuccessJson);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;

        execute_adapter_with_role(
            &codex,
            HarnessKind::Codex,
            Some(HarnessRole::WorkflowReview),
            &cwd,
            HarnessOptions {
                opencode_agent: None,
                model: None,
                effort: None,
                codex_service_tier: None,
                codex_sandbox: Some(CodexSandboxMode::WorkspaceWrite),
                approval_policy: None,
            },
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap();

        let records = shim.records();
        assert_eq!(records.len(), 1);
        assert_codex_app_server_record(&records[0], &cwd);
    }

    #[cfg(not(windows))]
    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_timeout_fails_even_without_turn_completion() {
        let shim = HarnessCliShim::new(ShimMode::SleepForTimeout);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;

        let error = execute_adapter_with_role(
            &codex,
            HarnessKind::Codex,
            Some(HarnessRole::WorkflowPlan),
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(1),
        )
        .await
        .unwrap_err();

        assert!(format!("{error:#}").contains("Codex app-server turn timed out after 1s"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_zero_timeout_allows_turn_completion() {
        let shim = HarnessCliShim::new(ShimMode::RequestUserInput);
        let (events, mut receiver) = mpsc::unbounded_channel();
        let (answers, answers_rx) = std::sync::mpsc::channel();
        let request = codex_question_request(&shim, HarnessRole::WorkflowPlan, events, answers_rx);
        let answer_question = async {
            while let Some(event) = receiver.recv().await {
                if let HarnessStreamEvent::UserQuestion { batch, .. } = event {
                    let user_question = batch.first;
                    assert_eq!(
                        user_question.kind,
                        HarnessQuestionKind::CodexAppServerUserInput
                    );
                    answers
                        .send(HarnessLiveAnswer {
                            selected_index: 0,
                            selected_indices: Vec::new(),
                            answer: json!({"index": 0, "answer": "First"}),
                            notes: None,
                        })
                        .unwrap();
                    return;
                }
            }
            panic!("the turn ended before its question arrived");
        };
        let (response, ()) = tokio::time::timeout(Duration::from_secs(60), async {
            tokio::join!(CodexAdapter.execute(request), answer_question)
        })
        .await
        .expect("zero-timeout turn should complete after its answer");
        let response = response.unwrap();
        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn real_adapter_nonzero_exit_includes_stderr() {
        let shim = HarnessCliShim::new(ShimMode::NonzeroStderr);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;

        let error = execute_adapter(
            &codex,
            HarnessKind::Codex,
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("Codex app-server"));
        assert!(message.contains("fake harness failure on codex"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_bounds_large_raw_stdout_tail_and_keeps_full_log() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppLargeRawStream);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let stdout_path = cwd.join("codex-large.stdout.log");

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution: HarnessExecution {
                    output: HarnessExecutionOutput::new(
                        None,
                        Some(stdout_path.clone()),
                        None,
                        None,
                    ),
                    ..HarnessExecution::default()
                },
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        assert!(response.stdout.len() <= HARNESS_OUTPUT_TAIL_CAP);
        let stdout_log = fs::read_to_string(stdout_path).unwrap();
        assert!(stdout_log.len() > HARNESS_OUTPUT_TAIL_CAP);
        assert!(stdout_log.contains("codex-noise"));
        assert!(stdout_log.contains(r#"{"harness":"codex","ok":true}"#));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_bounds_internal_stderr_before_response_logs_and_events() {
        let shim = HarnessCliShim::new(ShimMode::CodexAppLargeStderr);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let stderr_path = cwd.join("codex-large.stderr.log");
        let (event_sender, mut event_receiver) = mpsc::unbounded_channel();

        let response = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution: HarnessExecution {
                    output: HarnessExecutionOutput::new(
                        Some(event_sender),
                        None,
                        Some(stderr_path.clone()),
                        None,
                    ),
                    ..HarnessExecution::default()
                },
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
        );
        assert!(response.stderr.len() <= HARNESS_OUTPUT_TAIL_CAP);
        assert!(
            response
                .stderr
                .contains("Codex app-server stderr truncated/dropped")
        );
        assert!(response.stderr.contains("useful app-server stderr tail"));

        let stderr_log = fs::read_to_string(stderr_path).unwrap();
        assert!(stderr_log.len() <= HARNESS_OUTPUT_TAIL_CAP + 2048);
        assert!(stderr_log.contains("Codex app-server stderr truncated/dropped"));
        assert!(stderr_log.contains("useful app-server stderr tail"));

        let mut retained_stderr_event = None;
        while let Ok(event) = event_receiver.try_recv() {
            if let HarnessStreamEvent::Stderr { chunk, .. } = event
                && chunk.contains("useful app-server stderr tail")
            {
                retained_stderr_event = Some(chunk);
            }
        }
        let retained_stderr_event = retained_stderr_event.expect("retained stderr event");
        assert!(retained_stderr_event.len() <= HARNESS_OUTPUT_TAIL_CAP);
        assert!(retained_stderr_event.contains("Codex app-server stderr truncated/dropped"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_app_server_failure_emits_partial_usage_snapshot() {
        let shim = HarnessCliShim::new(ShimMode::NonzeroStderr);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;
        let (event_sender, mut event_receiver) = mpsc::unbounded_channel();

        let error = codex
            .execute(HarnessRequest {
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowReview),
                step_id: "review".into(),
                skill: None,
                skill_source: None,
                prompt: TEST_PROMPT.into(),
                image_attachments: Vec::new(),
                cwd,
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(5),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution: execution_with_event_sender(event_sender),
            })
            .await
            .unwrap_err();

        assert!(format!("{error:#}").contains("fake harness failure on codex"));
        let mut latest_usage = None;
        while let Ok(event) = event_receiver.try_recv() {
            if let HarnessStreamEvent::Usage { usage, .. } = event {
                latest_usage = Some(usage);
            }
        }
        let usage = latest_usage.expect("partial usage snapshot");
        assert_eq!(usage.tool_calls, 1);
        assert_eq!(usage.tokens_read, 12);
        assert_eq!(usage.tokens_written, 5);
        assert_eq!(usage.tokens_cached, 3);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn codex_windows_sandbox_launch_failure_mentions_profile_override_without_retry() {
        let shim = HarnessCliShim::new(ShimMode::WindowsSandboxFailure);
        let cwd = workdir(&shim);
        let codex = CodexAdapter;

        let error = execute_adapter(
            &codex,
            HarnessKind::Codex,
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("CreateProcessAsUserW failed: 5"));
        assert!(message.contains("approval_policy: \"full_access\""));
        assert_eq!(shim.records().len(), 1);
    }

    #[tokio::test]
    async fn fake_harnesses_simulate_supported_harnesses() {
        let (_temp, cwd) = temp_utf8_dir();
        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            ("codex".into(), vec![FakeAction::json(json!({"ok": true}))]),
            (
                "antigravity".into(),
                vec![FakeAction::json_with_effects(
                    json!({"ok": true}),
                    [FakeEffect::write_file(
                        "changed.txt".to_owned(),
                        "done".to_owned(),
                    )],
                )],
            ),
        ]));

        let mut map = HarnessAdapterMap::new();
        map.insert(HarnessKind::FakeCodex, fake.clone());
        map.insert(HarnessKind::FakeAntigravity, fake.clone());

        for (kind, step) in [
            (HarnessKind::FakeCodex, "codex"),
            (HarnessKind::FakeAntigravity, "antigravity"),
        ] {
            map.execute(HarnessRequest {
                harness: kind,
                harness_role: None,
                step_id: step.into(),
                skill: None,
                skill_source: None,
                prompt: "test".into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(1),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution: HarnessExecution::default(),
            })
            .await
            .unwrap();
        }

        assert_eq!(fake.calls(), ["codex", "antigravity"]);
        assert_eq!(fs::read_to_string(cwd.join("changed.txt")).unwrap(), "done");
    }

    #[tokio::test]
    async fn fake_adapter_supports_outcomes_and_prompt_capture() {
        let (_temp, cwd) = temp_utf8_dir();
        let fake = FakeHarnessAdapter::with_actions([
            ("json".into(), vec![FakeAction::json(json!({"ok": true}))]),
            (
                "text".into(),
                vec![FakeAction::text("markdown result".to_owned())],
            ),
            (
                "invalid".into(),
                vec![FakeAction::invalid_json("not valid json".to_owned())],
            ),
            (
                "question".into(),
                vec![FakeAction::ask_user(HarnessUserQuestion {
                    explain: None,
                    question: "Pick one".to_owned(),
                    options: vec![UserQuestionOption {
                        label: "First".to_owned(),
                        description: "Use the first option.".to_owned(),
                        recommended: true,
                    }],
                    kind: HarnessQuestionKind::Clarification,
                    restored_indices: Vec::new(),
                })],
            ),
        ]);

        let request = |step_id: &str, output_format| HarnessRequest {
            harness: HarnessKind::FakeCodex,
            harness_role: None,
            step_id: step_id.to_owned(),
            skill: None,
            skill_source: None,
            prompt: "test".into(),
            image_attachments: Vec::new(),
            cwd: cwd.clone(),
            output_schema: json!({}),
            output_format,
            timeout: Duration::from_secs(1),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution: HarnessExecution::default(),
        };

        let json_response = fake
            .execute(request("json", StepArtifactFormat::Json))
            .await
            .unwrap();
        let text_response = fake
            .execute(request("text", StepArtifactFormat::Markdown))
            .await
            .unwrap();
        let invalid_response = fake
            .execute(request("invalid", StepArtifactFormat::Json))
            .await
            .unwrap();
        let question_response = fake
            .execute(request("question", StepArtifactFormat::Markdown))
            .await
            .unwrap();

        assert_eq!(
            json_response.output,
            Some(HarnessOutput::Json(json!({"ok": true})))
        );
        assert_eq!(
            text_response.output,
            Some(HarnessOutput::Markdown("markdown result".to_owned()))
        );
        assert_eq!(invalid_response.stdout, "not valid json");
        assert_eq!(
            question_response
                .user_question
                .as_ref()
                .map(|batch| batch.first.question.as_str()),
            Some("Pick one")
        );

        let requests = fake.requests();
        let prompts = [
            json_response.final_prompt.as_deref(),
            text_response.final_prompt.as_deref(),
            invalid_response.final_prompt.as_deref(),
            question_response.final_prompt.as_deref(),
        ];
        for (request, prompt) in requests.iter().zip(prompts) {
            assert_eq!(Some(request.prompt.as_str()), prompt);
        }
        assert!(
            requests[0]
                .prompt
                .contains("Respond with JSON matching this schema:")
        );
        assert_eq!(requests[1].prompt, "test");
    }

    #[tokio::test]
    async fn fake_adapter_runs_effects_in_order_before_json_outcome() {
        let (_temp, cwd) = temp_utf8_dir();
        let transcript_path = cwd.join("transcript.log");
        let fake = FakeHarnessAdapter::with_actions([(
            "effects".into(),
            vec![FakeAction::json_with_effects(
                json!({"ok": true}),
                [
                    FakeEffect::write_file("ordered.txt".to_owned(), "first".to_owned()),
                    FakeEffect::write_file("ordered.txt".to_owned(), "second".to_owned()),
                    FakeEffect::idle_recovery_note("idle recovery".to_owned()),
                ],
            )],
        )]);

        let response = fake
            .execute(HarnessRequest {
                harness: HarnessKind::FakeCodex,
                harness_role: None,
                step_id: "effects".into(),
                skill: None,
                skill_source: None,
                prompt: "test".into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(1),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution: HarnessExecution {
                    output: HarnessExecutionOutput::new(
                        None,
                        None,
                        None,
                        Some(transcript_path.clone()),
                    ),
                    ..HarnessExecution::default()
                },
            })
            .await
            .unwrap();

        assert_eq!(
            response.output,
            Some(HarnessOutput::Json(json!({"ok": true})))
        );
        assert_eq!(
            fs::read_to_string(cwd.join("ordered.txt")).unwrap(),
            "second"
        );
        assert_eq!(
            fs::read_to_string(transcript_path).unwrap(),
            "idle recovery\n{\"ok\":true}"
        );
    }

    #[tokio::test]
    async fn fake_adapter_streams_log_events_and_log_files() {
        let (_temp, cwd) = temp_utf8_dir();
        let fake = FakeHarnessAdapter::with_actions([(
            "plan".into(),
            vec![FakeAction::stream(
                vec!["first\n".into(), "second\n".into()],
                vec!["warn\n".into()],
                json!({"ok": true}),
            )],
        )]);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let stdout_path = cwd.join("plan.stdout");
        let stderr_path = cwd.join("plan.stderr");
        let transcript_path = cwd.join("transcript.log");

        let response = fake
            .execute(HarnessRequest {
                harness: HarnessKind::FakeCodex,
                harness_role: None,
                step_id: "plan".into(),
                skill: None,
                skill_source: None,
                prompt: "test".into(),
                image_attachments: Vec::new(),
                cwd: cwd.clone(),
                output_schema: json!({}),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::from_secs(1),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: HarnessOptions::default(),
                execution: HarnessExecution::new(
                    HarnessExecutionControl::new(CancellationToken::new(), 2),
                    HarnessExecutionOutput::new(
                        Some(tx),
                        Some(stdout_path.clone()),
                        Some(stderr_path.clone()),
                        Some(transcript_path.clone()),
                    ),
                    HarnessExecutionWorkspace::default(),
                ),
            })
            .await
            .unwrap();

        assert!(response.stdout.contains("first"));
        assert!(response.stdout.contains(r#"{"ok":true}"#));
        assert_eq!(fs::read_to_string(stdout_path).unwrap(), response.stdout);
        assert_eq!(fs::read_to_string(stderr_path).unwrap(), "warn\n");
        assert!(!transcript_path.exists());

        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        assert!(events.iter().any(|event| {
            matches!(event, HarnessStreamEvent::Stdout { chunk, .. } if chunk == "first\n")
        }));
        assert!(events.iter().any(|event| {
            matches!(event, HarnessStreamEvent::Stderr { chunk, .. } if chunk == "warn\n")
        }));
    }
}
