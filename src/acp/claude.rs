use super::*;
use crate::workflows::types::{HarnessKind, HarnessRole, HarnessRole::*};
use std::path::Path;

pub(crate) fn writable_role(role: HarnessRole) -> bool {
    matches!(
        role.manual_profile(),
        ImplementLow
            | ImplementMedium
            | ImplementHigh
            | ImplementXHigh
            | Refactor
            | ConflictResolution
    )
}

pub(crate) fn review_role(role: HarnessRole) -> bool {
    matches!(
        role.manual_profile(),
        ReviewLow | ReviewMedium | ReviewHigh | ReviewXHigh
    )
}

pub(super) fn scope(turn: &Turn<'_>, host: &impl Host) -> &'static str {
    if host.inspection_only() {
        return "inspect";
    }
    let role = host.role();
    if host.ask_checkout() || matches!(role, Some(WorkflowAsk | WorkflowPlan | Replan)) {
        return "research";
    }
    let Some(role) = role else {
        return "inspect";
    };
    if review_role(role) {
        return "review";
    }
    if writable_role(role) && !turn.read_only {
        return "write";
    }
    "inspect"
}

pub(super) fn command(program: &Path, scope: &str) -> Result<tokio::process::Command> {
    let mut command =
        crate::commands::background_harness_command(HarnessKind::Claude, std::env::current_exe()?);
    command
        .args([crate::claude::WORKER, scope])
        .env("FORGRA_CLAUDE_PROGRAM", program);
    Ok(command)
}

pub(crate) async fn discover(program: &Path) -> Result<HarnessCatalogEntry> {
    let temp = tempfile::tempdir()?;
    let dir = Utf8Path::from_path(temp.path()).context("Invalid probe directory")?;
    let mut worker = command(program, "inspect")?;
    worker.current_dir(dir);
    let mut client = Connection::start_process(Provider::Claude, worker, Some("inspect"))?;
    let result = tokio::time::timeout(Duration::from_secs(12), async {
        let init = client
            .call(
                "initialize",
                json!({"protocolVersion":1,"clientCapabilities":{}}),
            )
            .await?;
        ensure!(init["protocolVersion"] == 1, "Claude Code ACP v1 required");
        let opened = client
            .call("session/new", json!({"cwd":dir,"mcpServers":[]}))
            .await?;
        let id = opened["sessionId"]
            .as_str()
            .context("missing Claude Code session")?;
        let mut session = Session {
            provider: Some(HarnessKind::Claude),
            copilot: None,
            session_id: id.into(),
            cwd: dir.to_owned(),
            last_session_usd: None,
            opencode_context: None,
            images: None,
            commands: Value::Null,
            config: Value::Null,
            completed_compaction_ids: Default::default(),
            writable_agent: None,
        };
        client
            .setup
            .remove(id)
            .unwrap_or_default()
            .apply(&mut session, &opened);
        client
            .select_mode(&mut session, &opened, "default", true)
            .await?;
        session
            .model_catalog(&Default::default())
            .context("Claude Code did not advertise models")
    })
    .await
    .context("Claude Code discovery timeout");
    shutdown_discovery(&mut client).await;
    result?
}

impl<W: tokio::io::AsyncWrite + Unpin, R: tokio::io::AsyncRead + Unpin> Connection<W, R> {
    pub(super) async fn configure_claude(
        &mut self,
        turn: &Turn<'_>,
        session: &mut Session,
        config: &Value,
    ) -> Result<Resolution> {
        let mut approval = turn.approval.clone();
        let scope = self.claude_scope.unwrap_or("inspect");
        let native = scope == "write" && approval.effective.is_provider_auto();
        if scope != "write" && approval.effective.is_provider_auto() {
            approval.fallback(
                "Claude Code provider-native Auto requires a verified writable turn. Using local Auto",
            );
        }
        if matches!(scope, "research" | "inspect") && approval.effective.is_full_access() {
            approval.fallback("Claude Code inspection has no Full Access. Using local Auto");
        }
        approval.provider_sandbox = Some(
            if scope == "write" {
                "trusted workspace"
            } else {
                "--restricted"
            }
            .into(),
        );
        if scope == "review" {
            approval.add_reason("Claude Code Review shell commands can change files, including the checkout in a chat. Direct edits are disabled");
        }
        // The adapter can return provisional choices while the CLI starts.
        // Setting manual mode synchronizes the catalog with the live process.
        self.select_mode(session, config, "default", true).await?;
        // With no explicit effort, a resume or model change must not carry a
        // stale effort into the new selection: reset to the advertised
        // default thought_level captured before any model change.
        let default_effort = session.current_value("thought_level").map(str::to_owned);
        let model_changed = turn
            .options
            .model
            .as_deref()
            .is_some_and(|model| session.current_value("model") != Some(model));
        let reset_effort = (turn.resume || model_changed)
            .then_some(default_effort.as_deref())
            .flatten();
        for (category, choice) in [
            ("model", turn.options.model.as_deref()),
            (
                "thought_level",
                turn.options.effort.as_deref().or(reset_effort),
            ),
        ] {
            let Some(value) = choice else { continue };
            let label = if category == "model" {
                "model"
            } else {
                "effort"
            };
            let option = session
                .config_option(category)
                .with_context(|| format!("Claude Code does not advertise {label} '{value}'"))?;
            ensure!(
                select_options(option).iter().any(|o| o["value"] == value),
                "Claude Code {label} '{value}' unavailable. Offered choices: {}",
                offered_choices(option)
            );
            if option["currentValue"] != value {
                let reply = self
                    .call(
                        "session/set_config_option",
                        json!({"sessionId":session.session_id,"configId":option["id"],"value":value}),
                    )
                    .await?;
                self.apply_config_update(session, &reply, &mut vec![]);
            }
            ensure!(
                session.current_value(category) == Some(value),
                "Claude Code did not confirm {label} '{value}' before submission"
            );
        }
        let mut mode = if native { "auto" } else { "default" };
        if let Err(error) = self.select_mode(session, config, mode, true).await {
            if !native || error.is::<crate::harness_adapters::approval::ApprovalStop>() {
                return Err(error);
            }
            approval.fallback("Claude Code could not confirm auto mode. Using local Auto");
            mode = "default";
            self.select_mode(session, config, mode, true)
                .await
                .context("Claude Code could not confirm manual mode before submission")?;
        }
        ensure!(
            session.current_value("mode") == Some(mode)
                && turn
                    .options
                    .model
                    .as_deref()
                    .is_none_or(|model| session.current_value("model") == Some(model))
                && turn
                    .options
                    .effort
                    .as_deref()
                    .is_none_or(|effort| session.current_value("thought_level") == Some(effort)),
            "Claude Code changed the selected mode, model or effort before submission"
        );
        approval.provider_setting = mode.into();
        Ok(approval)
    }
}
