use super::deps::*;
use super::*;

#[derive(Debug, Clone, Copy)]
pub struct CodexAdapter;

#[async_trait]
impl HarnessAdapter for CodexAdapter {
    async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
        run_codex_app_server(request).await
    }
}

#[derive(Debug, Clone, Copy)]
pub struct AntigravityAdapter;

#[async_trait]
impl HarnessAdapter for AntigravityAdapter {
    async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
        acp_workflow::execute(request).await
    }
}

#[derive(Debug, Clone, Copy)]
pub struct OpenCodeAdapter;

#[async_trait]
impl HarnessAdapter for OpenCodeAdapter {
    async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
        acp_workflow::execute(request).await
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CopilotAdapter;

#[async_trait]
impl HarnessAdapter for CopilotAdapter {
    async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
        acp_workflow::execute(request).await
    }
}

#[derive(Debug, Clone, Copy)]
pub struct MuseAdapter;

#[async_trait]
impl HarnessAdapter for MuseAdapter {
    async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
        muse_workflow::execute(request).await
    }
}
#[derive(Debug, Clone, Copy)]
pub struct ClaudeAdapter;

#[async_trait]
impl HarnessAdapter for ClaudeAdapter {
    async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
        acp_workflow::execute(request).await
    }
}
