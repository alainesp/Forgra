use super::*;
use crate::workflows::types::HarnessKind;
use std::path::PathBuf;

pub(crate) const OPENCODE_READONLY_AGENT: &str = "forgra-readonly";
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

pub(crate) fn launch_spec(provider: Provider, turn: &Turn<'_>) -> Result<LaunchSpec> {
    let mut env = Vec::new();
    let args = match provider {
        Provider::Claude => bail!("Claude requires scoped launch"),
        Provider::Antigravity => {
            let full_access = turn.approval.effective.is_full_access();
            let sandbox =
                !full_access && (turn.read_only || turn.approval.effective.is_provider_auto());
            antigravity_command_args(full_access, sandbox)
        }
        Provider::Copilot => return super::copilot::launch(turn),
        Provider::OpenCode => {
            env.push(("OPENCODE_DISABLE_AUTOUPDATE".to_owned(), "true".to_owned()));
            if turn.read_only {
                env.push((
                    "OPENCODE_CONFIG_CONTENT".to_owned(),
                    opencode_readonly_config_content(),
                ));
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

#[cfg(test)]
mod tests {
    use super::*;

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
