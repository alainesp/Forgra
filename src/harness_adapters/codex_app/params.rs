use super::super::common::prompt_with_requested_skill;
use super::super::deps::*;
use super::super::*;
use serde_json::json;

pub(in crate::harness_adapters) fn codex_turn_start_params(
    request: &HarnessRequest,
    thread_id: &str,
    input: Vec<Value>,
) -> Value {
    let mut params = json!({
        "threadId": thread_id,
        "input": input,
        "cwd": request.cwd.as_str(),
        "approvalPolicy": if request.harness_role == Some(HarnessRole::Fast) { "never" } else { "on-request" },
        "approvalsReviewer": "user",
        "sandboxPolicy": codex_sandbox_policy(request),
        "reasoningEffort": codex_effort(request),
        "collaborationMode": codex_collaboration_mode(request),
    });
    if let Some(model) = request.options.model.as_deref() {
        params["model"] = Value::String(model.to_owned());
    }
    apply_codex_service_tier(&mut params, request.options.codex_service_tier);
    if request.output_format == StepArtifactFormat::Json {
        params["outputSchema"] = codex_strict_output_schema(&request.output_schema);
    }
    params
}

pub(in crate::harness_adapters) fn codex_thread_start_params(request: &HarnessRequest) -> Value {
    let mut params = json!({
        "cwd": request.cwd.as_str(),
        "approvalPolicy": if request.harness_role == Some(HarnessRole::Fast) { "never" } else { "on-request" },
        "approvalsReviewer": "user",
        "sandbox": codex_sandbox(request),
        "ephemeral": request.execution.workspace.review_session_file.is_none(),
        "threadSource": "forgra",
        "reasoningEffort": codex_effort(request),
        "config": {
            "collaborationMode": codex_collaboration_mode(request)
        }
    });
    if let Some(model) = request.options.model.as_deref() {
        params["model"] = Value::String(model.to_owned());
    }
    apply_codex_service_tier(&mut params, request.options.codex_service_tier);
    params
}

fn apply_codex_service_tier(params: &mut Value, tier: Option<CodexServiceTierOverride>) {
    match tier {
        None | Some(CodexServiceTierOverride::CodexDefault) => {}
        Some(CodexServiceTierOverride::Standard) => params["serviceTier"] = Value::Null,
        Some(CodexServiceTierOverride::Fast) => {
            params["serviceTier"] = Value::String("fast".to_owned());
        }
    }
}

fn codex_collaboration_mode(request: &HarnessRequest) -> Value {
    json!({
        "mode": codex_collaboration_mode_kind(request),
        "settings": {
            "model": request.options.model.as_deref().unwrap_or(""),
            "reasoning_effort": codex_effort(request),
            "developer_instructions": null
        }
    })
}

fn codex_collaboration_mode_kind(request: &HarnessRequest) -> &'static str {
    if request.harness_role == Some(HarnessRole::WorkflowPlan) {
        "plan"
    } else {
        "default"
    }
}

pub(in crate::harness_adapters) fn codex_turn_input(
    request: &HarnessRequest,
) -> Result<Vec<Value>> {
    let mut input = Vec::new();
    if let Some(skill) = request.skill.as_deref() {
        let source = request
            .skill_source
            .as_ref()
            .ok_or_else(|| anyhow!("selected skill '{skill}' has no pinned source"))?;
        if source.name != skill {
            bail!(
                "selected skill '{skill}' does not match pinned source skill '{}'",
                source.name
            );
        }
        source.verify()?;
        input.push(json!({
            "type": "skill",
            "name": source.name,
            "path": source.path.as_str()
        }));
    }
    input.push(json!({
        "type": "text",
        "text": request.prompt,
        "text_elements": []
    }));
    input.extend(request.image_attachments.iter().map(|attachment| {
        json!({
            "type": "localImage",
            "path": attachment.path.as_str(),
            "detail": null
        })
    }));
    Ok(input)
}

pub(super) fn prompt_for_codex_app_server_log(request: &HarnessRequest) -> Result<String> {
    if request.skill.is_some() {
        Ok(request.prompt.clone())
    } else {
        prompt_with_requested_skill(request)
    }
}

fn codex_sandbox_policy(request: &HarnessRequest) -> Value {
    match codex_sandbox_mode(request) {
        CodexSandboxMode::ReadOnly => json!({
            "type": "readOnly",
            "networkAccess": false
        }),
        CodexSandboxMode::WorkspaceWrite => json!({
            "type": "workspaceWrite",
            "writableRoots": [codex_workspace_root(request).as_str()],
            "networkAccess": false,
            "excludeTmpdirEnvVar": false,
            "excludeSlashTmp": false
        }),
        CodexSandboxMode::DangerFullAccess => json!({
            "type": "dangerFullAccess"
        }),
    }
}

fn codex_effort(request: &HarnessRequest) -> &str {
    request.codex_effort()
}

fn codex_sandbox_mode(request: &HarnessRequest) -> CodexSandboxMode {
    request.codex_sandbox_mode()
}

fn codex_sandbox(request: &HarnessRequest) -> &'static str {
    request.codex_sandbox_cli_value()
}

pub(in crate::harness_adapters) fn codex_strict_output_schema(schema: &Value) -> Value {
    schema.clone()
}

pub(super) fn codex_workspace_root(request: &HarnessRequest) -> &Utf8Path {
    request
        .execution
        .workspace
        .workspace_writable_root
        .as_deref()
        .unwrap_or(request.cwd.as_path())
}
