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
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum Scope {
    Workspace,
    WorkflowFullAccess,
    /// Run approved Full Access workflow shells as the Windows user without filesystem or network isolation.
    WindowsUnsandboxedWorkflow,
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
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    windows_unsandboxed_workflow: BTreeMap<String, String>,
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Profiles {
    fingerprints: BTreeMap<String, String>,
    roles: BTreeMap<String, Vec<HarnessRole>>,
}

fn profiles(root: &Utf8Path, cfg: &crate::harness_config::ForgraConfig) -> Result<Profiles> {
    let mut profiles = Profiles::default();
    for (name, profile) in &cfg.harness_profiles {
        if profile.harness == HarnessKind::Muse
            && profile.approval_policy == Some(ApprovalPolicy::FullAccess)
        {
            let roles: Vec<_> = cfg
                .roles
                .iter()
                .filter(|(role, p)| **role != HarnessRole::Classification && *p == name)
                .map(|(role, _)| *role)
                .collect();
            if !roles.is_empty() {
                profiles.fingerprints.insert(
                    name.clone(),
                    sha256_hex(&serde_json::to_vec(&(root, name, profile, &roles))?),
                );
                profiles.roles.insert(name.clone(), roles);
            }
        }
    }
    Ok(profiles)
}

impl Scope {
    // Keep disabling the Windows sandbox an explicit CLI-only action.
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
            Self::WindowsUnsandboxedWorkflow => "Windows workflow shells without sandbox",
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
            Scope::WindowsUnsandboxedWorkflow => !self.windows_unsandboxed_workflow.is_empty(),
            Scope::Chat => self.chat,
            Scope::ChatFullAccess => self.chat_full_access,
        }
    }
}

fn chat_scope(full: bool) -> Scope {
    if full {
        Scope::ChatFullAccess
    } else {
        Scope::Chat
    }
}

pub(crate) fn chat_grants(root: &Utf8Path, full: bool) -> Result<(bool, bool)> {
    let grants = read(root, &trust_path(root, HarnessKind::Muse)?)?;
    Ok((grants.enabled(chat_scope(full)), grants.workspace))
}

