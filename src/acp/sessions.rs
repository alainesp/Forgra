//! OpenCode lifecycle RPCs. No prompts, MCP servers or additional grants.
use super::*;

#[derive(Clone, Debug)]
pub(crate) struct Listing {
    pub id: String,
    pub title: String,
    pub preview: bool,
    updated: String,
}
impl Listing {
    pub fn label(&self) -> String {
        format!(
            "{} · {} · {}{}",
            self.updated,
            self.title,
            self.id,
            if self.preview {
                ""
            } else {
                " · metadata only"
            }
        )
    }
}
pub(crate) async fn compatible(root: &Utf8Path) -> Result<bool> {
    let mut c = Connection::spawn_opencode_discovery(root)?;
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        c.call(
            "initialize",
            json!({"protocolVersion":1,"clientCapabilities":{}}),
        ),
    )
    .await;
    shutdown_opencode_discovery(&mut c).await;
    Ok(result??["protocolVersion"] == 1)
}
async fn connect(root: &Utf8Path) -> Result<(Connection, Value)> {
    ensure!(
        crate::opencode_trust::repo_is_trusted(root),
        "Trust this OpenCode repository before browsing or forking"
    );
    let mut c = Connection::spawn_opencode_discovery(root)?;
    let init = c
        .call(
            "initialize",
            json!({"protocolVersion":1,"clientCapabilities":{}}),
        )
        .await?;
    ensure!(init["protocolVersion"] == 1, "OpenCode requires ACP v1");
    Ok((c, init["agentCapabilities"].clone()))
}
fn listing(v: &Value, root: &Utf8Path) -> Option<Listing> {
    if v["cwd"].as_str().map(Utf8Path::new) != Some(root)
        || v["_meta"].get("opencode/child-session").is_some()
    {
        return None;
    }
    let id = v["sessionId"].as_str()?.to_owned();
    Some(Listing {
        id,
        title: crate::log_redaction::redact_secrets(v["title"].as_str().unwrap_or("Untitled")),
        updated: v["updatedAt"].as_str().unwrap_or("").into(),
        preview: v["additionalDirectories"] == json!([]),
    })
}
pub(crate) async fn list(
    root: &Utf8Path,
    managed: BTreeSet<String>,
) -> Result<(Vec<Listing>, bool)> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let (mut c, caps) = tokio::time::timeout_at(deadline, connect(root)).await??;
    list_connected(&mut c, &caps, root, managed, deadline).await
}

pub(super) async fn list_connected<
    W: tokio::io::AsyncWrite + Unpin,
    R: tokio::io::AsyncRead + Unpin,
>(
    c: &mut Connection<W, R>,
    caps: &Value,
    root: &Utf8Path,
    managed: BTreeSet<String>,
    deadline: tokio::time::Instant,
) -> Result<(Vec<Listing>, bool)> {
    ensure!(
        caps["sessionCapabilities"]["list"].is_object(),
        "OpenCode does not advertise session/list"
    );
    let mut params = json!({"cwd":root});
    let mut cursors = BTreeSet::new();
    let mut results = vec![];
    loop {
        if cursors.len() >= 100 || tokio::time::Instant::now() >= deadline {
            return Ok((results, true));
        }
        let Ok(reply) =
            tokio::time::timeout_at(deadline, c.call("session/list", params.clone())).await
        else {
            return Ok((results, true));
        };
        let reply = match reply {
            Err(error) if error.is::<tokio::time::error::Elapsed>() => return Ok((results, true)),
            result => result?,
        };
        for row in reply["sessions"]
            .as_array()
            .context("Missing OpenCode session list")?
        {
            if let Some(mut item) = listing(row, root)
                && !managed.contains(&item.id)
            {
                item.preview &= caps["loadSession"] == true
                    && caps["sessionCapabilities"]["additionalDirectories"].is_object();
                results.push(item);
            }
        }
        let Some(cursor) = reply["nextCursor"].as_str().filter(|s| !s.is_empty()) else {
            break;
        };
        ensure!(
            cursors.insert(cursor.to_owned()),
            "OpenCode repeated a pagination cursor"
        );
        params["cursor"] = json!(cursor);
    }
    Ok((results, false))
}
fn scoped(root: &Utf8Path, id: &str) -> Value {
    json!({"sessionId":id,"cwd":root,"mcpServers":[],"additionalDirectories":[]})
}
pub(crate) enum Message {
    User(String),
    Agent(String),
    Tool(TranscriptEvent),
}
impl Message {
    fn preview(&self) -> String {
        match self {
            Self::User(s) => format!("You\n{s}"),
            Self::Agent(s) => format!("OpenCode\n{s}"),
            Self::Tool(e) => e.body().into(),
        }
    }
}

