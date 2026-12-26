use super::{
    ApprovalPolicy as Policy, CodexSandboxMode as Sandbox, HarnessOptions, HarnessRequest,
};
use anyhow::{Result, ensure};
use camino::Utf8Path;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, thiserror::Error)]
#[error(
    "Approval or submission could not be completed safely. Inspect the retained worktree and retry interactively in the TUI"
)]
pub(crate) struct ApprovalStop;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Resolution {
    pub requested: Policy,
    pub effective: Policy,
    pub sandbox: Sandbox,
    pub provider_setting: String,
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub review_blocked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_sandbox: Option<String>,
}

pub(crate) fn verify_workspace(root: &Utf8Path, cwd: &Utf8Path) -> Result<()> {
    let roots = crate::path_containment::ContainmentRoots::from_existing_dirs([(
        root,
        "implementation worktree",
    )])?;
    ensure!(cwd.is_dir(), "missing implementation directory");
    if cwd != root {
        roots.resolve_exact_relative_or_missing(
            root,
            cwd.strip_prefix(root)?,
            "implementation cwd",
        )?;
    }
    Ok(())
}

impl Resolution {
    pub fn workflow(request: &HarnessRequest) -> Self {
        let ws = &request.execution.workspace;
        Self::resolve(
            &request.options,
            Sandbox::from_permission(request.permission),
            ws.verified_implementation && !ws.diagnostic && !ws.explanation,
        )
    }

    pub fn resolve(options: &HarnessOptions, default: Sandbox, eligible: bool) -> Self {
        let requested = options.codex_approval_policy();
        let mut sandbox = options.effective_codex_sandbox(default);
        let mut effective = requested;
        let mut reasons = Vec::new();
        if requested == Policy::ProviderAuto {
            if sandbox == Sandbox::DangerFullAccess {
                sandbox = default;
                reasons.push("Ignored danger_full_access for Native Auto");
            }
            if default == Sandbox::ReadOnly {
                sandbox = default;
            }
            if !eligible || sandbox != Sandbox::WorkspaceWrite {
                effective = Policy::Auto;
                reasons.push(
                    "Native Auto restricted to writable implementation worktrees and normal chat",
                );
            }
        }
        Self {
            requested,
            effective,
            sandbox,
            review_blocked: false,
            provider_sandbox: None,
            provider_setting: effective.reviewer().into(),
            reason: (!reasons.is_empty()).then(|| reasons.join(". ")),
        }
    }

    pub fn apply(&self, options: &mut HarnessOptions) {
        if self.requested == Policy::ProviderAuto {
            options.approval_policy = Some(self.effective);
            options.codex_sandbox = Some(self.sandbox);
        }
    }

    pub fn fallback(&mut self, reason: &str) {
        self.effective = Policy::Auto;
        self.provider_setting = "user".into();
        self.add_reason(reason);
    }

    pub fn add_reason(&mut self, reason: &str) {
        self.reason = Some(match &self.reason {
            Some(prev) => format!("{prev}. {reason}"),
            None => reason.into(),
        });
    }

    pub fn notice(&self, acp: bool) -> String {
        self.notice_for_provider(acp, if acp { "Antigravity" } else { "Codex" })
    }

    pub fn notice_for_provider(&self, acp: bool, provider: &str) -> String {
        let mut text = format!(
            "Approval: {} ({}, {})",
            self.effective.display_label(),
            self.provider_setting,
            self.provider_sandbox
                .as_deref()
                .unwrap_or(self.sandbox.cli_value())
        );
        if let Some(reason) = &self.reason {
            text.push_str(&format!(". {reason}"));
        }
        if self.effective == Policy::ProviderAuto {
            if acp {
                text.push_str(&format!(
                    ". Warning: {provider} may approve operations outside the workspace, including edits to other repositories."
                ));
            } else {
                text.push_str(". Warning: Codex may approve operations outside the workspace.");
            }
        }
        text
    }
}

impl Policy {
    pub(crate) fn reviewer(self) -> &'static str {
        if self == Self::ProviderAuto {
            "auto_review"
        } else {
            "user"
        }
    }
}

fn same_path(value: &Value, expected: &Utf8Path) -> bool {
    value.as_str().is_some_and(|s| Utf8Path::new(s) == expected)
}

fn matching_workspace(response: &Value, params: &Value) -> bool {
    let Some(cwd) = params["cwd"].as_str().map(Utf8Path::new) else {
        return false;
    };
    matching_roots(response, cwd)
        && params
            .get("threadId")
            .is_none_or(|id| id == &response["thread"]["id"])
}

