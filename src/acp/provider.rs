use super::*;
use crate::bounded_process::{ProcessOptions, ProcessTermination, run_async_command};
use crate::opencode_trust::launch_trust_for_repo;
use crate::workflows::types::HarnessKind;
use std::path::PathBuf;

pub(crate) const OPENCODE_READONLY_AGENT: &str = "forgra-readonly";
const OPENCODE_VALIDATION_TIMEOUT: Duration = Duration::from_secs(30);
const OPENCODE_FORBIDDEN_ACTIONS: &[&str] = &[
    "edit",
    "write",
    "patch",
    "task",
    "subagent",
    "external_directory",
    "unrestricted_tool",
];
const OPENCODE_ALLOWED_ACTIONS: &[&str] = &[
    "read",
    "grep",
    "glob",
    "webfetch",
    "websearch",
    "question",
    "skill",
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Provider {
    #[default]
    Antigravity,
    OpenCode,
    Claude,
    Copilot,
}

impl Provider {
    pub(crate) fn from_harness(harness: HarnessKind) -> Self {
        match harness.real_kind() {
            HarnessKind::OpenCode => Self::OpenCode,
            HarnessKind::Claude => Self::Claude,
            HarnessKind::Copilot => Self::Copilot,
            HarnessKind::Antigravity => Self::Antigravity,
            other => panic!("{} is not an ACP provider", other.display_name()),
        }
    }

    pub(crate) fn harness_kind(self) -> HarnessKind {
        match self {
            Self::Antigravity => HarnessKind::Antigravity,
            Self::OpenCode => HarnessKind::OpenCode,
            Self::Claude => HarnessKind::Claude,
            Self::Copilot => HarnessKind::Copilot,
        }
    }

    pub(crate) fn display_name(self) -> &'static str {
        self.harness_kind().display_name()
    }

    pub(crate) fn command_name(self) -> &'static str {
        self.harness_kind().command_name()
    }
}

pub(crate) struct LaunchSpec {
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

pub(crate) fn antigravity_command_args(full_access: bool, sandbox: bool) -> Vec<&'static str> {
    let mut args = vec!["acp"];
    if full_access {
        args.push("--dangerously-skip-permissions");
    } else if sandbox {
        args.push("--sandbox");
    }
    args
}

fn opencode_readonly_permissions() -> Value {
    let mut rules = vec![json!({"action":"*","resource":"*","effect":"deny"})];
    rules.push(json!({"action":"shell","resource":"*","effect":"ask"}));
    for action in OPENCODE_ALLOWED_ACTIONS {
        rules.push(json!({"action":action,"resource":"*","effect":"allow"}));
    }
    Value::Array(rules)
}

fn opencode_readonly_config_content() -> String {
    let permissions = opencode_readonly_permissions();
    json!({
        "permissions": permissions,
        "agents": {
            OPENCODE_READONLY_AGENT: {
                "mode": "primary",
                "description": "Forgra read-only agent. Use inspection commands such as git diff and git status. Leave the workspace unchanged.",
                "permissions": permissions,
            }
        }
    })
    .to_string()
}

pub(crate) fn launch_spec(
    provider: Provider,
    turn: &Turn<'_>,
    trust_root: Option<&Utf8Path>,
    verified_full_access: bool,
) -> Result<LaunchSpec> {
    let mut env = Vec::new();
    let args = match provider {
        Provider::Claude => bail!("Claude requires scoped launch"),
        Provider::Antigravity => antigravity_command_args(
            turn.options.full_access_requested() && (!turn.read_only || verified_full_access),
            turn.read_only || turn.approval.requested == ApprovalPolicy::ProviderAuto,
        ),
        Provider::Copilot => return super::copilot::launch(turn),
        Provider::OpenCode => {
            let trust = trust_root.map(launch_trust_for_repo).unwrap_or_default();
            env.push(("OPENCODE_DISABLE_AUTOUPDATE".to_owned(), "true".to_owned()));
            if turn.read_only {
                env.push((
                    "OPENCODE_CONFIG_CONTENT".to_owned(),
                    opencode_readonly_config_content(),
                ));
                if !trust.repository {
                    env.push((
                        "OPENCODE_DISABLE_PROJECT_CONFIG".to_owned(),
                        "true".to_owned(),
                    ));
                }
            } else {
                ensure!(
                    trust.repository,
                    "OpenCode writable execution requires repository trust. Run `forgra trust opencode grant repository` in the target repository to include project configuration and plugins"
                );
                ensure!(
                    !turn.options.full_access_requested()
                        || trust.full_access
                        || verified_full_access,
                    "OpenCode Full Access requires separate explicit trust. Run `forgra trust opencode grant workflow-full-access` in the target repository to acknowledge Full Access"
                );
            }
            vec!["acp"]
        }
    };
    Ok(LaunchSpec {
        executable: crate::commands::resolve_command(provider.command_name())?,
        args: args.into_iter().map(str::to_owned).collect(),
        env,
    })
}

