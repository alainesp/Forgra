use camino::Utf8Path;
use serde_json::{Value, json};

use crate::harness_catalog::load_tui_model_catalog;
use crate::log_redaction::redact_secrets;
use crate::workflows::types::HarnessKind;

pub(crate) fn configure_thread(params: &mut Value, effort: &str) {
    params["config"]["model_reasoning_effort"] = json!(effort);
}

pub(crate) fn configure(params: &mut Value, model: Option<&str>, effort: &str, mode: &str) {
    params["effort"] = json!(effort);
    params["collaborationMode"] = json!({
        "mode": mode,
        "settings": {
            "model": model.unwrap_or_default(),
            "reasoning_effort": effort,
            "developer_instructions": null
        }
    });
    if let Some(model) = model {
        params["model"] = json!(model);
    }
}

pub(crate) fn use_thread_model(params: &mut Value, model: Option<&str>) {
    if params.get("model").is_none()
        && let Some(model) = model
    {
        params["collaborationMode"]["settings"]["model"] = json!(model);
    }
}

pub(crate) fn failure(error: anyhow::Error, model: Option<&str>, effort: &str) -> anyhow::Error {
    let detail = format!("{error:#}");
    let safe = redact_secrets(&detail);
    let context = selection(model, effort);
    if safe == detail {
        error.context(context)
    } else {
        anyhow::anyhow!("{context}: {safe}")
    }
}

pub(crate) fn selection(model: Option<&str>, effort: &str) -> String {
    let model = model.unwrap_or("provider default");
    redact_secrets(&format!("Codex model {model}, requested effort {effort}"))
}

pub(crate) fn unsupported(
    base: &Utf8Path,
    model: Option<&str>,
    effort: Option<&str>,
) -> Option<String> {
    let (model, effort) = (model?, effort?);
    let efforts = load_tui_model_catalog(base)
        .0
        .efforts_for_model(HarnessKind::Codex, model)?;
    (!efforts.is_empty() && !efforts.iter().any(|e| e.eq_ignore_ascii_case(effort))).then(|| {
        let selection = selection(Some(model), effort);
        format!("Warning: {selection} is not advertised by this model. Sending unchanged.\n")
    })
}

// A start response belongs to our RPC. Notifications need an explicit turn ID.
// Conflicting evidence stays unknown for the remainder of this turn.
#[derive(Default)]
pub(crate) struct Evidence {
    value: Option<String>,
    ambiguous: bool,
}

impl Evidence {
    pub(crate) fn started(response: &Value, thread: &str) -> Self {
        let mut evidence = Self::default();
        if let Some(turn) = response.pointer("/turn/id").and_then(Value::as_str) {
            evidence.observe("turn/started", response, thread, turn);
        }
        evidence
    }

    pub(crate) fn observe(&mut self, method: &str, params: &Value, thread: &str, turn: &str) {
        if !matches!(
            method,
            "turn/started" | "turn/completed" | "thread/settings/updated"
        ) || params.get("threadId").is_some_and(|id| id != thread)
            || params
                .pointer("/turn/threadId")
                .is_some_and(|id| id != thread)
        {
            return;
        }
        let direct = params.get("turnId");
        let nested = params.pointer("/turn/id");
        if direct.or(nested).is_none()
            || direct.is_some_and(|id| id != turn)
            || nested.is_some_and(|id| id != turn)
        {
            return;
        }
        let details = if method == "thread/settings/updated" {
            params.get("threadSettings")
        } else {
            params.get("turn")
        };
        for source in [Some(params), details].into_iter().flatten() {
            for key in ["effort", "reasoningEffort", "reasoning_effort"] {
                let Some(raw) = source.get(key).filter(|v| !v.is_null()) else {
                    continue;
                };
                let Some(value) = raw.as_str().filter(|v| {
                    matches!(
                        *v,
                        "none"
                            | "minimal"
                            | "low"
                            | "medium"
                            | "high"
                            | "xhigh"
                            | "max"
                            | "ultra"
                            | "persistent"
                    )
                }) else {
                    self.ambiguous = true;
                    continue;
                };
                if self.value.as_deref().is_some_and(|old| old != value) {
                    self.ambiguous = true;
                }
                self.value = Some(value.to_owned());
            }
        }
    }