fn matching_roots(response: &Value, cwd: &Utf8Path) -> bool {
    response.get("cwd").is_none_or(|v| same_path(v, cwd))
        && response["thread"]
            .get("cwd")
            .is_none_or(|v| same_path(v, cwd))
        && response.get("runtimeWorkspaceRoots").is_none_or(|v| {
            v.as_array()
                .is_some_and(|roots| roots.len() == 1 && same_path(&roots[0], cwd))
        })
}

fn matching_writable_roots(roots: &Value, kind: &str, allowed: &[&Utf8Path]) -> bool {
    roots.as_array().is_some_and(|paths| {
        paths.iter().all(|path| {
            kind == "workspaceWrite" && allowed.iter().any(|root| same_path(path, root))
        })
    })
}

// Older thread/start replies omit some settings. Reject any reported
// permission or workspace that contradicts the interactive launch.
pub(crate) fn check_codex_chat(response: &Value, cwd: &Utf8Path, expected: Sandbox) -> Result<()> {
    let kind = sandbox_kind(expected.cli_value());
    let compatible = response.get("sandbox").is_none_or(|sandbox| {
        sandbox["type"] == kind
            && (expected == Sandbox::DangerFullAccess
                || sandbox.get("networkAccess").is_none_or(|v| v == false)
                    && sandbox
                        .get("writableRoots")
                        .is_none_or(|roots| matching_writable_roots(roots, kind, &[cwd])))
    });
    ensure!(
        matching_roots(response, cwd)
            && response
                .get("approvalPolicy")
                .is_none_or(|p| p == "on-request")
            && compatible,
        "Codex returned different chat permissions. No prompt submitted."
    );
    Ok(())
}

fn sandbox_kind(sandbox: &str) -> &'static str {
    match sandbox {
        "workspace-write" => "workspaceWrite",
        "read-only" => "readOnly",
        "danger-full-access" => "dangerFullAccess",
        _ => "",
    }
}

fn confirmed(response: &Value, params: &Value, root: &Utf8Path) -> bool {
    let sandbox = &response["sandbox"];
    let kind = sandbox_kind(params["sandbox"].as_str().unwrap_or_default());
    let Some(cwd) = response["cwd"].as_str().map(Utf8Path::new) else {
        return false;
    };
    response["thread"]["id"]
        .as_str()
        .is_some_and(|id| !id.trim().is_empty())
        && response["approvalPolicy"] == params["approvalPolicy"]
        && response["approvalsReviewer"] == params["approvalsReviewer"]
        && response.get("runtimeWorkspaceRoots").is_some()
        && matching_workspace(response, params)
        && matches!(kind, "workspaceWrite" | "readOnly")
        && sandbox["type"] == kind
        && sandbox["networkAccess"] == false
        && (kind == "readOnly" && sandbox.get("writableRoots").is_none()
            || matching_writable_roots(&sandbox["writableRoots"], kind, &[cwd, root]))
}

