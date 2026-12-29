use super::provider::{OPENCODE_READONLY_AGENT, Provider};
use super::*;

pub(super) struct ModeUpdate {
    option_id: Option<Value>,
    value: Value,
}

impl ModeUpdate {
    pub(super) fn current(value: &Value) -> Self {
        Self {
            option_id: None,
            value: value.clone(),
        }
    }

    pub(super) fn from_options(options: &Value) -> impl Iterator<Item = Self> {
        options
            .as_array()
            .into_iter()
            .flatten()
            .filter(|o| o["category"] == "mode" || o["id"] == "mode")
            .map(|o| Self {
                option_id: Some(o["id"].clone()),
                value: o["currentValue"].clone(),
            })
    }

    pub(super) fn from_reply(reply: &Value) -> impl Iterator<Item = Self> {
        ["/currentModeId", "/modes/currentModeId", "/modeId"]
            .into_iter()
            .filter_map(|key| reply.pointer(key).map(Self::current))
            .chain(Self::from_options(&reply["configOptions"]))
    }

    pub(super) fn confirms(&self, desired: &str, option_id: Option<&Value>) -> bool {
        self.value == desired
            && self
                .option_id
                .as_ref()
                .is_none_or(|id| Some(id) == option_id)
    }
}

pub(super) fn reported_mode(update: &Value) -> Option<&Value> {
    match update["sessionUpdate"].as_str()? {
        "current_mode_update" => Some(&update["currentModeId"]),
        "config_option_update" => {
            find_config_option(&update["configOptions"], "mode").map(|o| &o["currentValue"])
        }
        _ => None,
    }
}

fn offers_agent(choices: &[&Value], agent: &str, allow_empty: bool) -> bool {
    (allow_empty && choices.is_empty())
        || choices
            .iter()
            .any(|choice| choice["value"].as_str() == Some(agent))
}

impl<W: tokio::io::AsyncWrite + Unpin, R: tokio::io::AsyncRead + Unpin> Connection<W, R> {
    pub(super) async fn configure_mode(
        &mut self,
        turn: &Turn<'_>,
        session: &mut Session,
        config: &Value,
        updates: &[ModeUpdate],
    ) -> Result<Resolution> {
        if self.provider == Provider::Claude {
            return self.configure_claude(turn, session, config).await;
        }
        if self.provider == Provider::Copilot {
            let mut approval = turn.approval.clone();
            if approval.effective == ApprovalPolicy::ProviderAuto {
                approval.fallback("Copilot Native Auto is unavailable");
            }
            if turn.read_only {
                approval.sandbox = crate::harness_adapters::CodexSandboxMode::ReadOnly;
                if approval.effective == ApprovalPolicy::FullAccess {
                    approval.fallback("Copilot read-only roles cannot use Full Access");
                }
            }
            approval.provider_setting = session
                .current_value("mode")
                .context("Missing Copilot agent mode")?
                .into();
            approval.provider_sandbox = Some(
                if turn.read_only {
                    "restricted tools, child processes disabled"
                } else {
                    "Copilot CLI settings (unconfirmed)"
                }
                .into(),
            );
            return Ok(approval);
        }
        if self.provider == Provider::OpenCode {
            return self.configure_opencode_mode(turn, session).await;
        }
        let mut approval = turn.approval.clone();
        let native = approval.requested == ApprovalPolicy::ProviderAuto;
        let mut desired = if turn.plan {
            "plan"
        } else if approval.effective == ApprovalPolicy::ProviderAuto {
            "auto"
        } else {
            "default"
        };
        let option_id = session.config_option("mode").map(|o| &o["id"]);
        let force = native || updates.iter().any(|u| !u.confirms(desired, option_id));
        if let Err(error) = self.select_mode(session, config, desired, force).await {
            if desired != "auto" || error.is::<crate::harness_adapters::approval::ApprovalStop>() {
                return Err(error);
            }
            desired = "default";
            approval.fallback("Antigravity could not confirm auto mode. Using Conservative Auto");
            self.select_mode(session, config, desired, true)
                .await
                .context("Antigravity cannot confirm default mode. No prompt submitted")?;
        }
        approval.provider_setting = desired.into();
        approval.provider_sandbox = Some(
            if turn.options.full_access_requested() && !turn.read_only {
                "--dangerously-skip-permissions"
            } else if turn.read_only || native {
                "--sandbox"
            } else {
                "provider default"
            }
            .into(),
        );
        Ok(approval)
    }

