use std::collections::BTreeSet;

use anyhow::{Context, Result, anyhow, bail};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::artifacts::validate_json;
use crate::harness_adapters::{HarnessAdapterMap, HarnessOutput, HarnessRequest, HarnessResponse};
use crate::prompt_catalog::{PromptCatalog, PromptValues};

pub const OUTPUT_CONTRACT_VERSION: u32 = 2;
const REJECTED_OUTPUT_END_LIMIT: usize = 16 * 1024;

#[derive(Debug, thiserror::Error)]
#[error("harness requested user input: {}", question.first.question)]
pub(crate) struct PendingHarnessQuestion {
    pub(crate) question: crate::harness_adapters::HarnessQuestionBatch,
    pub(crate) invocation: String,
}

pub struct StructuredExecution<T> {
    pub response: HarnessResponse,
    pub parsed: T,
}

/// Execute one direct V2 model contract with the same normalized schema for
/// transport and local validation, followed by semantic validation and at most
/// one bounded repair attempt.
pub async fn execute_direct_v2<T, F>(
    adapters: &HarnessAdapterMap,
    mut request: HarnessRequest,
    authoritative_prompt: &str,
    semantic_validate: F,
) -> Result<StructuredExecution<T>>
where
    T: DeserializeOwned,
    F: Fn(&T) -> Result<()>,
{
    request.output_schema = normalize_schema(request.output_schema.clone())?;
    let snapshot = request.execution.workspace.prompt_snapshot.clone();
    let mut repaired = false;
    loop {
        let response = adapters.execute(request.clone()).await?;
        if let Some(q) = response.user_question {
            return Err(PendingHarnessQuestion {
                question: q,
                invocation: request.step_id,
            }
            .into());
        }
        match validate_direct_response::<T, _>(
            &response,
            &request.output_schema,
            &semantic_validate,
        ) {
            Ok(parsed) => {
                return Ok(StructuredExecution { response, parsed });
            }
            Err(error) if !repaired => {
                repaired = true;
                let rejected_output = rejected_output_for_repair(&response);
                request.prompt = PromptCatalog::load_for_target(&request.cwd)?.render(
                    "callsite.task.invalid_json_retry",
                    snapshot.as_deref(),
                    &PromptValues::new()
                        .with("prompt", authoritative_prompt)
                        .with("validation_error", concise_validation_error(&error))
                        .with("previous_output", rejected_output)
                        .with(
                            "repair_instruction",
                            "Reply again with only valid JSON matching the unchanged schema.",
                        ),
                )?;
            }
            Err(error) => {
                return Err(error.context("structured output remained invalid after repair"));
            }
        }
    }
}

pub(crate) fn validate_direct_response<T, F>(
    response: &HarnessResponse,
    schema: &Value,
    semantic_validate: &F,
) -> Result<T>
where
    T: DeserializeOwned,
    F: Fn(&T) -> Result<()>,
{
    let output = response
        .output
        .as_ref()
        .and_then(HarnessOutput::json)
        .cloned()
        .ok_or_else(|| anyhow!("model call did not return structured JSON"))?;
    validate_json(&output, schema)?;
    let parsed = serde_json::from_value(output.clone())
        .with_context(|| "parsing structured output after schema validation")?;
    semantic_validate(&parsed)?;
    Ok(parsed)
}

fn concise_validation_error(error: &anyhow::Error) -> String {
    let rendered = format!("{error:#}");
    let first = rendered
        .lines()
        .next()
        .unwrap_or("structured output was invalid");
    truncate_utf8(first, 1_200)
}

fn rejected_output_for_repair(response: &HarnessResponse) -> String {
    let output = match response.output.as_ref() {
        Some(HarnessOutput::Json(value)) => serde_json::to_string_pretty(value)
            .unwrap_or_else(|_| "<JSON output could not be serialized>".to_owned()),
        Some(HarnessOutput::Markdown(value)) => value.clone(),
        None if !response.stdout.trim().is_empty() => response.stdout.clone(),
        None => "<no structured output returned>".to_owned(),
    };
    bounded_head_tail(&output, REJECTED_OUTPUT_END_LIMIT)
}

