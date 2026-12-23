use super::*;
use crate::{
    artifacts::TranscriptEvent, log_redaction::redact_secrets, workflows::types::StepArtifactFormat,
};
use anyhow::{Context, Result, ensure};

pub(super) async fn execute(request: HarnessRequest) -> Result<HarnessResponse> {
    let mut prompt = request.prompt.clone();
    if let Some(skill) = &request.skill {
        let source = request
            .skill_source
            .as_ref()
            .context("Muse requires a pinned skill source")?;
        ensure!(&source.name == skill, "Muse skill source mismatch");
        let contents = std::fs::read_to_string(&source.path)?;
        ensure!(
            crate::trust_store::sha256_hex(contents.as_bytes()) == source.content_sha256,
            "Pinned skill changed"
        );
        prompt = format!("Selected skill {skill}:\n{contents}\n\n{prompt}");
    }
    let (prompt, plan) = acp_workflow::workflow_prompt(&request, prompt)?;
    let result = crate::muse::execute(&request, &prompt, plan, None)
        .await
        .context(approval::ApprovalStop)?;
    let stdout = redact_secrets(&result.text);
    let output = if result.question.is_some() {
        None
    } else {
        if let Some(sender) = &request.execution.output.event_sender {
            let _ = sender.send(HarnessStreamEvent::SemanticTranscript {
                step_id: request.step_id.clone(),
                event: TranscriptEvent::Agent {
                    body: stdout.clone(),
                },
            });
        }
        match request.output_format {
            StepArtifactFormat::Markdown => Some(HarnessOutput::Markdown(result.text)),
            StepArtifactFormat::Json => {
                crate::acp::parse_json_output(&result.text).map(HarnessOutput::Json)
            }
        }
    };
    Ok(HarnessResponse {
        stdout,
        stderr: result.stderr,
        output,
        final_prompt: Some(prompt),
        user_question: result.question.map(Into::into),
        actual_invocation: Some(result.actual),
        usage: result.usage,
        request_usage: result.records,
    })
}
