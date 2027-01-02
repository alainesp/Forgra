//! OpenCode lifecycle RPCs. No prompts, MCP servers or additional grants.
use super::*;

pub(crate) async fn compatible(
    root: &Utf8Path,
    temp_context: &crate::repo_temp::ProbeTempContext,
) -> Result<bool> {
    let mut c = Connection::spawn_discovery(root, Provider::OpenCode, temp_context)?;
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        c.call(
            "initialize",
            json!({"protocolVersion":1,"clientCapabilities":{}}),
        ),
    )
    .await;
    shutdown_discovery(&mut c).await;
    Ok(result??["protocolVersion"] == 1)
}
async fn connect(root: &Utf8Path) -> Result<(Connection, Value)> {
    let temp_context = crate::repo_temp::ProbeTempContext::owning(root);
    let mut c = Connection::spawn_discovery(root, Provider::OpenCode, &temp_context)?;
    let init = c
        .call(
            "initialize",
            json!({"protocolVersion":1,"clientCapabilities":{}}),
        )
        .await?;
    ensure!(init["protocolVersion"] == 1, "OpenCode requires ACP v1");
    Ok((c, init["agentCapabilities"].clone()))
}
fn scoped(root: &Utf8Path, id: &str) -> Value {
    json!({"sessionId":id,"cwd":root,"mcpServers":[],"additionalDirectories":[]})
}
pub(crate) async fn fork(root: &Utf8Path, id: &str) -> Result<Session> {
    let (mut c, caps) = connect(root).await?;
    let sc = &caps["sessionCapabilities"];
    ensure!(
        sc["fork"].is_object() && sc["additionalDirectories"].is_object(),
        "OpenCode cannot establish a restricted fork"
    );
    let result = c.call("session/fork", scoped(root, id)).await?;
    let new = result["sessionId"]
        .as_str()
        .filter(|v| !v.is_empty() && *v != id)
        .context("OpenCode did not return an independent session")?;
    ensure!(
        result
            .get("additionalDirectories")
            .is_none_or(|v| v == &json!([]))
            && result.get("cwd").is_none_or(|v| v == root.as_str()),
        "Fork returned unexpected directory grants"
    );
    Ok(Session {
        provider: Some(Provider::OpenCode.harness_kind()),
        session_id: new.into(),
        completed_compaction_ids: Default::default(),
        last_session_usd: None,
        opencode_context: None,
        cwd: root.into(),
        config: result["configOptions"].clone(),
        commands: Value::Null,
        images: caps["promptCapabilities"]["image"].as_bool(),
        copilot: None,
        writable_agent: None,
    })
}
