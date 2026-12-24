use crate::{
    artifacts::write_json,
    harness_adapters::{ApprovalPolicy, HarnessRequest},
    trust_store::{lock_trust, read_optional_trust, sha256_hex, trust_path},
    workflows::types::{HarnessKind, HarnessRole, PermissionPosture, StepMode},
};
use anyhow::{Context, Result, ensure};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub(crate) enum Action {
    Inspect,
    Grant,
    Revoke,
}
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub(crate) enum Scope {
    Workspace,
    WorkflowFullAccess,
    Chat,
    ChatFullAccess,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub(crate) struct Grants {
    version: u8,
    root: Utf8PathBuf,
    workspace: bool,
    chat: bool,
    chat_full_access: bool,
    workflow_full_access: BTreeMap<String, String>,
}

fn read(root: &Utf8Path, path: &Utf8Path) -> Result<Grants> {
    let record = read_optional_trust::<Grants>(path)?.unwrap_or_else(|| Grants {
        version: 1,
        root: root.to_owned(),
        ..Default::default()
    });
    ensure!(
        record.version == 1 && record.root == root,
        "Invalid Muse trust record at {path}"
    );
    Ok(record)
}

fn profiles(
    root: &Utf8Path,
    cfg: &crate::harness_config::ForgraConfig,
) -> Result<BTreeMap<String, String>> {
    let mut profiles = BTreeMap::new();
    for (name, profile) in &cfg.harness_profiles {
        if profile.harness == HarnessKind::Muse
            && profile.approval_policy == Some(ApprovalPolicy::FullAccess)
        {
            let roles: Vec<_> = cfg
                .roles
                .iter()
                .filter(|(role, p)| **role != HarnessRole::Classification && *p == name)
                .map(|(role, _)| role)
                .collect();
            if !roles.is_empty() {
                profiles.insert(
                    name.clone(),
                    sha256_hex(&serde_json::to_vec(&(root, name, profile, roles))?),
                );
            }
        }
    }
    Ok(profiles)
}

impl Scope {
    pub(crate) const ALL: [Self; 4] = [
        Self::Workspace,
        Self::WorkflowFullAccess,
        Self::Chat,
        Self::ChatFullAccess,
    ];
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Workspace => "Trusted workspace (instructions, skills, integrations)",
            Self::WorkflowFullAccess => "Full Access for mapped workflow profiles",
            Self::Chat => "Writable chat",
            Self::ChatFullAccess => "Full Access chat",
        }
    }
}
impl Grants {
    pub(crate) fn enabled(&self, scope: Scope) -> bool {
        match scope {
            Scope::Workspace => self.workspace,
            Scope::WorkflowFullAccess => !self.workflow_full_access.is_empty(),
            Scope::Chat => self.chat,
            Scope::ChatFullAccess => self.chat_full_access,
        }
    }
}

pub(crate) fn status(root: &Utf8Path) -> Result<(String, bool)> {
    let grants = update(root, Action::Inspect, None)?;
    let cfg = crate::runtime_config::load_validated_forgra_config(&grants.root)?;
    let current = profiles(&grants.root, &cfg)?;
    let ready = current
        .iter()
        .all(|(k, v)| grants.workflow_full_access.get(k) == Some(v));
    Ok((
        format!(
            "workspace trust {}, writable chat {}, Full Access chat {}, workflow Full Access {}",
            grants.workspace,
            grants.chat,
            grants.chat_full_access,
            if current.is_empty() {
                "not configured"
            } else if ready {
                "granted"
            } else {
                "missing or stale"
            }
        ),
        ready && grants.chat,
    ))
}