pub fn bounded_head_tail(value: &str, end_bytes: usize) -> String {
    if value.len() <= end_bytes.saturating_mul(2) {
        return value.to_owned();
    }
    let mut head_end = end_bytes.min(value.len());
    while !value.is_char_boundary(head_end) {
        head_end -= 1;
    }
    let mut tail_start = value.len().saturating_sub(end_bytes);
    while !value.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    format!(
        "{}\n\n[... omitted {} bytes of rejected output ...]\n\n{}",
        &value[..head_end],
        tail_start.saturating_sub(head_end),
        &value[tail_start..]
    )
}

fn truncate_utf8(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_owned();
    }
    let mut end = max_bytes;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &value[..end])
}

/// Convert a locally generated JSON Schema into the single strict V2 dialect
/// forwarded to every harness and used for local response validation.
pub fn normalize_schema(schema: Value) -> Result<Value> {
    let definitions = schema
        .get("$defs")
        .or_else(|| schema.get("definitions"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut resolving = BTreeSet::new();
    let mut normalized = normalize_node(schema, &definitions, &mut resolving, true)?;
    let object = normalized
        .as_object_mut()
        .ok_or_else(|| anyhow!("structured output schema root must be an object"))?;
    object.remove("$defs");
    object.remove("definitions");
    Ok(normalized)
}

fn normalize_node(
    mut node: Value,
    definitions: &Map<String, Value>,
    resolving: &mut BTreeSet<String>,
    root: bool,
) -> Result<Value> {
    if let Some(reference) = node.get("$ref").and_then(Value::as_str) {
        let name = reference
            .strip_prefix("#/$defs/")
            .or_else(|| reference.strip_prefix("#/definitions/"))
            .ok_or_else(|| {
                anyhow!("only local JSON Schema references are supported: {reference}")
            })?;
        if !resolving.insert(name.to_owned()) {
            bail!("recursive JSON Schema reference is unsupported: {reference}");
        }
        let target = definitions
            .get(name)
            .cloned()
            .ok_or_else(|| anyhow!("unresolved JSON Schema reference: {reference}"))?;
        let result = normalize_node(target, definitions, resolving, root);
        resolving.remove(name);
        return result;
    }

    let Some(object) = node.as_object_mut() else {
        return Ok(node);
    };

    for annotation in [
        "$schema",
        "$id",
        "default",
        "examples",
        "deprecated",
        "readOnly",
        "writeOnly",
        "description",
    ] {
        object.remove(annotation);
    }
    if !root {
        object.remove("title");
    }

    for keyword in ["anyOf", "oneOf", "allOf", "prefixItems"] {
        if let Some(values) = object.get_mut(keyword).and_then(Value::as_array_mut) {
            for value in values {
                *value = normalize_node(value.take(), definitions, resolving, false)?;
            }
        }
    }
    if let Some(items) = object.get_mut("items") {
        *items = normalize_node(items.take(), definitions, resolving, false)?;
    }

    let is_object = object.contains_key("properties")
        || object.get("type").and_then(Value::as_str) == Some("object");
    if is_object {
        let properties = object
            .entry("properties")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| anyhow!("JSON Schema properties must be an object"))?;
        let required = properties.keys().cloned().map(Value::String).collect();
        for property in properties.values_mut() {
            *property = normalize_node(property.take(), definitions, resolving, false)?;
        }
        object.insert("required".to_owned(), Value::Array(required));
        object.insert("additionalProperties".to_owned(), Value::Bool(false));
    }

    Ok(node)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn normalization_inlines_refs_closes_objects_and_requires_nullable_keys() {
        let schema = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "title": "Example",
            "type": "object",
            "properties": {
                "name": { "type": "string", "default": "sample" },
                "detail": { "anyOf": [{ "$ref": "#/$defs/Detail" }, { "type": "null" }] }
            },
            "required": ["name"],
            "$defs": {
                "Detail": {
                    "type": "object",
                    "properties": { "value": { "type": "string" } },
                    "required": ["value"]
                }
            }
        });

        let normalized = normalize_schema(schema).unwrap();
        assert_eq!(normalized["required"], json!(["detail", "name"]));
        assert_eq!(normalized["additionalProperties"], false);
        assert_eq!(
            normalized["properties"]["detail"]["anyOf"][0]["additionalProperties"],
            false
        );
        assert!(normalized.get("$defs").is_none());
        assert!(normalized["properties"]["name"].get("default").is_none());
    }
}