async fn history(c: &mut Connection, root: &Utf8Path, id: &str) -> Result<Vec<Message>> {
    let request = c.start("session/load", scoped(root, id)).await?;
    let mut events = Vec::new();
    let mut calls = BTreeMap::<String, Value>::new();
    loop {
        let msg = c.read().await?;
        if msg["id"] == request && msg.get("method").is_none() {
            response(&msg, "session/load", Provider::OpenCode)?;
            for event in &mut events {
                if let Message::User(s) | Message::Agent(s) = event {
                    *s = crate::log_redaction::redact_transcript_text(s);
                }
            }
            return Ok(events);
        }
        if msg.get("id").is_some() {
            c.unsupported(&msg["id"]).await?;
            continue;
        }
        let u = &msg["params"]["update"];
        if msg["method"] != "session/update"
            || msg["params"]["sessionId"] != id
            || u["_meta"].get("opencode/child-session").is_some()
        {
            continue;
        }
        let kind = u["sessionUpdate"].as_str();
        if matches!(kind, Some("tool_call" | "tool_call_update"))
            && let Some(call) = u["toolCallId"].as_str()
        {
            let state = calls.entry(call.to_owned()).or_insert_with(|| json!({}));
            merge_tool_update(state, u);
            events.push(Message::Tool(tool_event(call, state).redacted()));
        } else if let Some(body) = u["content"]["text"].as_str() {
            match (kind, events.last_mut()) {
                (Some("user_message_chunk"), Some(Message::User(s)))
                | (Some("agent_message_chunk"), Some(Message::Agent(s))) => s.push_str(body),
                (Some("user_message_chunk"), _) => events.push(Message::User(body.into())),
                (Some("agent_message_chunk"), _) => events.push(Message::Agent(body.into())),
                _ => {}
            }
        }
    }
}
pub(crate) async fn preview(root: &Utf8Path, id: &str) -> Result<String> {
    tokio::time::timeout(Duration::from_secs(30), preview_scoped(root, id))
        .await
        .context("Preview timed out. Retry from the session list.")?
}
async fn preview_scoped(root: &Utf8Path, id: &str) -> Result<String> {
    let (mut c, caps) = connect(root).await?;
    ensure!(
        caps["loadSession"] == true
            && caps["sessionCapabilities"]["additionalDirectories"].is_object(),
        "Safe OpenCode preview unavailable"
    );
    ensure!(
        list(root, BTreeSet::new())
            .await?
            .0
            .iter()
            .any(|s| s.id == id && s.preview),
        "Session scope changed. Preview disabled"
    );
    let events = tokio::time::timeout(Duration::from_secs(30), history(&mut c, root, id)).await??;
    Ok(events
        .iter()
        .map(Message::preview)
        .collect::<Vec<_>>()
        .join("\n\n"))
}
pub(crate) async fn fork(
    root: &Utf8Path,
    id: &str,
    external: bool,
) -> Result<(Session, Vec<Message>)> {
    let (mut c, caps) = connect(root).await?;
    let sc = &caps["sessionCapabilities"];
    ensure!(
        sc["fork"].is_object() && sc["additionalDirectories"].is_object(),
        "OpenCode cannot establish a restricted fork"
    );
    ensure!(
        !external || caps["loadSession"] == true,
        "OpenCode cannot load fork history"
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
    let text = if external {
        tokio::time::timeout(Duration::from_secs(30), history(&mut c, root, new)).await??
    } else {
        Vec::new()
    };
    Ok((
        Session {
            provider: Some(Provider::OpenCode.harness_kind()),
            session_id: new.into(),
            completed_compaction_ids: Default::default(),
            last_session_usd: None,
            opencode_context: None,
            cwd: root.into(),
            config: result["configOptions"].clone(),
            commands: Value::Null,
            images: caps["promptCapabilities"]["image"].as_bool(),
            writable_agent: None,
        },
        text,
    ))
}
