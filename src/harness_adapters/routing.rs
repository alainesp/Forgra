use super::deps::*;
use super::*;

#[derive(Debug, Clone, Copy)]
pub struct CodexAdapter;

#[async_trait]
impl HarnessAdapter for CodexAdapter {
    fn supports_mid_turn_messages(&self) -> bool {
        true
    }

    async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
        run_codex_app_server(request).await
    }
}

#[derive(Debug, Clone, Copy)]
pub struct AntigravityAdapter;

#[async_trait]
impl HarnessAdapter for AntigravityAdapter {
    fn supports_mid_turn_messages(&self) -> bool {
        true
    }

    async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
        acp_workflow::execute(request).await
    }
}