pub(crate) fn status(root: &Utf8Path) -> Result<(String, bool)> {
    let grants = update(root, Action::Inspect, None)?;
    let cfg = crate::runtime_config::load_validated_forgra_config(&grants.root)?;
    let current = profiles(&grants.root, &cfg)?.fingerprints;
    let ready = current
        .iter()
        .all(|(k, v)| grants.workflow_full_access.get(k) == Some(v));
    Ok((
        format!(
            "workspace trust {}, writable chat {}, Full Access chat {}, workflow Full Access {}, Windows unsandboxed workflow profiles {:?}",
            grants.workspace,
            grants.chat,
            grants.chat_full_access,
            if current.is_empty() {
                "not configured"
            } else if ready {
                "granted"
            } else {
                "missing or stale"
            },
            grants
                .windows_unsandboxed_workflow
                .keys()
                .collect::<Vec<_>>()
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
    apply(root, &path, action, scope, None)
}

fn apply(
    root: &Utf8Path,
    path: &Utf8Path,
    action: Action,
    scope: Option<Scope>,
    checked: Option<(&HarnessRequest, &Consent)>,
) -> Result<Grants> {
    let mut record = read(root, path)?;
    if let Some((req, expected)) = checked {
        let (_, current) = inspect(req, expected.scope != Scope::WorkflowFullAccess)?;
        let (current, granted) = current.context("Muse permission no longer applicable")?;
        ensure!(
            &current == expected,
            "Muse permission changed. Launch again to review it."
        );
        if expected.scope != Scope::WorkflowFullAccess {
            crate::runtime_config::load_validated_forgra_config(root)?;
        }
        if granted
            && (expected.scope != Scope::WorkflowFullAccess
                || record.workflow_full_access == expected.profiles.fingerprints)
        {
            return Ok(record);
        }
        ensure!(
            !req.execution.control.cancellation_token.is_cancelled(),
            "Muse launch cancelled"
        );
    }
    let grant = matches!(action, Action::Grant);
    match scope.context("Specify a Muse trust scope")? {
        Scope::Workspace => record.workspace = grant,
        Scope::Chat => record.chat = grant,
        Scope::ChatFullAccess => record.chat_full_access = grant,
        Scope::WindowsUnsandboxedWorkflow => {
            record.windows_unsandboxed_workflow = if grant {
                ensure!(cfg!(windows), "This grant requires Windows");
                let cfg = crate::runtime_config::load_validated_forgra_config(root)?;
                let active = profiles(root, &cfg)?.fingerprints;
                ensure!(
                    !active.is_empty() && active == record.workflow_full_access,
                    "Grant workflow-full-access for the current Muse profiles first"
                );
                active
            } else {
                BTreeMap::new()
            };
        }
        Scope::WorkflowFullAccess => {
            record.workflow_full_access = if let Some((_, expected)) = checked {
                expected.profiles.fingerprints.clone()
            } else if grant {
                let cfg = crate::runtime_config::load_validated_forgra_config(root)?;
                let active = profiles(root, &cfg)?.fingerprints;
                ensure!(!active.is_empty(), "No mapped Muse Full Access profiles");
                active
            } else {
                BTreeMap::new()
            };
        }
    }
    // Revoking or replacing Full Access must not revive an older sandbox exception.
    record
        .windows_unsandboxed_workflow
        .retain(|name, hash| record.workflow_full_access.get(name) == Some(hash));
    write_json(path, &record)?;
    Ok(record)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Policy {
    pub write: bool,
    pub shell: bool,
    pub trusted: bool,
    #[serde(default)]
    pub unsandboxed: bool,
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
            sandbox: if self.unsandboxed {
                CodexSandboxMode::DangerFullAccess
            } else if self.write {
                CodexSandboxMode::WorkspaceWrite
            } else {
                CodexSandboxMode::ReadOnly
            },
            provider_sandbox: Some(format!(
                "Muse OS sandbox{}, writes {}, shell {}, workspace trust {}",
                if self.unsandboxed { " disabled" } else { "" },
                self.write,
                self.shell,
                self.trusted
            )),
            review_blocked: false,
            reason: self.shell.then(|| {
                "Muse may run locally permitted commands that change files without a dialog".into()
            }),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Consent {
    root: Utf8PathBuf,
    path: Utf8PathBuf,
    scope: Scope,
    policy: Policy,
    role: HarnessRole,
    options: crate::harness_adapters::HarnessOptions,
    profile: Option<String>,
    profiles: Profiles,
}

impl Consent {
    fn command(&self) -> &'static str {
        match self.scope {
            Scope::Chat => "chat",
            Scope::ChatFullAccess => "chat-full-access",
            Scope::WorkflowFullAccess => "workflow-full-access",
            Scope::Workspace | Scope::WindowsUnsandboxedWorkflow => unreachable!(),
        }
    }

    pub(crate) fn question(&self) -> crate::harness_adapters::HarnessUserQuestion {
        let safe = |s: &str| crate::log_redaction::redact_secrets(s).replace(char::is_control, " ");
        let mut question = format!(
            "Muse repository permission\n{}\n{} ({})\nMuse can write files and run shell commands.",
            safe(self.root.as_str()),
            self.scope.label(),
            self.command()
        );
        if self.scope != Scope::Chat {
            question.push_str("\nFull Access allows tools without further approval.");
        }
        if let Some(name) = &self.profile {
            question.push_str(&format!(
                "\nRequested by {} using {}. Covered profiles:",
                crate::harness_config::role_id(self.role),
                safe(name)
            ));
            for (name, roles) in &self.profiles.roles {
                let roles = roles
                    .iter()
                    .copied()
                    .map(crate::harness_config::role_id)
                    .collect::<Vec<_>>()
                    .join(", ");
                question.push_str(&format!("\n{} — {roles}", safe(name)));
            }
        }
        let workspace = if self.policy.trusted {
            "enabled"
        } else {
            "disabled"
        };
        question.push_str(&format!(
            "\nWorkspace trust stays {workspace} and is independent.\nSaved for this repository. Revoke in Settings or run\nforgra trust muse revoke {}",
            self.command()
        ));
        Self::confirmation(question, "Grant permission")
    }

    pub(crate) fn confirmation(
        mut question: String,
        action: &str,
    ) -> crate::harness_adapters::HarnessUserQuestion {
        use crate::harness_adapters::{HarnessQuestionKind, HarnessUserQuestion};
        use crate::workflows::types::UserQuestionOption;
        crate::acp::tag_question_request(&mut question);
        HarnessUserQuestion {
            question,
            kind: HarnessQuestionKind::MuseConsent,
            explain: None,
            restored_indices: vec![1],
            options: [action, "Cancel"]
                .into_iter()
                .map(|label| UserQuestionOption {
                    label: label.into(),
                    description: String::new(),
                    recommended: false,
                })
                .collect(),
        }
    }

    pub(crate) fn grant(self, req: &HarnessRequest) -> Result<()> {
        let _guard = lock_trust(&self.path, "Muse")?;
        apply(
            &self.root,
            &self.path,
            Action::Grant,
            Some(self.scope),
            Some((req, &self)),
        )?;
        ensure!(
            resolve(req, self.scope != Scope::WorkflowFullAccess)? == self.policy,
            "Muse authorization changed"
        );
        Ok(())
    }
}

pub(crate) fn missing(req: &HarnessRequest, chat: bool) -> Result<Option<Consent>> {
    let Some((request, false)) = inspect(req, chat)?.1 else {
        return Ok(None);
    };
    if chat {
        crate::runtime_config::load_validated_forgra_config(&request.root)?;
    }
    Ok(Some(request))
}

pub(crate) fn resolve(req: &HarnessRequest, chat: bool) -> Result<Policy> {
    let (policy, decision) = inspect(req, chat)?;
    if let Some((request, false)) = decision {
        anyhow::bail!(
            "{}. Run forgra trust muse grant {} in the target repository",
            if chat {
                "Muse chat requires explicit consent"
            } else {
                "Muse Full Access profile is untrusted or stale"
            },
            request.command()
        );
    }
    Ok(policy)
}

fn inspect(req: &HarnessRequest, chat: bool) -> Result<(Policy, Option<(Consent, bool)>)> {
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
        unsandboxed: false,
        mode: "promptUnmatched".into(),
        requested,
    };
    if !write {
        return Ok((policy, None));
    }
    let root = ws
        .catalog_root
        .as_deref()
        .context("Muse write requires a configuration repository")?;
    let repo = crate::git::GitRepo::require(root)?;
    let root = &repo.root;
    let path = trust_path(root, HarnessKind::Muse)?;
    let grants = read(root, &path)?;
    policy.trusted = grants.workspace;
    let full = requested == Some(ApprovalPolicy::FullAccess);
    policy.mode = match requested {
        Some(ApprovalPolicy::FullAccess) => "allowAll",
        Some(ApprovalPolicy::Auto | ApprovalPolicy::AskUser) => "promptUnmatched",
        _ => "onRequest",
    }
    .into();
    if !chat && !full {
        return Ok((policy, None));
    }
    ensure!(
        req.harness.real_kind() == HarnessKind::Muse,
        "Expected Muse harness"
    );
    ensure!(
        req.options.opencode_agent.is_none()
            && req.options.codex_service_tier.is_none()
            && req.options.codex_sandbox.is_none(),
        "Remove incompatible provider options from the Muse request"
    );
    let role = req.harness_role.context("Missing Muse role")?;
    let (scope, profile, profiles, granted) = if chat {
        let scope = chat_scope(full);
        (scope, None, Profiles::default(), grants.enabled(scope))
    } else {
        let cfg = crate::runtime_config::load_validated_forgra_config(root)?;
        let name = cfg
            .roles
            .get(&role.manual_profile())
            .context("Missing Muse role mapping")?;
        let current = profiles(root, &cfg)?;
        ensure!(
            cfg.harness_profiles.get(name).is_some_and(
                |p| p.harness == HarnessKind::Muse && p.harness_options() == req.options
            ) && current.fingerprints.contains_key(name),
            "Muse Full Access options differ from the configured profile. Remove overrides or update the mapped Muse profile."
        );
        let fingerprint = &current.fingerprints[name];
        let granted = grants.workflow_full_access.get(name) == Some(fingerprint);
        policy.unsandboxed = cfg!(windows)
            && granted
            && grants.windows_unsandboxed_workflow.get(name) == Some(fingerprint);
        (
            Scope::WorkflowFullAccess,
            Some(name.clone()),
            current,
            granted,
        )
    };
    Ok((
        policy.clone(),
        Some((
            Consent {
                root: root.clone(),
                path,
                scope,
                policy,
                role,
                options: req.options.clone(),
                profile,
                profiles,
            },
            granted,
        )),
    ))
}
