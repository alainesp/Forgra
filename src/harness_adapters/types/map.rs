use std::collections::BTreeMap;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use async_trait::async_trait;

use super::{HarnessRequest, HarnessResponse};
use crate::harness_adapters::routing::{
    AntigravityAdapter, ClaudeAdapter, CodexAdapter, CopilotAdapter, MuseAdapter, OpenCodeAdapter,
};
use crate::workflows::types::{HarnessKind, HarnessRole, PermissionPosture, StepMode};

#[async_trait]
pub trait HarnessAdapter: Send + Sync {
    async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse>;
}

#[derive(Default, Clone)]
pub struct HarnessAdapterMap {
    adapters: BTreeMap<HarnessKind, Arc<dyn HarnessAdapter>>,
}

impl HarnessAdapterMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn real() -> Self {
        let mut map = Self::new();
        map.insert(HarnessKind::Muse, Arc::new(MuseAdapter));
        map.insert(HarnessKind::Codex, Arc::new(CodexAdapter));
        map.insert(HarnessKind::Antigravity, Arc::new(AntigravityAdapter));
        map.insert(HarnessKind::Claude, Arc::new(ClaudeAdapter));
        map.insert(HarnessKind::OpenCode, Arc::new(OpenCodeAdapter));
        map.insert(HarnessKind::Copilot, Arc::new(CopilotAdapter));
        map
    }

    pub fn insert(&mut self, kind: HarnessKind, adapter: Arc<dyn HarnessAdapter>) {
        self.adapters.insert(kind.real_kind(), adapter);
    }

    pub async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
        let workspace = &request.execution.workspace;
        if request
            .harness_role
            .is_some_and(HarnessRole::read_only_role)
            || workspace.diagnostic
            || workspace.explanation
        {
            anyhow::ensure!(
                request.mode == StepMode::ReadOnly
                    && request.permission == PermissionPosture::ReadOnly
                    && request.codex_sandbox_mode() == super::CodexSandboxMode::ReadOnly
                    && request.options.approval_policy
                        != Some(crate::harness_adapters::ApprovalPolicy::FullAccess)
                    && request.options.opencode_agent.is_none(),
                "This request requires read-only execution without Full Access or a custom agent"
            );
        }
        let kind = request.harness;
        let adapter = self
            .adapters
            .get(&kind.real_kind())
            .ok_or_else(|| anyhow!("no adapter registered for {}", kind.display_name()))?;
        adapter.execute(request).await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use camino::Utf8PathBuf;
    use serde_json::json;

    use super::*;
    use crate::artifacts::StepUsageMetrics;
    use crate::harness_adapters::HarnessOutput;
    use crate::harness_adapters::{HarnessExecution, HarnessOptions};
    use crate::workflows::types::StepArtifactFormat;

    struct RecordingAdapter {
        label: &'static str,
        calls: Arc<Mutex<Vec<HarnessKind>>>,
    }

    #[async_trait]
    impl HarnessAdapter for RecordingAdapter {
        async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
            self.calls
                .lock()
                .expect("recording adapter calls lock")
                .push(request.harness);
            Ok(HarnessResponse {
                stdout: self.label.to_owned(),
                stderr: String::new(),
                final_prompt: None,
                output: Some(HarnessOutput::Json(json!({ "adapter": self.label }))),
                user_question: None,
                actual_invocation: None,
                usage: StepUsageMetrics::default(),
                request_usage: Vec::new(),
            })
        }
    }

    fn recording_adapter(
        label: &'static str,
    ) -> (Arc<Mutex<Vec<HarnessKind>>>, Arc<dyn HarnessAdapter>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        (calls.clone(), Arc::new(RecordingAdapter { label, calls }))
    }

    fn request(harness: HarnessKind) -> HarnessRequest {
        HarnessRequest {
            harness,
            harness_role: None,
            step_id: "step".to_owned(),
            skill: None,
            skill_source: None,
            prompt: "prompt".to_owned(),
            image_attachments: Vec::new(),
            cwd: Utf8PathBuf::from("."),
            output_schema: json!({ "type": "object" }),
            output_format: StepArtifactFormat::Json,
            timeout: Duration::from_secs(1),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution: HarnessExecution::default(),
        }
    }

    #[test]
    fn muse_policy_distinguishes_review_ask_and_writable_trust() {
        use crate::harness_adapters::ApprovalPolicy;
        use crate::muse_trust::{Action, Scope, resolve, update};
        let (_dir, root) = crate::test_support::temp_git_repo();
        let mut r = request(HarnessKind::Muse);
        r.cwd = root.clone();
        r.execution.workspace.catalog_root = Some(root.clone());
        r.options.approval_policy = Some(ApprovalPolicy::FullAccess);
        r.harness_role = Some(HarnessRole::ReviewLow);
        assert!(!resolve(&r, false).unwrap().shell);
        r.step_id = "review".into();
        assert!(
            resolve(&r, false)
                .unwrap_err()
                .to_string()
                .contains("grant unsandboxed-shell")
        );
        update(&root, Action::Grant, Some(Scope::UnsandboxedShell)).unwrap();
        let review = resolve(&r, false).unwrap();
        assert!(review.shell && !review.write && !review.trusted);
        assert_eq!(review.mode, "promptUnmatched");
        r.harness_role = Some(HarnessRole::WorkflowAsk);
        assert!(!resolve(&r, true).unwrap().shell);
        r.harness_role = Some(HarnessRole::WorkflowImplement);
        r.mode = StepMode::Mutating;
        r.permission = PermissionPosture::WorkspaceWrite;
        assert!(resolve(&r, true).is_err());
        update(&root, Action::Grant, Some(Scope::Chat)).unwrap();
        assert!(resolve(&r, true).is_err());
        update(&root, Action::Grant, Some(Scope::ChatFullAccess)).unwrap();
        assert_eq!(resolve(&r, true).unwrap().mode, "allowAll");
        assert!(!resolve(&r, true).unwrap().trusted);
        assert!(resolve(&r, false).is_err());
        update(&root, Action::Grant, Some(Scope::Workspace)).unwrap();
        r.options.approval_policy = None;
        assert!(resolve(&r, true).unwrap().trusted);
        assert_eq!(resolve(&r, false).unwrap().mode, "onRequest");
        update(&root, Action::Revoke, Some(Scope::Chat)).unwrap();
        assert!(resolve(&r, true).is_err());
        r.permission = PermissionPosture::ReadOnly;
        let restricted = resolve(&r, true).unwrap();
        assert!(!restricted.trusted && !restricted.shell && !restricted.write);
    }

    #[test]
    fn muse_interactive_plan_review_full_access_is_shell_only() {
        use crate::harness_adapters::{ApprovalPolicy, CodexSandboxMode};
        use crate::muse_trust::{Action, Scope, missing, resolve, update};
        for role in [HarnessRole::WorkflowPlan, HarnessRole::WorkflowReview] {
            let (_dir, root) = crate::test_support::temp_git_repo();
            let mut req = request(HarnessKind::Muse);
            req.cwd = root.clone();
            req.execution.workspace.catalog_root = Some(root.clone());
            req.step_id = "chat".into();
            req.harness_role = Some(role);
            req.options.approval_policy = Some(ApprovalPolicy::FullAccess);
            let err = resolve(&req, true).unwrap_err().to_string();
            assert!(err.contains("grant unsandboxed-shell"), "{err}");
            assert!(err.contains("grant chat-full-access"), "{err}");
            let consent = missing(&req, true).unwrap().unwrap();
            let question = consent.question();
            assert!(
                question.question.contains("unsandboxed-shell"),
                "{}",
                question.question
            );
            assert!(question.question.contains("chat-full-access"));
            assert!(question.question.contains("Direct writes are disabled"));
            assert!(!question.question.contains("Review disables"));
            consent.grant(&req).unwrap();
            let grants = update(&root, Action::Inspect, None).unwrap();
            assert!(grants.enabled(Scope::UnsandboxedShell));
            assert!(grants.enabled(Scope::ChatFullAccess));
            assert!(!grants.enabled(Scope::Chat));
            let policy = resolve(&req, true).unwrap();
            assert!(policy.shell && !policy.write && !policy.trusted);
            assert_eq!(policy.mode, "allowAll");
            let audit = policy.audit();
            assert_eq!(audit.requested, ApprovalPolicy::FullAccess);
            assert_eq!(audit.effective, ApprovalPolicy::FullAccess);
            assert_eq!(audit.provider_setting, "allowAll");
            assert_eq!(audit.sandbox, CodexSandboxMode::ReadOnly);
            assert_eq!(
                audit.reason.as_deref(),
                Some(crate::muse_trust::SHELL_WARNING)
            );
            // Workflow Plan and Review keep their existing restrictions.
            let mut workflow = req.clone();
            workflow.step_id = "review".into();
            workflow.harness_role = Some(HarnessRole::WorkflowReview);
            let policy = resolve(&workflow, false).unwrap();
            assert!(policy.shell && !policy.write);
            assert_eq!(policy.mode, "promptUnmatched");
            assert_eq!(policy.audit().effective, ApprovalPolicy::Auto);
            workflow.harness_role = Some(HarnessRole::WorkflowPlan);
            workflow.step_id = "plan".into();
            let policy = resolve(&workflow, false).unwrap();
            assert!(!policy.shell && !policy.write);
            // Ask never enables the shell through this path.
            let mut ask = req.clone();
            ask.harness_role = Some(HarnessRole::WorkflowAsk);
            let policy = resolve(&ask, true).unwrap();
            assert!(!policy.shell && policy.mode == "promptUnmatched");
            // Plan with Auto needs no grants.
            update(&root, Action::Revoke, Some(Scope::ChatFullAccess)).unwrap();
            update(&root, Action::Revoke, Some(Scope::UnsandboxedShell)).unwrap();
            let mut plan_auto = req.clone();
            plan_auto.harness_role = Some(HarnessRole::WorkflowPlan);
            plan_auto.options.approval_policy = Some(ApprovalPolicy::Auto);
            let policy = resolve(&plan_auto, true).unwrap();
            assert!(!policy.shell && !policy.write);
            assert_eq!(policy.mode, "promptUnmatched");
            assert!(missing(&plan_auto, true).unwrap().is_none());
            // Review with Auto requires only the shell grant.
            let mut review_auto = req.clone();
            review_auto.harness_role = Some(HarnessRole::WorkflowReview);
            review_auto.options.approval_policy = Some(ApprovalPolicy::Auto);
            let err = resolve(&review_auto, true).unwrap_err().to_string();
            assert!(err.contains("grant unsandboxed-shell"), "{err}");
            assert!(!err.contains("grant chat"), "{err}");
            update(&root, Action::Grant, Some(Scope::UnsandboxedShell)).unwrap();
            let policy = resolve(&review_auto, true).unwrap();
            assert!(policy.shell && !policy.write);
            assert_eq!(policy.mode, "promptUnmatched");
            assert_eq!(policy.audit().effective, ApprovalPolicy::Auto);
        }
        // Outside Git, Full Access is retained with the shell unavailable.
        let (_dir, outside) = crate::test_support::temp_utf8_dir();
        for role in [HarnessRole::WorkflowPlan, HarnessRole::WorkflowReview] {
            let mut req = request(HarnessKind::Muse);
            req.cwd = outside.clone();
            req.execution.workspace.catalog_root = Some(outside.clone());
            req.step_id = "chat".into();
            req.harness_role = Some(role);
            req.options.approval_policy = Some(ApprovalPolicy::FullAccess);
            let policy = resolve(&req, true).unwrap();
            assert!(!policy.shell && !policy.write && !policy.trusted);
            assert_eq!(policy.mode, "allowAll");
            let audit = policy.audit();
            assert_eq!(audit.effective, ApprovalPolicy::FullAccess);
            assert_eq!(audit.provider_setting, "allowAll");
            assert_eq!(audit.sandbox, CodexSandboxMode::ReadOnly);
            assert_eq!(audit.reason, None);
            assert!(missing(&req, true).unwrap().is_none());
        }
    }

    #[tokio::test]
    async fn muse_live_interview_submits_all_answers_together() {
        use crate::harness_adapters::{
            HarnessExecutionControl, HarnessLiveAnswer, HarnessStreamEvent,
        };
        let (_dir, root) = crate::test_support::temp_git_repo();
        let mut req = request(HarnessKind::Muse);
        req.cwd = root;
        req.timeout = Duration::from_secs(10);
        let (events, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (answers, incoming) = std::sync::mpsc::channel();
        req.execution.output.event_sender = Some(events);
        req.execution.control.live_answer_receiver =
            Some(HarnessExecutionControl::live_answer_receiver(incoming));
        let worker =
            tokio::spawn(
                async move { crate::muse::execute(&req, "Interview test", false, None).await },
            );
        let mut questions = 0;
        while let Some(event) = rx.recv().await {
            let HarnessStreamEvent::UserQuestion { batch, .. } = event else {
                continue;
            };
            assert!(batch.first.explain.is_some());
            let token = crate::acp::question_request_token(&batch.first.question).unwrap();
            let multi = batch.first.kind.is_multi_select();
            assert_eq!(multi, questions == 1);
            let answer = if multi {
                json!({"acpRequest":token,"index":3,"indices":[2,1],"notes":"extra"})
            } else {
                json!({"acpRequest":token,"index":1})
            };
            answers
                .send(HarnessLiveAnswer {
                    selected_index: 0,
                    selected_indices: vec![],
                    answer,
                    notes: None,
                })
                .unwrap();
            questions += 1;
        }
        assert_eq!(worker.await.unwrap().unwrap().text, "Interview complete");
        assert_eq!(questions, 2);
    }

    #[tokio::test]
    async fn muse_completed_attempt_replays_usage_and_never_resubmits() {
        use crate::harness_adapters::HarnessStreamEvent;
        use crate::muse::{Recovery, execute};
        let (_dir, root) = crate::test_support::temp_git_repo();
        for marker in ["review-test", "report-usage"] {
            std::fs::write(root.join(marker), "").unwrap();
        }
        let mut req = request(HarnessKind::Muse);
        use crate::muse_trust::{Action, Scope, update};
        update(&root, Action::Grant, Some(Scope::UnsandboxedShell)).unwrap();
        req.cwd = root.clone();
        req.execution.workspace.catalog_root = Some(root.clone());
        req.step_id = "review".into();
        req.harness_role = Some(HarnessRole::WorkflowReview);
        req.timeout = Duration::from_secs(10);
        let path = root.join("recovery.json");
        req.execution.workspace.muse_recovery = Some(Recovery {
            path: path.clone(),
            fresh: false,
        });
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        req.execution.output.event_sender = Some(tx);
        let first = execute(&req, "Review", false, None).await.unwrap();
        assert_eq!(first.actual.effort.as_deref(), Some("low"));
        assert_eq!(first.actual.model.as_deref(), Some("muse-ember-1.1"));
        assert_eq!(first.usage.tool_calls, 1);
        assert_eq!(first.records[0].context_used_tokens, Some(27));
        let events = std::iter::from_fn(|| rx.try_recv().ok()).collect::<Vec<_>>();
        assert!(
            events
                .iter()
                .any(|e| matches!(e,HarnessStreamEvent::Usage{usage,..} if usage.tokens_read==30))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, HarnessStreamEvent::SemanticTranscript { .. }))
        );
        let replay = execute(&req, "Review", false, None).await.unwrap();
        assert_eq!(first.text, replay.text);
        assert_eq!(first.records, replay.records);
        assert_eq!(first.actual, replay.actual);
        let count = || {
            std::fs::read_to_string(root.join("requests.jsonl"))
                .unwrap()
                .lines()
                .count()
        };
        assert_eq!(count(), 1);
        let mut uncertain: serde_json::Value = crate::artifacts::read_json(&path).unwrap();
        let parent = root.join("parent.json");
        let child = root.join("child.json");
        let mut source = uncertain.clone();
        source["owner"] = json!(parent);
        source["invocation"] = json!("chat");
        source["target"] = json!(root);
        source["model"] = json!("muse-ember-1.1");
        crate::artifacts::write_json(&parent, &source).unwrap();
        assert!(Recovery::clears_model(&parent, None, Some(&root)).unwrap());
        assert!(!Recovery::clears_model(&parent, Some("muse-ember-1.1"), Some(&root)).unwrap());
        assert!(
            crate::muse::fork(&parent, &child, &root, "foreign")
                .await
                .is_err()
        );
        crate::muse::fork(&parent, &child, &root, "chat")
            .await
            .unwrap();
        assert_eq!(Recovery::thread(&child).unwrap(), "child");
        assert_eq!(Recovery::thread(&parent).unwrap(), "chat");
        uncertain["complete"] = json!(false);
        uncertain["result"] = serde_json::Value::Null;
        crate::artifacts::write_json(&path, &uncertain).unwrap();
        assert!(execute(&req, "Review", false, None).await.is_err());
        assert_eq!(count(), 1);
        req.execution
            .workspace
            .muse_recovery
            .as_mut()
            .unwrap()
            .fresh = true;
        execute(&req, "Review", false, None).await.unwrap();
        assert_eq!(count(), 2);
    }

    #[test]
    fn muse_consent_workflow_rechecks_every_mapping_and_merges_chat_grants() {
        use crate::muse_trust::{Action, Scope, missing, update};
        let (_dir, root) = crate::test_support::temp_git_repo();
        let mut req = request(HarnessKind::Muse);
        req.cwd = root.clone();
        req.execution.workspace.catalog_root = Some(root.clone());
        req.harness_role = Some(HarnessRole::WorkflowImplement);
        req.mode = StepMode::Mutating;
        req.permission = PermissionPosture::WorkspaceWrite;
        req.options.approval_policy = Some(crate::harness_adapters::ApprovalPolicy::FullAccess);
        let configure = |role: &str| {
            crate::artifacts::write_json(
                crate::harness_config::config_path(&root),
                &json!({"roles":{"implement_medium":"main",(role):"secondary"},
                "harness_profiles":{
                    "main":{"harness":"muse","approval_policy":"full_access"},
                    "secondary":{"harness":"muse","approval_policy":"full_access"}
                }}),
            )
            .unwrap()
        };
        configure("implement_low");
        let workflow = || missing(&req, false).unwrap().unwrap();
        let stale = workflow();
        let q = stale.question();
        assert!(q.question.contains("secondary") && q.question.contains("implement_low"));
        assert!(serde_json::to_string(&q).is_err());
        configure("implement_high");
        assert!(stale.grant(&req).is_err());
        let first = workflow();
        let second = workflow();
        let chat = missing(&req, true).unwrap().unwrap();
        first.grant(&req).unwrap();
        assert!(missing(&req, true).unwrap().is_some());
        chat.grant(&req).unwrap();
        second.grant(&req).unwrap();
        assert!(missing(&req, false).unwrap().is_none());
        let record = update(&root, Action::Inspect, None).unwrap();
        assert!(record.enabled(Scope::ChatFullAccess));
        assert!(!record.enabled(Scope::Chat) && !record.enabled(Scope::Workspace));
        req.options.effort = Some("high".into());
        assert!(missing(&req, false).is_err());
    }

    #[test]
    fn muse_consent_failed_writes_and_invalid_records_fail_closed() {
        use crate::muse_trust::{Action, Scope, missing, update};
        let (_dir, root) = crate::test_support::temp_git_repo();
        let mut req = request(HarnessKind::Muse);
        req.cwd = root.clone();
        req.execution.workspace.catalog_root = Some(root.clone());
        req.harness_role = Some(HarnessRole::WorkflowImplement);
        req.mode = StepMode::Mutating;
        req.permission = PermissionPosture::WorkspaceWrite;
        let path = crate::trust_store::trust_path(&root, HarnessKind::Muse).unwrap();
        update(&root, Action::Grant, Some(Scope::ChatFullAccess)).unwrap();
        let previous = std::fs::read(&path).unwrap();
        let prepare = || missing(&req, true).unwrap().unwrap();
        {
            let _guard = crate::trust_store::lock_trust(&path, "Muse").unwrap();
            assert!(prepare().grant(&req).is_err());
        }
        {
            let _guard =
                crate::artifacts::set_before_persist_fault_hook(|_| anyhow::bail!("injected"));
            assert!(prepare().grant(&req).is_err());
        }
        assert_eq!(std::fs::read(&path).unwrap(), previous);
        prepare().grant(&req).unwrap();
        assert!(missing(&req, true).unwrap().is_none());
        update(&root, Action::Revoke, Some(Scope::Chat)).unwrap();
        let pending = prepare();
        for (field, value) in [("version", json!(2)), ("root", json!("foreign"))] {
            let mut data: serde_json::Value = serde_json::from_slice(&previous).unwrap();
            data[field] = value;
            crate::artifacts::write_json(&path, &data).unwrap();
            assert!(missing(&req, true).is_err());
        }
        std::fs::write(&path, "invalid").unwrap();
        assert!(pending.grant(&req).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "invalid");
    }

    #[test]
    fn muse_full_access_is_bound_to_the_selected_workflow_profile() {
        use crate::harness_adapters::ApprovalPolicy;
        use crate::muse_trust::{Action, Scope, resolve, update};
        let (_dir, root) = crate::test_support::temp_git_repo();
        let mut req = request(HarnessKind::Muse);
        req.cwd = root.clone();
        req.execution.workspace.catalog_root = Some(root.clone());
        req.harness_role = Some(HarnessRole::ImplementLow);
        req.mode = StepMode::Mutating;
        req.permission = PermissionPosture::WorkspaceWrite;
        req.options.approval_policy = Some(ApprovalPolicy::FullAccess);
        let configure = |role: &str, model: &str| {
            crate::artifacts::write_json(
                crate::harness_config::config_path(&root),
                &json!({
                    "roles": { (role): "trusted" },
                    "harness_profiles": {
                        "trusted": {"harness":"muse", "model":model, "approval_policy":"full_access"}
                    }
                }),
            ).unwrap();
        };
        configure("implement_low", "muse-ember-1.1");
        assert!(resolve(&req, false).is_err());
        update(&root, Action::Grant, Some(Scope::WorkflowFullAccess)).unwrap();
        assert!(resolve(&req, false).is_err());
        req.options.model = Some("muse-ember-1.1".into());
        req.options.effort = Some("high".into());
        assert!(resolve(&req, false).is_err());
        req.options.effort = None;
        let scope = Some(Scope::UnsandboxedShell);
        assert!(resolve(&req, false).is_err());
        update(&root, Action::Grant, scope).unwrap();
        let policy = resolve(&req, false).unwrap();
        assert_eq!(policy.mode, "allowAll");
        assert!(policy.unsandboxed && !policy.trusted);
        assert!(resolve(&req, true).is_err());
        update(&root, Action::Grant, Some(Scope::ChatFullAccess)).unwrap();
        assert!(resolve(&req, true).unwrap().unsandboxed);
        update(&root, Action::Revoke, scope).unwrap();
        assert!(resolve(&req, true).is_err() && resolve(&req, false).is_err());
        let mut restricted = req.clone();
        restricted.mode = StepMode::ReadOnly;
        let restricted = resolve(&restricted, false).unwrap();
        assert!(restricted.unsandboxed && !restricted.shell && !restricted.write);
        update(&root, Action::Grant, scope).unwrap();
        assert_eq!(resolve(&req, false).unwrap(), policy);
        update(&root, Action::Revoke, Some(Scope::WorkflowFullAccess)).unwrap();
        assert!(resolve(&req, false).is_err());
        update(&root, Action::Grant, Some(Scope::WorkflowFullAccess)).unwrap();
        assert_eq!(resolve(&req, false).unwrap(), policy);
        configure("implement_low", "muse-spark-1.1");
        assert!(resolve(&req, false).is_err());
        req.options.model = Some("muse-spark-1.1".into());
        assert!(resolve(&req, false).is_err());
        update(&root, Action::Grant, Some(Scope::WorkflowFullAccess)).unwrap();
        assert_eq!(resolve(&req, false).unwrap(), policy);
        configure("implement_high", "muse-spark-1.1");
        req.harness_role = Some(HarnessRole::ImplementHigh);
        assert!(resolve(&req, false).is_err());
        update(&root, Action::Grant, Some(Scope::WorkflowFullAccess)).unwrap();
        assert!(resolve(&req, false).is_ok());
    }

    #[tokio::test]
    async fn explain_rejects_elevated_requests_before_dispatch() {
        for &kind in HarnessKind::REAL_HARNESSES {
            let mut map = HarnessAdapterMap::new();
            let (calls, adapter) = recording_adapter("explain");
            map.insert(kind, adapter);
            let req = request(kind);
            for role in [HarnessRole::Explain, HarnessRole::Classification] {
                let mut req = req.clone();
                req.harness_role = Some(role);
                req.options.approval_policy =
                    Some(crate::harness_adapters::ApprovalPolicy::FullAccess);
                assert!(map.execute(req.clone()).await.is_err());
                req.options.approval_policy = None;
                req.options.opencode_agent = Some("custom".into());
                assert!(map.execute(req.clone()).await.is_err());
                req.options.opencode_agent = None;
                req.permission = PermissionPosture::WorkspaceWrite;
                assert!(map.execute(req).await.is_err());
            }
            assert!(calls.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn real_registration_preserves_original_fake_harness_request() {
        for (real, fake) in [
            (HarnessKind::Codex, HarnessKind::FakeCodex),
            (HarnessKind::Muse, HarnessKind::FakeMuse),
            (HarnessKind::Antigravity, HarnessKind::FakeAntigravity),
            (HarnessKind::Copilot, HarnessKind::FakeCopilot),
        ] {
            let mut map = HarnessAdapterMap::new();
            let (calls, adapter) = recording_adapter("real");
            map.insert(real, adapter);

            let response = map.execute(request(fake)).await.unwrap();

            assert_eq!(response.stdout, "real", "{fake:?}");
            assert_eq!(
                *calls.lock().expect("recording adapter calls lock"),
                vec![fake]
            );
        }
    }

    #[tokio::test]
    async fn fake_registration_canonicalizes_to_real_slot() {
        let mut map = HarnessAdapterMap::new();
        let (calls, adapter) = recording_adapter("fake");
        map.insert(HarnessKind::FakeAntigravity, adapter);

        let response = map
            .execute(request(HarnessKind::Antigravity))
            .await
            .unwrap();

        assert_eq!(response.stdout, "fake");
        assert_eq!(
            *calls.lock().expect("recording adapter calls lock"),
            vec![HarnessKind::Antigravity]
        );
    }

    #[tokio::test]
    async fn duplicate_canonical_registrations_are_last_write_wins() {
        let mut map = HarnessAdapterMap::new();
        let (first_calls, first_adapter) = recording_adapter("first");
        let (second_calls, second_adapter) = recording_adapter("second");
        map.insert(HarnessKind::Codex, first_adapter);
        map.insert(HarnessKind::FakeCodex, second_adapter);

        let response = map.execute(request(HarnessKind::Codex)).await.unwrap();

        assert_eq!(response.stdout, "second");
        assert!(
            first_calls
                .lock()
                .expect("first adapter calls lock")
                .is_empty()
        );
        assert_eq!(
            *second_calls.lock().expect("second adapter calls lock"),
            vec![HarnessKind::Codex]
        );
    }
}