pub(crate) async fn open_codex(
    client: &mut crate::codex_process_pool::CodexPooledClient,
    mut params: Value,
    root: &Utf8Path,
    approval: &mut Resolution,
    timeout: std::time::Duration,
) -> Result<Value> {
    let resume = params.get("threadId").is_some();
    let native_requested = approval.requested == Policy::ProviderAuto;
    let mut reused = resume
        && client.checkout_kind() == crate::codex_process_pool::CodexProcessCheckoutKind::Reused;
    loop {
        params["approvalsReviewer"] = Value::from(approval.effective.reviewer());
        let result = if resume {
            client.thread_resume(params.clone(), timeout).await
        } else {
            client.thread_start(params.clone(), timeout).await
        };
        if let Ok(response) = &result {
            if resume || native_requested {
                ensure!(
                    matching_workspace(response, &params),
                    "Codex returned a different workspace or thread"
                );
            }
            // A loaded thread can ignore resume overrides. Reopen the same
            // persisted thread once on a fresh worker before sending any input.
            let stale = if resume {
                response["approvalsReviewer"] != params["approvalsReviewer"]
                    || response["approvalPolicy"] != params["approvalPolicy"]
                    || response["sandbox"]["type"]
                        != sandbox_kind(params["sandbox"].as_str().unwrap_or_default())
            } else {
                response
                    .get("approvalsReviewer")
                    .is_some_and(|v| v != &params["approvalsReviewer"])
            };
            if reused && stale {
                client.restart().await?;
                reused = false;
                continue;
            }
            if !native_requested {
                ensure!(!stale, "Codex did not restore user review and sandbox");
                approval.provider_sandbox = response["sandbox"]["type"].as_str().map(str::to_owned);
                return result;
            }
            if confirmed(response, &params, root) {
                approval.provider_sandbox = Some(approval.sandbox.cli_value().into());
                return result;
            }
        }
        if approval.effective != Policy::ProviderAuto {
            result?;
            anyhow::bail!(
                "Codex did not confirm user review, workspace and safe sandbox. No prompt submitted"
            );
        }
        // No turn has been submitted. Change only the reviewer, never the sandbox.
        approval.fallback("Codex could not confirm Native Auto. Using Conservative Auto");
        if client.is_poisoned() || resume && result.is_ok() {
            client.restart().await?;
            reused = false;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interactive_permissions_reject_conflicting_codex_roots() {
        use serde_json::json;
        let cwd = Utf8Path::new("chat");
        let check = |response| check_codex_chat(&response, cwd, Sandbox::WorkspaceWrite);
        assert!(check(json!({"thread":{"id":"saved"}})).is_ok());
        assert!(check(json!({"sandbox":{"type":"workspaceWrite","writableRoots":[cwd]}})).is_ok());
        for response in [
            json!({"runtimeWorkspaceRoots":["elsewhere"]}),
            json!({"thread":{"cwd":"elsewhere"}}),
            json!({"sandbox":{"type":"workspaceWrite","writableRoots":[cwd, "elsewhere"]}}),
            json!({"sandbox":{"type":"dangerFullAccess"}}),
            json!({"approvalPolicy":"never"}),
        ] {
            assert!(check(response).is_err());
        }
    }

    #[test]
    fn native_approval_requires_matching_workspace_and_sandbox() {
        use serde_json::json;
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let cwd = root.join("sub");
        std::fs::create_dir(&cwd).unwrap();
        verify_workspace(&root, &cwd).unwrap();
        assert!(verify_workspace(&cwd, &root).is_err());
        let params = json!({"threadId":"t","cwd":cwd,"approvalPolicy":"on-request","approvalsReviewer":"auto_review","sandbox":"workspace-write"});
        let response = json!({"thread":{"id":"t","cwd":cwd},"cwd":cwd,"runtimeWorkspaceRoots":[cwd],"approvalPolicy":"on-request","approvalsReviewer":"auto_review","sandbox":{"type":"workspaceWrite","networkAccess":false,"writableRoots":[root]}});
        assert!(confirmed(&response, &params, &root));
        let mut missing = response.clone();
        missing
            .as_object_mut()
            .unwrap()
            .remove("runtimeWorkspaceRoots");
        assert!(!confirmed(&missing, &params, &root));
        let mut normalized = params.clone();
        normalized["cwd"] = json!(format!("{}/", cwd.as_str().replace('\\', "/")));
        assert!(confirmed(&response, &normalized, &root.join("")));
        for (key, bad) in [
            ("/thread/id", json!("other")),
            ("/cwd", json!(root)),
            ("/thread/cwd", json!(root)),
            ("/runtimeWorkspaceRoots", json!([cwd, root.parent()])),
            ("/runtimeWorkspaceRoots", json!([])),
            ("/runtimeWorkspaceRoots", json!([root])),
            ("/runtimeWorkspaceRoots", Value::Null),
            ("/approvalPolicy", json!("never")),
            ("/approvalsReviewer", Value::Null),
            ("/sandbox/type", json!("dangerFullAccess")),
            ("/sandbox/networkAccess", json!(true)),
            ("/sandbox/writableRoots", json!([root, root.parent()])),
        ] {
            let mut altered = response.clone();
            *altered.pointer_mut(key).unwrap() = bad;
            assert!(!confirmed(&altered, &params, &root), "{key}");
        }
    }

    #[test]
    fn native_approval_only_writable_verified_contexts_allow_native() {
        for policy in [
            Policy::AskUser,
            Policy::Auto,
            Policy::ProviderAuto,
            Policy::FullAccess,
        ] {
            for eligible in [true, false] {
                for sandbox in [
                    Sandbox::ReadOnly,
                    Sandbox::WorkspaceWrite,
                    Sandbox::DangerFullAccess,
                ] {
                    let options = HarnessOptions {
                        approval_policy: Some(policy),
                        codex_sandbox: Some(sandbox),
                        ..Default::default()
                    };
                    let r = Resolution::resolve(&options, Sandbox::WorkspaceWrite, eligible);
                    assert_eq!(r.requested, policy);
                    assert_eq!(
                        r.effective,
                        if policy == Policy::ProviderAuto
                            && (!eligible || sandbox == Sandbox::ReadOnly)
                        {
                            Policy::Auto
                        } else {
                            policy
                        }
                    );
                    if policy == Policy::ProviderAuto {
                        assert_ne!(r.sandbox, Sandbox::DangerFullAccess);
                    }
                    assert_eq!(serde_json::to_value(policy).unwrap(), policy.config_value());
                }
            }
        }
    }
}
