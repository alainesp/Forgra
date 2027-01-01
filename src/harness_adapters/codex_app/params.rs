use super::super::common::prompt_with_requested_skill;
use super::super::deps::*;
use super::super::*;
use serde_json::json;

pub(in crate::harness_adapters) fn codex_turn_start_params(
    request: &HarnessRequest,
    thread_id: &str,
    input: Vec<Value>,
    approval: &super::super::approval::Resolution,
) -> Value {
    let mut params = json!({
        "threadId": thread_id,
        "input": input,
        "cwd": request.cwd.as_str(),
        "approvalPolicy": "on-request",
        "approvalsReviewer": approval.effective.reviewer(),
        "sandboxPolicy": codex_sandbox_policy(request, approval.sandbox),
    });
    if !request.execution.workspace.provider_defaults {
        crate::codex_app_server::effort::configure(
            &mut params,
            request.options.model.as_deref(),
            request.codex_effort(),
            codex_collaboration_mode_kind(request),
        );
    }
    if request.harness_role == Some(HarnessRole::Replan) {
        params["collaborationMode"]["settings"]["developer_instructions"] = json!(
            "Verify the supplied plan without restarting the interview. Ask only a genuinely blocking question. Return the complete revised plan in <proposed_plan> tags."
        );
    }
    params["serviceTier"] = request.options.codex_speed().wire_value();
    if request.output_format == StepArtifactFormat::Json {
        params["outputSchema"] = codex_strict_output_schema(&request.output_schema);
    }
    params
}

pub(in crate::harness_adapters) fn codex_thread_start_params(
    request: &HarnessRequest,
    approval: &super::super::approval::Resolution,
) -> Value {
    let mut params = json!({
        "cwd": request.cwd.as_str(),
        "approvalPolicy": "on-request",
        "approvalsReviewer": approval.effective.reviewer(),
        "sandbox": approval.sandbox.cli_value(),
        "ephemeral": !request.execution.workspace.retain_thread,
        "threadSource": "forgra",
    });
    if !request.execution.workspace.provider_defaults {
        crate::codex_app_server::effort::configure_thread(&mut params, request.codex_effort());
    }
    if let Some(model) = request.options.model.as_deref() {
        params["model"] = Value::String(model.to_owned());
    }
    params["serviceTier"] = request.options.codex_speed().wire_value();
    params
}

fn codex_collaboration_mode_kind(request: &HarnessRequest) -> &'static str {
    // Native plan mode is only for Markdown plan artifacts; JSON extraction
    // workflows must not enter it.
    if matches!(
        request.harness_role,
        Some(HarnessRole::WorkflowPlan | HarnessRole::Replan)
    ) && request.output_format == StepArtifactFormat::Markdown
    {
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
    append_user_input(
        &mut input,
        Some(&request.prompt),
        &request.image_attachments,
    );
    Ok(input)
}

pub(super) fn append_user_input(
    input: &mut Vec<Value>,
    text: Option<&str>,
    images: &[HarnessImageAttachment],
) {
    if let Some(text) = text {
        input.push(json!({"type": "text", "text": text, "text_elements": []}));
    }
    input.extend(images.iter().map(|attachment| {
        json!({
            "type": "localImage",
            "path": attachment.path.as_str(),
            "detail": null
        })
    }));
}

pub(super) fn prompt_for_codex_app_server_log(request: &HarnessRequest) -> Result<String> {
    if request.skill.is_some() {
        Ok(request.prompt.clone())
    } else {
        prompt_with_requested_skill(request)
    }
}

fn codex_sandbox_policy(request: &HarnessRequest, sandbox: CodexSandboxMode) -> Value {
    match sandbox {
        CodexSandboxMode::ReadOnly => json!({
            "type": "readOnly",
            "networkAccess": false
        }),
        CodexSandboxMode::WorkspaceWrite => json!({
            "type": "workspaceWrite",
            "writableRoots": codex_writable_roots(request),
            "networkAccess": false,
            "excludeTmpdirEnvVar": false,
            "excludeSlashTmp": false
        }),
        CodexSandboxMode::DangerFullAccess => json!({
            "type": "dangerFullAccess"
        }),
    }
}

pub(in crate::harness_adapters) fn codex_strict_output_schema(schema: &Value) -> Value {
    schema.clone()
}

fn codex_writable_roots(request: &HarnessRequest) -> Vec<String> {
    let root = codex_workspace_root(request);
    let mut roots = vec![root.as_str().to_owned()];
    for extra in &request.execution.workspace.extra_writable_roots {
        // Roots already covered by the primary writable root need no entry;
        // keeping the list to the verified root preserves approval checks.
        if !extra.starts_with(root) && !roots.contains(&extra.as_str().to_owned()) {
            roots.push(extra.as_str().to_owned());
        }
    }
    roots
}

pub(super) fn codex_workspace_root(request: &HarnessRequest) -> &Utf8Path {
    request
        .execution
        .workspace
        .workspace_writable_root
        .as_deref()
        .unwrap_or(request.cwd.as_path())
}
