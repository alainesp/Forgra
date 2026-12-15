use super::deps::*;
use super::*;

#[derive(Debug, Clone, Copy)]
pub struct CodexAdapter;

#[async_trait]
impl HarnessAdapter for CodexAdapter {
    async fn reopen(&self, request: &HarnessRequest) -> Result<PreparedSession> {
        codex_app::reopen(request).await
    }

    async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
        run_codex_app_server(request).await
    }
}

#[derive(Debug, Clone, Copy)]
pub struct AntigravityAdapter;

#[async_trait]
impl HarnessAdapter for AntigravityAdapter {
    async fn reopen(&self, request: &HarnessRequest) -> Result<PreparedSession> {
        acp_workflow::reopen(request).await
    }

    async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
        acp_workflow::execute(request).await
    }
}
