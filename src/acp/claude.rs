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
            | UiPreview
            | Explain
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
    if matches!(role, Some(WorkflowAsk | WorkflowPlan | Replan)) {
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

pub(crate) async fn discover(
    program: &Path,
    probe_efforts: bool,
    temp_context: &crate::repo_temp::ProbeTempContext,
) -> Result<HarnessCatalogEntry> {
    let temp = tempfile::tempdir()?;
    let dir = Utf8Path::from_path(temp.path()).context("Invalid probe directory")?;
    let mut worker = command(program, "inspect")?;
    temp_context.apply_tokio(&mut worker);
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
        let mut entry = session
            .model_catalog(&Default::default())
            .context("Claude Code did not advertise models")?;
        if probe_efforts {
            client
                .probe_claude_model_efforts(&mut session, &mut entry)
                .await?;
        }
        Ok(entry)
    })
    .await
    .context("Claude Code discovery timeout");
    shutdown_discovery(&mut client).await;
    result?
}

impl<W: tokio::io::AsyncWrite + Unpin, R: tokio::io::AsyncRead + Unpin> Connection<W, R> {
    pub(super) async fn probe_claude_model_efforts(
        &mut self,
        session: &mut Session,
        entry: &mut HarnessCatalogEntry,
    ) -> Result<()> {
        let model_ids: Vec<String> = entry
            .models
            .iter()
            .map(|model| model.value.clone())
            .collect();
        for model_id in &model_ids {
            if session.current_value("model") != Some(model_id.as_str()) {
                let config_id = session
                    .config_option("model")
                    .and_then(|option| option["id"].as_str())
                    .context("Claude Code model selector has no identifier")?
                    .to_owned();
                let reply = self
                    .call(
                        "session/set_config_option",
                        json!({"sessionId":session.session_id,"configId":config_id,"value":model_id}),
                    )
                    .await?;
                self.apply_config_update(session, &reply, &mut vec![]);
            }
            let efforts = advertised_effort_values(&session.config, Provider::Claude);
            let default_effort = session
                .current_value("thought_level")
                .filter(|v| !v.eq_ignore_ascii_case("default"))
                .map(str::to_owned);
            if let Some(model) = entry
                .models
                .iter_mut()
                .find(|model| &model.value == model_id)
            {
                model.efforts.clone_from(&efforts);
                model.default_effort = default_effort;
            }
            entry.discovered_effort_models.insert(model_id.clone());
        }
        Ok(())
    }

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
        let reset_only = turn.options.effort.is_none() && reset_effort.is_some();
        for (category, choice) in [
            ("model", turn.options.model.as_deref()),
            (
                "thought_level",
                turn.options.effort.as_deref().or(reset_effort),
            ),
        ] {
            let Some(value) = choice else { continue };
            let is_reset = category == "thought_level" && reset_only;
            let label = if category == "model" {
                "model"
            } else {
                "effort"
            };
            let option = match session.config_option(category) {
                Some(option) => option.clone(),
                None if is_reset => continue,
                None => {
                    return Err(anyhow::anyhow!(
                        "Claude Code does not advertise {label} '{value}'"
                    ));
                }
            };
            if !select_options(&option).iter().any(|o| o["value"] == value) {
                if is_reset {
                    continue;
                }
                anyhow::bail!(
                    "Claude Code {label} '{value}' unavailable. Offered choices: {}",
                    offered_choices(&option)
                );
            }
            if option["currentValue"] != value {
                match self
                    .call(
                        "session/set_config_option",
                        json!({"sessionId":session.session_id,"configId":option["id"],"value":value}),
                    )
                    .await
                {
                    Ok(reply) => {
                        self.apply_config_update(session, &reply, &mut vec![]);
                    }
                    Err(error) if is_reset => {
                        let _ = error;
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            }
            if !is_reset {
                ensure!(
                    session.current_value(category) == Some(value),
                    "Claude Code did not confirm {label} '{value}' before submission"
                );
            }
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

#[cfg(test)]
mod scope_tests {
    use super::*;

    struct ScopeHost {
        role: Option<HarnessRole>,
        inspection_only: bool,
    }

    impl Host for ScopeHost {
        fn provider(&self) -> Provider {
            Provider::Claude
        }
        fn role(&self) -> Option<HarnessRole> {
            self.role
        }
        fn inspection_only(&self) -> bool {
            self.inspection_only
        }
        fn session(&mut self, _session: &Session) -> Result<()> {
            Ok(())
        }
        async fn usage(
            &mut self,
            _usage: StepUsageMetrics,
            _records: &[RequestUsageRecord],
        ) -> Result<()> {
            Ok(())
        }
        fn event(&mut self, _event: TranscriptEvent) -> Result<()> {
            Ok(())
        }
        fn question(&mut self, _request: &AcpDialog) -> Result<PendingAnswer> {
            bail!("unexpected question")
        }
    }

    #[test]
    fn claude_scope_uses_write_for_default_chat_and_research_for_plan_and_workflow_ask() {
        let env = crate::project_environment::ProjectCommandEnvironment::default();
        let opts = HarnessOptions::default();
        let approval = Resolution::resolve(
            &opts,
            crate::harness_adapters::CodexSandboxMode::WorkspaceWrite,
            true,
        );
        let turn = |read_only, plan| Turn {
            approval: approval.clone(),
            cwd: Utf8Path::new("."),
            repo_temp_root: None,
            environment: &env,
            options: &opts,
            read_only,
            plan,
            prompt: "inspect",
            images: &[],
            resume: false,
            session_file: None,
            cancellation: CancellationToken::new(),
            steer: None,
        };
        assert_eq!(
            scope(
                &turn(false, false),
                &ScopeHost {
                    role: Some(ImplementMedium),
                    inspection_only: false,
                }
            ),
            "write"
        );
        assert_eq!(
            scope(
                &turn(false, false),
                &ScopeHost {
                    role: Some(Explain),
                    inspection_only: false,
                }
            ),
            "write"
        );
        assert_eq!(
            scope(
                &turn(true, false),
                &ScopeHost {
                    role: Some(Explain),
                    inspection_only: true,
                }
            ),
            "inspect"
        );
        assert_eq!(
            scope(
                &turn(true, true),
                &ScopeHost {
                    role: Some(WorkflowPlan),
                    inspection_only: false,
                }
            ),
            "research"
        );
        assert_eq!(
            scope(
                &turn(true, false),
                &ScopeHost {
                    role: Some(WorkflowAsk),
                    inspection_only: false,
                }
            ),
            "research"
        );
    }
}
