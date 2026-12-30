use super::deps::*;
use super::*;
use crate::artifacts::StepUsageMetrics;
use crate::harness_output::BoundedTextTail;

mod idle;
mod messages;
pub(crate) use messages::CodexFinalMessageTracker;
mod params;
mod requests;
mod turn;
mod usage;

use messages::{append_stdout, parse_codex_app_json_output};
use turn::{CodexAppServerTurnResult, CodexTurnOutcome, codex_wall_deadline};
pub(crate) use usage::CodexUsageTracker;

pub(super) fn codex_turn_start_params(
    request: &HarnessRequest,
    thread_id: &str,
    input: Vec<Value>,
    approval: &approval::Resolution,
) -> Value {
    params::codex_turn_start_params(request, thread_id, input, approval)
}

pub(super) fn codex_thread_start_params(
    request: &HarnessRequest,
    approval: &approval::Resolution,
) -> Value {
    params::codex_thread_start_params(request, approval)
}

pub(super) fn codex_turn_input(request: &HarnessRequest) -> Result<Vec<Value>> {
    params::codex_turn_input(request)
}

#[cfg(test)]
pub(super) fn codex_strict_output_schema(schema: &Value) -> Value {
    params::codex_strict_output_schema(schema)
}

pub(super) async fn run_codex_app_server(mut request: HarnessRequest) -> Result<HarnessResponse> {
    let mut stdout = BoundedTextTail::default();
    let mut stderr = BoundedTextTail::default();
    request.prompt =
        super::common::prompt_with_attachment_manifest(&request, request.prompt.clone())?;
    let mut original_prompt = params::prompt_for_codex_app_server_log(&request)?;
    let deadline = codex_wall_deadline(request.timeout);
    let mut idle_recoveries = 0;
    let requested_options = request.options.clone();
    let mut retained_usage = (StepUsageMetrics::default(), Vec::new());

    loop {
        let CodexAppServerTurnResult {
            outcome,
            actual_invocation,
            usage,
            request_usage,
        } = turn::run_codex_app_server_turn(
            &mut request,
            &mut original_prompt,
            &mut stdout,
            &mut stderr,
            &mut idle_recoveries,
            deadline,
            retained_usage,
        )
        .await?;

        let text = match outcome {
            CodexTurnOutcome::Completed(text) => text,
            CodexTurnOutcome::UserQuestion(user_question) => {
                return Ok(HarnessResponse {
                    stdout: stdout.into_string(),
                    stderr: stderr.into_string(),
                    final_prompt: Some(request.prompt.clone()),
                    output: None,
                    user_question: Some(user_question),
                    actual_invocation,
                    usage,
                    request_usage,
                });
            }
            CodexTurnOutcome::RestartAppServer => {
                request.options = requested_options.clone();
                retained_usage = (usage, request_usage);
                continue;
            }
        };
        if stdout.as_str().trim().is_empty() && !text.trim().is_empty() {
            append_stdout(&request, &mut stdout, &text).await?;
            if !stdout.as_str().ends_with('\n') {
                append_stdout(&request, &mut stdout, "\n").await?;
            }
        }

        let output = match request.output_format {
            StepArtifactFormat::Json => {
                parse_codex_app_json_output(&text)?.map(HarnessOutput::Json)
            }
            StepArtifactFormat::Markdown => Some(HarnessOutput::Markdown(text.trim().to_owned())),
        };
        return Ok(HarnessResponse {
            stdout: stdout.into_string(),
            stderr: stderr.into_string(),
            final_prompt: Some(request.prompt.clone()),
            output,
            user_question: None,
            actual_invocation,
            usage,
            request_usage,
        });
    }
}