    async fn configure_opencode_mode(
        &mut self,
        turn: &Turn<'_>,
        session: &mut Session,
    ) -> Result<Resolution> {
        let mut approval = turn.approval.clone();
        if approval.requested == ApprovalPolicy::ProviderAuto
            || approval.effective == ApprovalPolicy::ProviderAuto
        {
            approval.fallback("OpenCode Native Auto is unavailable");
        }
        let option = session.config_option("mode").cloned();
        if turn.read_only {
            let option = option.with_context(|| {
                format!(
                    "OpenCode read-only agent '{OPENCODE_READONLY_AGENT}' is unavailable because the session advertises no agent selector"
                )
            })?;
            let choices = select_options(&option);
            ensure!(
                offers_agent(&choices, OPENCODE_READONLY_AGENT, false),
                "OpenCode read-only agent '{OPENCODE_READONLY_AGENT}' is unavailable. Offered agents: {}",
                option["options"]
            );
            let current = option["currentValue"].as_str().unwrap_or_default();
            if !current.trim().is_empty() && current != OPENCODE_READONLY_AGENT {
                session
                    .writable_agent
                    .get_or_insert_with(|| current.to_owned());
            }
            if option["currentValue"] != OPENCODE_READONLY_AGENT {
                self.set_opencode_agent(session, &option, OPENCODE_READONLY_AGENT)
                    .await?;
                ensure!(
                    session.current_value("mode") == Some(OPENCODE_READONLY_AGENT),
                    "OpenCode did not confirm read-only agent '{OPENCODE_READONLY_AGENT}' before submission"
                );
            }
            approval.provider_setting = OPENCODE_READONLY_AGENT.into();
            approval.sandbox = crate::harness_adapters::CodexSandboxMode::ReadOnly;
            approval.provider_sandbox = Some("OPENCODE_CONFIG_CONTENT".into());
        } else {
            let option =
                option.context("OpenCode session does not advertise its selected primary agent")?;
            let choices = select_options(&option);
            let mut current = option["currentValue"]
                .as_str()
                .filter(|agent| !agent.trim().is_empty())
                .map(str::to_owned)
                .context(
                    "OpenCode session has no selected primary agent; select one before submission",
                )?;
            // Remember the provider selection before any explicit edit. A
            // subsequent return to Default must also leave the edited agent.
            if current != OPENCODE_READONLY_AGENT {
                session
                    .writable_agent
                    .get_or_insert_with(|| current.clone());
            }
            if let Some(target) = &turn.options.opencode_agent {
                ensure!(
                    target != OPENCODE_READONLY_AGENT && offers_agent(&choices, target, false),
                    "OpenCode primary agent '{target}' is unavailable"
                );
                if &current != target {
                    self.set_opencode_agent(session, &option, target).await?;
                    ensure!(
                        session.current_value("mode") == Some(target.as_str()),
                        "OpenCode did not confirm primary agent '{target}'"
                    );
                    current.clone_from(target);
                }
            } else if current == OPENCODE_READONLY_AGENT
                || session
                    .writable_agent
                    .as_ref()
                    .is_some_and(|saved| saved != &current)
            {
                let target = session
                    .writable_agent
                    .clone()
                    .filter(|agent| !agent.trim().is_empty() && agent != OPENCODE_READONLY_AGENT)
                    .context(
                        "OpenCode session has no saved writable primary agent to restore after read-only mode. Start a fresh chat or choose the configured primary agent in OpenCode",
                    )?;
                ensure!(
                    offers_agent(&choices, &target, true),
                    "OpenCode saved primary agent '{target}' is unavailable. Offered agents: {}",
                    option["options"]
                );
                self.set_opencode_agent(session, &option, &target).await?;
                current = session
                    .current_value("mode")
                    .filter(|value| !value.trim().is_empty())
                    .context("OpenCode session omitted its selected primary agent after selection")?
                    .to_owned();
                ensure!(
                    current == target,
                    "OpenCode did not restore writable primary agent '{target}' before submission"
                );
            }
            ensure!(
                offers_agent(&choices, &current, true),
                "OpenCode selected primary agent '{current}' is unavailable. Offered agents: {}",
                option["options"]
            );
            approval.provider_setting = current;
            approval.provider_sandbox = Some("provider local permissions".into());
        }
        Ok(approval)
    }

