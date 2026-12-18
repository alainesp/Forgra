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

    fn confirms(&self, desired: &str, option_id: Option<&Value>) -> bool {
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

impl<W: tokio::io::AsyncWrite + Unpin, R: tokio::io::AsyncRead + Unpin> Connection<W, R> {
    pub(super) async fn configure_mode(
        &mut self,
        turn: &Turn<'_>,
        session: &mut Session,
        config: &Value,
        updates: &[ModeUpdate],
    ) -> Result<Resolution> {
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
            if turn.options.full_access_requested() {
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

    async fn select_mode(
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
                    updates.observe(method, &message["params"]);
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
            "Antigravity did not confirm {desired} mode"
        );
        updates.apply(session, &reply);
        Ok(())
    }
}