pub(crate) fn update(root: &Utf8Path, action: Action, scope: Option<Scope>) -> Result<Grants> {
    // Use Git's spelling for both sides of the serialized grant fingerprint.
    let repo = crate::git::GitRepo::require(root)?;
    let root = &repo.root;
    let path = trust_path(root, HarnessKind::Muse)?;
    if matches!(action, Action::Inspect) {
        return read(root, &path);
    }
    let _guard = lock_trust(&path, "Muse")?;
    let mut record = read(root, &path)?;
    let grant = matches!(action, Action::Grant);
    match scope.context("Specify a Muse trust scope")? {
        Scope::Workspace => record.workspace = grant,
        Scope::Chat => record.chat = grant,
        Scope::ChatFullAccess => record.chat_full_access = grant,
        Scope::WorkflowFullAccess => {
            record.workflow_full_access = if grant {
                let cfg = crate::runtime_config::load_validated_forgra_config(root)?;
                let active = profiles(root, &cfg)?;
                ensure!(!active.is_empty(), "No mapped Muse Full Access profiles");
                active
            } else {
                BTreeMap::new()
            };
        }
    }
    write_json(path, &record)?;
    Ok(record)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Policy {
    pub write: bool,
    pub shell: bool,
    pub trusted: bool,
    pub mode: String,
    pub requested: Option<ApprovalPolicy>,
}

impl Policy {
    pub fn audit(&self) -> crate::harness_adapters::approval::Resolution {
        use crate::harness_adapters::CodexSandboxMode;
        let requested = self.requested.unwrap_or(if self.write {
            ApprovalPolicy::ProviderAuto
        } else {
            ApprovalPolicy::Auto
        });
        let effective = if self.write || requested == ApprovalPolicy::AskUser {
            requested
        } else {
            ApprovalPolicy::Auto
        };
        crate::harness_adapters::approval::Resolution {
            requested,
            effective,
            provider_setting: self.mode.clone(),
            sandbox: if self.write {
                CodexSandboxMode::WorkspaceWrite
            } else {
                CodexSandboxMode::ReadOnly
            },
            provider_sandbox: Some(format!(
                "Muse OS sandbox, writes {}, shell {}, workspace trust {}",
                self.write, self.shell, self.trusted
            )),
            review_blocked: false,
            reason: self.shell.then(|| {
                "Muse may run locally permitted commands that change files without a dialog".into()
            }),
        }
    }
}

pub(crate) fn resolve(req: &HarnessRequest, chat: bool) -> Result<Policy> {
    use HarnessRole::*;
    let ws = &req.execution.workspace;
    let review = matches!(
        req.harness_role,
        Some(WorkflowReview | ReviewXHigh | ReviewHigh | ReviewMedium | ReviewLow)
    ) && (chat || req.step_id == "review")
        && !ws.explanation
        && !ws.diagnostic;
    let write = req.mode == StepMode::Mutating
        && req.permission == PermissionPosture::WorkspaceWrite
        && !ws.explanation
        && !ws.diagnostic
        && matches!(
            req.harness_role,
            Some(
                WorkflowImplement
                    | ImplementLow
                    | ImplementMedium
                    | ImplementHigh
                    | ImplementXHigh
                    | ConflictResolution
                    | Refactor
            )
        );
    let requested = req.options.approval_policy;
    let mut policy = Policy {
        write,
        shell: write || review,
        trusted: false,
        mode: "promptUnmatched".into(),
        requested,
    };
    if !write {
        return Ok(policy);
    }
    let root = ws
        .catalog_root
        .as_deref()
        .context("Muse write requires a configuration repository")?;
    let repo = crate::git::GitRepo::require(root)?;
    let root = &repo.root;
    let grants = read(root, &trust_path(root, HarnessKind::Muse)?)?;
    policy.trusted = grants.workspace;
    let full = requested == Some(ApprovalPolicy::FullAccess);
    if chat {
        ensure!(
            if full {
                grants.chat_full_access
            } else {
                grants.chat
            },
            "Muse chat requires explicit consent. Run forgra trust muse grant {} in the target repository",
            if full { "chat-full-access" } else { "chat" }
        );
    } else if full {
        let cfg = crate::runtime_config::load_validated_forgra_config(root)?;
        let role = req
            .harness_role
            .context("Missing Muse role")?
            .manual_profile();
        let name = cfg.roles.get(&role).context("Missing Muse role mapping")?;
        let current = profiles(root, &cfg)?;
        ensure!(
            req.harness.real_kind() == HarnessKind::Muse
                && cfg.harness_profiles.get(name).is_some_and(
                    |p| p.harness == HarnessKind::Muse && p.harness_options() == req.options
                )
                && current.contains_key(name)
                && grants.workflow_full_access.get(name) == current.get(name),
            "Muse Full Access profile is untrusted or stale. Run forgra trust muse grant workflow-full-access"
        );
    }
    policy.mode = match requested {
        Some(ApprovalPolicy::FullAccess) => "allowAll",
        Some(ApprovalPolicy::Auto | ApprovalPolicy::AskUser) => "promptUnmatched",
        _ => "onRequest",
    }
    .into();
    Ok(policy)
}
