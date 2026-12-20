use std::collections::BTreeMap;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use async_trait::async_trait;

use super::{HarnessRequest, HarnessResponse};
use crate::harness_adapters::routing::{AntigravityAdapter, CodexAdapter, OpenCodeAdapter};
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
        map.insert(HarnessKind::Codex, Arc::new(CodexAdapter));
        map.insert(HarnessKind::Antigravity, Arc::new(AntigravityAdapter));
        map.insert(HarnessKind::OpenCode, Arc::new(OpenCodeAdapter));
        map
    }

    pub fn insert(&mut self, kind: HarnessKind, adapter: Arc<dyn HarnessAdapter>) {
        self.adapters.insert(kind.real_kind(), adapter);
    }

    pub async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
        let workspace = &request.execution.workspace;
        if request.harness_role == Some(HarnessRole::Explain)
            || workspace.diagnostic
            || workspace.explanation
        {
            anyhow::ensure!(
                request.mode == StepMode::ReadOnly
                    && request.permission == PermissionPosture::ReadOnly
                    && request.codex_sandbox_mode() == super::CodexSandboxMode::ReadOnly
                    && request.options.opencode_agent.is_none(),
                "Explain requires read-only execution without Full Access or a custom agent"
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

    #[tokio::test]
    async fn explain_rejects_elevated_requests_before_dispatch() {
        for &kind in HarnessKind::REAL_HARNESSES {
            let mut map = HarnessAdapterMap::new();
            let (calls, adapter) = recording_adapter("explain");
            map.insert(kind, adapter);
            let mut req = request(kind);
            req.harness_role = Some(HarnessRole::Explain);
            req.options.approval_policy = Some(crate::harness_adapters::ApprovalPolicy::FullAccess);
            assert!(map.execute(req.clone()).await.is_err());
            req.options.approval_policy = None;
            req.options.opencode_agent = Some("custom".into());
            assert!(map.execute(req.clone()).await.is_err());
            req.options.opencode_agent = None;
            req.permission = PermissionPosture::WorkspaceWrite;
            assert!(map.execute(req).await.is_err());
            assert!(calls.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn real_registration_preserves_original_fake_harness_request() {
        for (real, fake) in [
            (HarnessKind::Codex, HarnessKind::FakeCodex),
            (HarnessKind::Antigravity, HarnessKind::FakeAntigravity),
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