    pub(crate) fn effective(&self) -> Option<String> {
        if self.ambiguous {
            None
        } else {
            self.value.clone()
        }
    }

    pub(crate) fn mismatch(&self, model: Option<&str>, requested: &str) -> Option<String> {
        mismatch(model, requested, self.effective().as_deref())
    }
}

pub(crate) fn mismatch(
    model: Option<&str>,
    requested: &str,
    actual: Option<&str>,
) -> Option<String> {
    let actual = actual.filter(|v| *v != requested)?;
    let selection = selection(model, requested);
    Some(redact_secrets(&format!(
        "Warning: {selection}, provider reported effort {actual}.\n"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_effort_preserves_other_config() {
        let mut params = json!({"config":{"other":true,"model_reasoning_effort":"low"}});
        configure_thread(&mut params, "high");
        assert_eq!(params["config"]["other"], true);
        assert_eq!(params["config"]["model_reasoning_effort"], "high");
    }

    #[test]
    fn effort_failure_retains_context_without_secrets() {
        let error = failure(
            anyhow::anyhow!("unsupported effort token=hidden"),
            Some("limited"),
            "high",
        );
        let message = format!("{error:#}");
        assert!(message.contains("limited") && message.contains("high"));
        assert!(message.contains("unsupported effort"));
        assert!(!message.contains("hidden"));
    }

    #[test]
    fn unsupported_effort_warns_only_for_known_capabilities() {
        use crate::harness_catalog::{
            HarnessCatalog, parse_codex_debug_models, save_tui_model_catalog,
        };
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut catalog = HarnessCatalog::default();
        let entry =
            parse_codex_debug_models(r#"[{"model":"limited","supported_efforts":["low"]}]"#)
                .unwrap();
        catalog.harnesses.insert(HarnessKind::Codex, entry);
        save_tui_model_catalog(&root, &catalog).unwrap();
        assert!(unsupported(&root, Some("unknown"), Some("medium")).is_none());
        assert!(unsupported(&root, Some("limited"), Some("low")).is_none());
        assert!(unsupported(&root, Some("limited"), Some("medium")).is_some());
    }

    #[test]
    fn effort_evidence_is_scoped_to_one_turn() {
        let mut evidence = Evidence::started(&json!({"turn":{"id":"t"}}), "a");
        for params in [
            json!({"threadId":"a","threadSettings":{"effort":"high"}}),
            json!({"threadId":"b","turnId":"t","effort":"high"}),
            json!({"threadId":"a","turnId":"old","effort":"high"}),
        ] {
            evidence.observe("thread/settings/updated", &params, "a", "t");
        }
        assert_eq!(evidence.effective(), None);
        assert!(evidence.mismatch(None, "medium").is_none());
        evidence.observe(
            "turn/started",
            &json!({"turn":{"id":"t","effort":"low"}}),
            "a",
            "t",
        );
        assert_eq!(evidence.effective().as_deref(), Some("low"));
        assert!(evidence.mismatch(None, "medium").is_some());
        evidence.observe(
            "turn/completed",
            &json!({"turn":{"id":"t","effort":"high"}}),
            "a",
            "t",
        );
        assert_eq!(evidence.effective(), None);
        let next = Evidence::started(
            &json!({"effort":"high","turn":{"id":"next","reasoningEffort":"low"}}),
            "a",
        );
        assert_eq!(next.effective(), None);
        let stale = Evidence::started(
            &json!({"threadId":"other","turn":{"id":"t","effort":"low"}}),
            "a",
        );
        assert_eq!(stale.effective(), None);
    }
}