fn wildcard_match(pattern: &str, value: &str) -> bool {
    let pat: Vec<char> = pattern.chars().collect();
    let val: Vec<char> = value.chars().collect();
    let (mut p, mut v) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut mark = 0usize;
    while v < val.len() {
        if p < pat.len() && (pat[p] == '?' || pat[p] == val[v]) {
            p += 1;
            v += 1;
        } else if p < pat.len() && pat[p] == '*' {
            star = Some(p);
            mark = v;
            p += 1;
        } else if let Some(s) = star {
            p = s + 1;
            mark += 1;
            v = mark;
        } else {
            return false;
        }
    }
    while p < pat.len() && pat[p] == '*' {
        p += 1;
    }
    p == pat.len()
}

fn universal_pattern(pattern: &str) -> bool {
    pattern
        .split_whitespace()
        .all(|part| !part.is_empty() && part.chars().all(|ch| ch == '*'))
}

fn rules_permissions(rules: &[Value]) -> Result<Vec<(&str, &str, &str)>> {
    rules
        .iter()
        .map(|rule| {
            let action = rule["action"]
                .as_str()
                .context("OpenCode agent permission rule has no action")?;
            let resource = rule["resource"]
                .as_str()
                .context("OpenCode agent permission rule has no resource")?;
            let effect = rule["effect"]
                .as_str()
                .context("OpenCode agent permission rule has no effect")?;
            ensure!(
                matches!(effect, "allow" | "ask" | "deny"),
                "OpenCode agent permission rule has invalid effect '{effect}'"
            );
            Ok((action, resource, effect))
        })
        .collect()
}

fn action_requires_effect(rules: &[(&str, &str, &str)], action: &str, required: &str) -> bool {
    // Later rules win. Check for exceptions until a rule covers every resource.
    for &(rule_action, resource, effect) in rules.iter().rev() {
        if !wildcard_match(rule_action, action) {
            continue;
        }
        if effect != required {
            return false;
        }
        if universal_pattern(resource) {
            return true;
        }
    }
    false
}

fn evaluate_permission<'a>(
    rules: &'a [(&'a str, &'a str, &'a str)],
    action: &str,
    resource: &str,
) -> &'a str {
    for &(rule_action, rule_resource, effect) in rules.iter().rev() {
        if wildcard_match(rule_action, action) && wildcard_match(rule_resource, resource) {
            return effect;
        }
    }
    "ask"
}

fn validate_opencode_agents_output(text: &str) -> Result<()> {
    let trimmed = text.trim();
    let start = trimmed
        .find('[')
        .context("OpenCode debug agents returned no agent list")?;
    let end = trimmed
        .rfind(']')
        .filter(|end| *end > start)
        .context("OpenCode debug agents returned an incomplete agent list")?;
    let agents: Value = serde_json::from_str(&trimmed[start..=end])
        .context("OpenCode debug agents returned invalid JSON")?;
    let agents = agents
        .as_array()
        .context("OpenCode debug agents returned a non-array value")?;
    let agent = agents
        .iter()
        .find(|agent| agent["id"].as_str() == Some(OPENCODE_READONLY_AGENT))
        .with_context(|| {
            format!(
                "OpenCode read-only agent '{OPENCODE_READONLY_AGENT}' is unavailable; stop before submitting. Inspect project or managed OpenCode configuration"
            )
        })?;
    ensure!(
        agent["mode"].as_str() == Some("primary"),
        "OpenCode read-only agent '{OPENCODE_READONLY_AGENT}' is not a primary agent"
    );
    ensure!(
        agent.get("hidden").and_then(Value::as_bool) != Some(true),
        "OpenCode read-only agent '{OPENCODE_READONLY_AGENT}' is hidden"
    );
    let raw_rules = agent["permissions"]
        .as_array()
        .context("OpenCode read-only agent advertises no effective permissions")?;
    let rules = rules_permissions(raw_rules)?;
    for action in OPENCODE_FORBIDDEN_ACTIONS {
        ensure!(
            action_requires_effect(&rules, action, "deny"),
            "OpenCode read-only agent '{OPENCODE_READONLY_AGENT}' can permit '{action}'; stop before submitting"
        );
    }
    ensure!(
        action_requires_effect(&rules, "shell", "ask"),
        "OpenCode read-only agent '{OPENCODE_READONLY_AGENT}' must request permission for every shell command; stop before submitting"
    );
    for action in OPENCODE_ALLOWED_ACTIONS {
        let resource = match *action {
            "read" | "grep" | "glob" => "sample.txt",
            "webfetch" => "https://example.test",
            "websearch" => "forgra",
            "question" => "*",
            _ => "sample",
        };
        ensure!(
            evaluate_permission(&rules, action, resource) == "allow",
            "OpenCode read-only agent '{OPENCODE_READONLY_AGENT}' does not permit '{action}'; stop before submitting"
        );
    }
    Ok(())
}

