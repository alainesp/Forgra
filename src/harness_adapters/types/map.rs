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
        } else if workspace.explanation {
            if request.mode == StepMode::Mutating
                || request.permission != PermissionPosture::ReadOnly
            {
                anyhow::ensure!(
                    request.harness_role == Some(HarnessRole::Explain)
                        && request.mode == StepMode::Mutating
                        && request.permission == PermissionPosture::WorkspaceWrite
                        && workspace.verified_implementation
                        && workspace.workspace_writable_root.is_some()
                        && !workspace.extra_writable_roots.is_empty(),
                    "Writable explanation requires a verified isolated workspace"
                );
            } else {
                anyhow::ensure!(
                    request.codex_sandbox_mode() == super::CodexSandboxMode::ReadOnly
                        && request.options.approval_policy
                            != Some(crate::harness_adapters::ApprovalPolicy::FullAccess)
                        && request.options.opencode_agent.is_none(),
                    "Read-only explanation cannot request Full Access or a custom agent"
                );
            }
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
    fn muse_policy_distinguishes_review_ask_and_writable_roles() {
        use crate::harness_adapters::{ApprovalPolicy, EffectiveApproval};
        use crate::muse::Policy;
        let (_dir, root) = crate::test_support::temp_git_repo();
        let mut r = request(HarnessKind::Muse);
        r.cwd = root.clone();
        r.execution.workspace.catalog_root = Some(root.clone());
        r.options.approval_policy = Some(ApprovalPolicy::FullAccess);
        r.harness_role = Some(HarnessRole::ReviewLow);
        assert!(!Policy::resolve(&r, false).unwrap().shell);
        r.step_id = "review".into();
        let review = Policy::resolve(&r, false).unwrap();
        assert!(review.shell && !review.write && !review.trusted);
        assert_eq!(review.mode, "promptUnmatched");
        r.harness_role = Some(HarnessRole::WorkflowAsk);
        assert!(!Policy::resolve(&r, true).unwrap().shell);
        r.harness_role = Some(HarnessRole::WorkflowImplement);
        r.mode = StepMode::Mutating;
        r.permission = PermissionPosture::WorkspaceWrite;
        let chat_full = Policy::resolve(&r, true).unwrap();
        assert_eq!(chat_full.mode, "allowAll");
        assert!(chat_full.trusted && chat_full.write && chat_full.shell);
        r.execution.workspace.verified_implementation = true;
        r.options.approval_policy = None;
        assert!(Policy::resolve(&r, true).unwrap().trusted);
        assert_eq!(Policy::resolve(&r, false).unwrap().mode, "onRequest");
        r.options.approval_policy = Some(ApprovalPolicy::Auto);
        let auto = Policy::resolve(&r, false).unwrap();
        assert_eq!(auto.mode, "onRequest");
        assert_eq!(auto.audit().effective, EffectiveApproval::ProviderAuto);
        r.execution.workspace.verified_implementation = false;
        let ineligible = Policy::resolve(&r, false).unwrap();
        assert_eq!(ineligible.mode, "promptUnmatched");
        assert_eq!(ineligible.audit().effective, EffectiveApproval::LocalAuto);
        r.permission = PermissionPosture::ReadOnly;
        let restricted = Policy::resolve(&r, true).unwrap();
        assert!(!restricted.trusted && !restricted.shell && !restricted.write);
    }

    #[test]
    fn muse_interactive_plan_review_full_access_is_shell_only_and_works_outside_git() {
        use crate::harness_adapters::{ApprovalPolicy, CodexSandboxMode, EffectiveApproval};
        use crate::muse::Policy;
        for role in [HarnessRole::WorkflowPlan, HarnessRole::WorkflowReview] {
            let (_dir, root) = crate::test_support::temp_git_repo();
            let mut req = request(HarnessKind::Muse);
            req.cwd = root.clone();
            req.execution.workspace.catalog_root = Some(root.clone());
            req.step_id = "chat".into();
            req.harness_role = Some(role);
            req.options.approval_policy = Some(ApprovalPolicy::FullAccess);
            let policy = Policy::resolve(&req, true).unwrap();
            assert!(policy.shell && !policy.write && !policy.trusted);
            assert_eq!(policy.mode, "allowAll");
            let audit = policy.audit();
            assert_eq!(audit.requested, ApprovalPolicy::FullAccess);
            assert_eq!(audit.effective, EffectiveApproval::FullAccess);
            assert_eq!(audit.provider_setting, "allowAll");
            assert_eq!(audit.sandbox, CodexSandboxMode::ReadOnly);
            assert_eq!(audit.reason.as_deref(), Some(crate::muse::SHELL_WARNING));
            // Workflow Plan and Review keep their existing restrictions.
            let mut workflow = req.clone();
            workflow.step_id = "review".into();
            workflow.harness_role = Some(HarnessRole::WorkflowReview);
            let policy = Policy::resolve(&workflow, false).unwrap();
            assert!(policy.shell && !policy.write);
            assert_eq!(policy.mode, "promptUnmatched");
            assert_eq!(policy.audit().effective, EffectiveApproval::LocalAuto);
            workflow.harness_role = Some(HarnessRole::WorkflowPlan);
            workflow.step_id = "plan".into();
            let policy = Policy::resolve(&workflow, false).unwrap();
            assert!(!policy.shell && !policy.write);
            // Ask never enables the shell through this path.
            let mut ask = req.clone();
            ask.harness_role = Some(HarnessRole::WorkflowAsk);
            let policy = Policy::resolve(&ask, true).unwrap();
            assert!(!policy.shell && policy.mode == "promptUnmatched");
            // Plan with Auto keeps shell disabled.
            let mut plan_auto = req.clone();
            plan_auto.harness_role = Some(HarnessRole::WorkflowPlan);
            plan_auto.options.approval_policy = Some(ApprovalPolicy::Auto);
            let policy = Policy::resolve(&plan_auto, true).unwrap();
            assert!(!policy.shell && !policy.write);
            assert_eq!(policy.mode, "promptUnmatched");
            // Review with Auto enables shell with local approval.
            let mut review_auto = req.clone();
            review_auto.harness_role = Some(HarnessRole::WorkflowReview);
            review_auto.options.approval_policy = Some(ApprovalPolicy::Auto);
            let policy = Policy::resolve(&review_auto, true).unwrap();
            assert!(policy.shell && !policy.write);
            assert_eq!(policy.mode, "promptUnmatched");
            assert_eq!(policy.audit().effective, EffectiveApproval::LocalAuto);
        }
        // Outside Git, interactive chats honor their configured policy including shell and writable chats.
        let (_dir, outside) = crate::test_support::temp_utf8_dir();
        for role in [HarnessRole::WorkflowPlan, HarnessRole::WorkflowReview] {
            let mut req = request(HarnessKind::Muse);
            req.cwd = outside.clone();
            req.execution.workspace.catalog_root = Some(outside.clone());
            req.step_id = "chat".into();
            req.harness_role = Some(role);
            req.options.approval_policy = Some(ApprovalPolicy::FullAccess);
            let policy = Policy::resolve(&req, true).unwrap();
            assert!(policy.shell && !policy.write && !policy.trusted);
            assert_eq!(policy.mode, "allowAll");
            let audit = policy.audit();
            assert_eq!(audit.effective, EffectiveApproval::FullAccess);
            assert_eq!(audit.provider_setting, "allowAll");
            assert_eq!(audit.sandbox, CodexSandboxMode::ReadOnly);
        }
        let mut writable_outside = request(HarnessKind::Muse);
        writable_outside.cwd = outside.clone();
        writable_outside.execution.workspace.catalog_root = Some(outside);
        writable_outside.step_id = "chat".into();
        writable_outside.harness_role = Some(HarnessRole::WorkflowImplement);
        writable_outside.mode = StepMode::Mutating;
        writable_outside.permission = PermissionPosture::WorkspaceWrite;
        writable_outside.options.approval_policy = Some(ApprovalPolicy::FullAccess);
        let policy = Policy::resolve(&writable_outside, true).unwrap();
        assert!(policy.write && policy.shell && policy.trusted);
        assert_eq!(policy.mode, "allowAll");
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
    async fn explain_rejects_elevated_requests_before_dispatch() {
        for &kind in HarnessKind::REAL_HARNESSES {
            let mut map = HarnessAdapterMap::new();
            let (calls, adapter) = recording_adapter("explain");
            map.insert(kind, adapter);
            let req = request(kind);
            // Classification and Labeling remain strictly read-only.
            for role in [HarnessRole::Classification, HarnessRole::Labeling] {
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
            // Diagnostic (Task Why / Queue Fix) with Explain stays strictly read-only.
            {
                let mut diag = req.clone();
                diag.harness_role = Some(HarnessRole::Explain);
                diag.execution.workspace.diagnostic = true;
                diag.options.approval_policy =
                    Some(crate::harness_adapters::ApprovalPolicy::FullAccess);
                assert!(map.execute(diag.clone()).await.is_err());
                diag.options.approval_policy = None;
                diag.options.opencode_agent = Some("custom".into());
                assert!(map.execute(diag.clone()).await.is_err());
                diag.options.opencode_agent = None;
                diag.permission = PermissionPosture::WorkspaceWrite;
                assert!(map.execute(diag).await.is_err());
            }
            // Read-only explanation still rejects Full Access, elevated Codex sandbox, or custom agent.
            {
                let mut ro_expl = req.clone();
                ro_expl.harness_role = Some(HarnessRole::Explain);
                ro_expl.execution.workspace.explanation = true;
                ro_expl.options.approval_policy =
                    Some(crate::harness_adapters::ApprovalPolicy::FullAccess);
                assert!(map.execute(ro_expl.clone()).await.is_err());
                ro_expl.options.approval_policy = None;
                ro_expl.options.codex_sandbox =
                    Some(crate::harness_adapters::CodexSandboxMode::WorkspaceWrite);
                assert!(map.execute(ro_expl.clone()).await.is_err());
                ro_expl.options.codex_sandbox = None;
                ro_expl.options.opencode_agent = Some("custom".into());
                assert!(map.execute(ro_expl).await.is_err());
            }
            // Writable explanation without full isolated-workspace proof is rejected.
            {
                let mut unverified = req.clone();
                unverified.harness_role = Some(HarnessRole::Explain);
                unverified.mode = StepMode::Mutating;
                unverified.permission = PermissionPosture::WorkspaceWrite;
                unverified.execution.workspace.explanation = true;
                assert!(map.execute(unverified.clone()).await.is_err());
                unverified.execution.workspace.verified_implementation = true;
                assert!(map.execute(unverified.clone()).await.is_err());
                unverified.execution.workspace.workspace_writable_root =
                    Some(Utf8PathBuf::from("."));
                assert!(map.execute(unverified.clone()).await.is_err());
            }
            assert!(calls.lock().unwrap().is_empty());

            // Verified isolated disposable-workspace explanation is permitted.
            let mut verified = req.clone();
            verified.harness_role = Some(HarnessRole::Explain);
            verified.mode = StepMode::Mutating;
            verified.permission = PermissionPosture::WorkspaceWrite;
            verified.options.approval_policy =
                Some(crate::harness_adapters::ApprovalPolicy::FullAccess);
            verified.execution.workspace.explanation = true;
            verified.execution.workspace.verified_implementation = true;
            verified.execution.workspace.workspace_writable_root = Some(Utf8PathBuf::from("."));
            verified.execution.workspace.extra_writable_roots = vec![Utf8PathBuf::from("images")];
            assert!(map.execute(verified).await.is_ok());
            assert_eq!(calls.lock().unwrap().len(), 1);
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
