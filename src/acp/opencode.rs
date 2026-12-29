use super::*;
use tokio::time::Instant;

#[derive(Debug, thiserror::Error)]
#[error(
    "{provider} stopped after {minutes} minutes without activity. Inspect saved work and explicitly resume or retry."
)]
pub(crate) struct Stalled {
    pub(crate) provider: String,
    pub(crate) minutes: u64,
}

pub(super) fn retry(update: &Value) -> Option<Option<(Instant, String)>> {
    if update["sessionUpdate"] != "session_info_update" {
        return None;
    }
    let retry = update["_meta"].get("opencode/retry")?;
    let next = retry["nextRetryAt"].as_str().and_then(|s| {
        time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).ok()
    });
    let Some(delay) =
        next.and_then(|t| Duration::try_from(t - time::OffsetDateTime::now_utc()).ok())
    else {
        return Some(None);
    };
    let reason = crate::log_redaction::redact_secrets(
        retry["error"]["message"]
            .as_str()
            .unwrap_or("provider unavailable"),
    )
    .chars()
    .filter(|c| !c.is_control())
    .take(160)
    .collect::<String>();
    Some(Some((
        Instant::now() + delay,
        format!(
            "OpenCode attempt {} · {reason}",
            retry["attempt"].as_u64().unwrap_or_default()
        ),
    )))
}

pub(super) fn child_update(
    host: &mut impl Host,
    tools: &mut BTreeMap<String, Value>,
    update: &Value,
) -> Result<bool> {
    let Some(child) = update["_meta"].get("opencode/child-session") else {
        return Ok(false);
    };
    let Some(id) = child["id"].as_str() else {
        return Ok(true);
    };
    host.progress(crate::agent_progress::opencode_child(id, child));
    if matches!(
        update["sessionUpdate"].as_str(),
        Some("tool_call" | "tool_call_update")
    ) && let Some(call) = update["toolCallId"].as_str()
    {
        let key = format!("child/{id}/{call}");
        let state = tools.entry(key.clone()).or_insert_with(|| json!({}));
        merge_tool_update(state, update);
        let mut labeled = state.clone();
        labeled["title"] = json!(format!(
            "[{}] {}",
            child["title"].as_str().unwrap_or(id),
            state["title"].as_str().unwrap_or("Tool")
        ));
        host.event(tool_event(&key, &labeled))?;
    }
    Ok(true)
}

pub(crate) fn agents(config: &Value) -> Vec<String> {
    find_config_option(config, "mode")
        .map(select_options)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| v["value"].as_str())
        .filter(|s| !s.is_empty() && *s != "forgra-readonly")
        .map(str::to_owned)
        .collect()
}