    async fn set_opencode_agent(
        &mut self,
        session: &mut Session,
        option: &Value,
        agent: &str,
    ) -> Result<()> {
        let id = option["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .context("missing OpenCode mode option ID")?;
        let updated = self
            .call(
                "session/set_config_option",
                json!({
                    "sessionId": session.session_id,
                    "configId": id,
                    "value": agent,
                }),
            )
            .await?;
        let updates = self.setup.remove(&session.session_id).unwrap_or_default();
        let _ = updates.apply(session, &updated);
        Ok(())
    }

    pub(super) async fn select_mode(
        &mut self,
        session: &mut Session,
        config: &Value,
        desired: &str,
        force: bool,
    ) -> Result<()> {
        let option = session.config_option("mode");
        let legacy = &config["modes"];
        let (method, params) = if let Some(o) = option {
            ensure!(
                select_options(o).iter().any(|v| v["value"] == desired),
                "ACP mode {desired} was not advertised"
            );
            let id = o["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .context("missing ACP mode option ID")?;
            if !force
                && o["currentValue"] == desired
                && legacy.get("currentModeId").is_none_or(|v| v == desired)
            {
                return Ok(());
            }
            (
                "session/set_config_option",
                json!({"sessionId":session.session_id,"configId":id,"value":desired}),
            )
        } else {
            ensure!(
                legacy["availableModes"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(|m| m["id"] == desired)),
                "ACP session does not offer mode '{desired}'"
            );
            if !force && legacy["currentModeId"] == desired {
                return Ok(());
            }
            (
                "session/set_mode",
                json!({"sessionId":session.session_id,"modeId":desired}),
            )
        };
        let config_id = params.get("configId").cloned();
        let result = self.call(method, params).await;
        let mut updates = self.setup.remove(&session.session_id).unwrap_or_default();
        let reply = result?;
        ensure!(reply.is_object(), "Invalid ACP mode response");
        if reply
            .get("sessionId")
            .is_some_and(|id| id != session.session_id.as_str())
            || reply.get("cwd").is_some_and(|v| v != session.cwd.as_str())
        {
            return Err(crate::harness_adapters::approval::ApprovalStop)
                .context("ACP mode response belongs to a different session or workspace");
        }
        let mut evidence = std::mem::take(&mut updates.modes);
        if let Some(options) = reply.get("configOptions") {
            ensure!(options.is_array(), "Invalid ACP config options");
        }
        evidence.extend(ModeUpdate::from_reply(&reply));
        // Legacy set_mode returns an empty result. The confirmation may follow
        // the reply as a separate notification on this session.
        if method == "session/set_mode" && evidence.is_empty() {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
            while let Ok(message) = tokio::time::timeout_at(deadline, self.read()).await {
                let message = message?;
                if message.get("method").is_some() && message.get("id").is_some() {
                    self.unsupported(&message["id"]).await?;
                } else if message["method"] == "session/update"
                    && message["params"]["sessionId"] == session.session_id
                {
                    updates.observe(self.provider, method, &message["params"])?;
                    if !updates.modes.is_empty() {
                        evidence.append(&mut updates.modes);
                        break;
                    }
                }
            }
        }
        ensure!(
            !evidence.is_empty()
                && evidence
                    .iter()
                    .all(|v| v.confirms(desired, config_id.as_ref())),
            "{} did not confirm {desired} mode",
            self.provider.display_name()
        );
        updates.apply(session, &reply);
        Ok(())
    }
}