pub(crate) async fn validate_opencode_read_only(
    turn: &Turn<'_>,
    trust_root: Option<&Utf8Path>,
) -> Result<()> {
    let spec = launch_spec(Provider::OpenCode, turn, trust_root, false)?;
    let mut command =
        crate::commands::background_harness_command(HarnessKind::OpenCode, &spec.executable);
    command
        .args(["debug", "agents", "--standalone"])
        .current_dir(turn.cwd);
    for (key, value) in &spec.env {
        command.env(key, value);
    }
    turn.environment.apply_to_tokio_command(&mut command);
    let label = "opencode debug agents --standalone";
    let output = run_async_command(
        command,
        label,
        ProcessOptions {
            deadline: tokio::time::Instant::now() + OPENCODE_VALIDATION_TIMEOUT,
            timeout: OPENCODE_VALIDATION_TIMEOUT,
            termination: ProcessTermination::ProcessTree,
        },
        Some(&turn.cancellation),
    )
    .await
    .with_context(|| "validating OpenCode read-only restrictions before submission")?;
    ensure!(
        output.status.success(),
        "OpenCode debug agents failed before submission: {}",
        crate::log_redaction::redact_secrets(String::from_utf8_lossy(&output.stderr).trim())
    );
    validate_opencode_agents_output(&String::from_utf8_lossy(&output.stdout))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_agents() -> Value {
        json!([{
            "id": OPENCODE_READONLY_AGENT,
            "mode": "primary",
            "hidden": false,
            "permissions": opencode_readonly_permissions(),
        }])
    }

    #[test]
    fn validates_effective_read_only_permissions() {
        validate_opencode_agents_output(&valid_agents().to_string()).unwrap();
    }

    #[test]
    fn rejects_missing_agent_and_unsafe_effective_rules() {
        let missing = json!([{"id":"build","mode":"primary","permissions":[]}]).to_string();
        assert!(validate_opencode_agents_output(&missing).is_err());

        for (action, effect, expected) in [
            ("shell", "allow", "shell"),
            ("shell", "deny", "shell"),
            ("edit", "allow", "edit"),
            ("external_directory", "ask", "external_directory"),
            ("read", "deny", "does not permit 'read'"),
        ] {
            let mut agents = valid_agents();
            agents[0]["permissions"]
                .as_array_mut()
                .unwrap()
                .push(json!({"action": action,"resource":"*","effect":effect}));
            let error = validate_opencode_agents_output(&agents.to_string()).unwrap_err();
            assert!(error.to_string().contains(expected), "{error}");
        }
    }

    #[test]
    fn read_only_rules_need_complete_coverage_after_any_exception() {
        let mut rules = vec![("*", "*", "deny"), ("sh*", "git *", "ask")];
        assert!(!action_requires_effect(&rules, "shell", "ask"));
        rules.push(("shell", "*", "ask"));
        assert!(action_requires_effect(&rules, "shell", "ask"));
        rules.push(("sh*", "git *", "allow"));
        assert!(!action_requires_effect(&rules, "shell", "ask"));
        rules.push(("ed*", "src/*", "ask"));
        assert!(!action_requires_effect(&rules, "edit", "deny"));
        rules.push(("edit", "*", "deny"));
        assert!(action_requires_effect(&rules, "edit", "deny"));
        assert!(!action_requires_effect(&[], "edit", "deny"));
    }

    #[test]
    fn read_only_config_preserves_configured_primary_agent_and_denies_by_default() {
        let value: Value = serde_json::from_str(&opencode_readonly_config_content()).unwrap();
        assert!(value.get("default_agent").is_none());
        assert_eq!(
            value["agents"][OPENCODE_READONLY_AGENT]["mode"],
            json!("primary")
        );
        assert_eq!(value["permissions"], opencode_readonly_permissions());
    }
}
