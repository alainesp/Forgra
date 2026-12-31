use camino::Utf8Path;
use serde_json::{Value, json};

use crate::harness_catalog::load_tui_model_catalog_cached;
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
    let efforts =
        load_tui_model_catalog_cached(base).efforts_for_model(HarnessKind::Codex, model)?;
    (!efforts.is_empty() && !efforts.iter().any(|e| e.eq_ignore_ascii_case(effort))).then(|| {
        let selection = selection(Some(model), effort);
        format!("Warning: {selection} is not advertised by this model. Sending unchanged.\n")
    })
}

// A start response belongs to our RPC. Notifications need an explicit turn ID.
// Conflicting evidence stays unknown for the remainder of this turn.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Evidence {
    model: Option<String>,
    model_conflict: bool,
    pub(crate) thread_default: Option<String>,
    pub(crate) thread_backend: Option<String>,
    turn_backend: Option<String>,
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

    pub(crate) fn continue_with(&mut self, response: &Value, thread: &str) {
        let mut next = Self::started(response, thread);
        next.thread_default = self.thread_default.take();
        next.thread_backend = self.thread_backend.take();
        *self = next;
    }

    pub(crate) fn backend(&self) -> Option<String> {
        self.turn_backend
            .as_ref()
            .or(self.thread_backend.as_ref())
            .cloned()
    }

    pub(crate) fn observe(
        &mut self,
        method: &str,
        params: &Value,
        thread: &str,
        turn: &str,
    ) -> bool {
        if !matches!(
            method,
            "turn/started"
                | "turn/completed"
                | "thread/settings/updated"
                | "model/rerouted"
                | "thread/tokenUsage/updated"
        ) || [
            "/threadId",
            "/thread_id",
            "/turn/threadId",
            "/turn/thread_id",
        ]
        .iter()
        .any(|path| params.pointer(path).is_some_and(|id| id != thread))
        {
            return false;
        }
        let ids = [
            params.get("turnId"),
            params.get("turn_id"),
            params.pointer("/turn/id"),
        ];
        let thread_only = ids.iter().all(Option::is_none);
        if (thread_only && method != "thread/settings/updated")
            || ids.into_iter().flatten().any(|id| id != turn)
        {
            return false;
        }
        let previous = self.clone();
        let sources = match method {
            "thread/tokenUsage/updated" => {
                let usage = params
                    .get("tokenUsage")
                    .or_else(|| params.get("token_usage"));
                [Some(params), usage, usage.and_then(|u| u.get("last"))]
            }
            "thread/settings/updated" => [Some(params), params.get("threadSettings"), None],
            _ => [Some(params), params.get("turn"), None],
        };
        for source in sources.into_iter().flatten() {
            let field = |key: &str| {
                source
                    .get(key)?
                    .as_str()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
            };
            if let Some(backend) = ["modelProvider", "model_provider", "provider"]
                .into_iter()
                .find_map(field)
            {
                if thread_only {
                    self.thread_backend = Some(backend.into());
                } else {
                    self.turn_backend = Some(backend.into());
                }
            }
            let keys: &[&str] = if method == "model/rerouted" {
                &["toModel", "to_model", "modelId", "model_id"]
            } else {
                &["model", "modelId", "model_id"]
            };
            for model in keys
                .iter()
                .filter_map(|key| field(key))
                .filter(|v| !v.eq_ignore_ascii_case("auto"))
            {
                if method == "thread/settings/updated" {
                    self.thread_default = Some(model.into());
                }
                if !thread_only {
                    if let Some(old) = &self.model {
                        self.model_conflict |= !same_model(old, model);
                    }
                    if self.model.is_none() || !model.contains(' ') {
                        self.model = Some(model.into());
                    }
                }
            }
            if thread_only || matches!(method, "thread/tokenUsage/updated" | "model/rerouted") {
                continue;
            }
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
        *self != previous
    }

    pub(crate) fn confirmed_model(&self) -> Option<String> {
        if self.model_conflict {
            None
        } else {
            self.model.clone()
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

fn same_model(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
        || a.split_once(['-', ' ']).is_some_and(|(family, _)| {
            matches!(
                family.to_ascii_lowercase().as_str(),
                "gpt" | "claude" | "gemini"
            ) && a
                .replace(' ', "-")
                .eq_ignore_ascii_case(&b.replace(' ', "-"))
        })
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
    fn model_evidence_rejects_late_and_conflicting_fields() {
        let mut evidence = Evidence::started(&json!({"turn":{"id":"two"}}), "thread");
        evidence.thread_default = Some("default".into());
        evidence.observe(
            "thread/settings/updated",
            &json!({"threadSettings":{"model":"default"}}),
            "thread",
            "two",
        );
        evidence.observe(
            "turn/completed",
            &json!({"turn":{"id":"one","model":"late"}}),
            "thread",
            "two",
        );
        assert!(evidence.confirmed_model().is_none());
        evidence.observe(
            "turn/started",
            &json!({"turn":{"id":"two","model":"a","effort":"high"}}),
            "thread",
            "two",
        );
        assert_eq!(evidence.confirmed_model().as_deref(), Some("a"));
        evidence.observe(
            "turn/completed",
            &json!({"turn":{"id":"two","model":"b"}}),
            "thread",
            "two",
        );
        assert_eq!(evidence.confirmed_model(), None);
        assert_eq!(evidence.effective().as_deref(), Some("high"));
        assert!(
            Evidence::started(&json!({"turn":{"id":"three"}}), "thread")
                .effective()
                .is_none()
        );
    }

    #[test]
    fn model_evidence_checks_usage_aliases_and_withdraws_conflicts() {
        for params in [
            json!({"turnId":"t","modelId":"gpt-6.3-astra"}),
            json!({"turnId":"t","tokenUsage":{"model_id":"gpt-6.3-astra"}}),
            json!({"turn_id":"t","token_usage":{"last":{"modelId":"gpt-6.3-astra"}}}),
        ] {
            let mut e = Evidence::default();
            assert!(e.observe("thread/tokenUsage/updated", &params, "a", "t"));
            e.observe(
                "turn/completed",
                &json!({"turn":{"id":"t","model":"GPT 6.3 Astra"}}),
                "a",
                "t",
            );
            assert_eq!(e.confirmed_model().as_deref(), Some("gpt-6.3-astra"));
            assert!(!e.observe(
                "thread/tokenUsage/updated",
                &json!({"turnId":"t","turn_id":"other","model":"different"}),
                "a",
                "t",
            ));
            assert!(e.observe(
                "thread/tokenUsage/updated",
                &json!({"turnId":"t","model_id":"different","tokenUsage":{"last":{"model":"gpt-6.3-astra"}}}),
                "a",
                "t",
            ));
            assert!(e.confirmed_model().is_none());
        }
    }

    #[test]
    fn model_evidence_separates_turn_backend_from_updated_thread_defaults() {
        let mut e = Evidence::started(
            &json!({"turn":{"id":"one","modelProvider":"turn","model_id":"active"}}),
            "a",
        );
        e.thread_default = Some("old".into());
        e.thread_backend = Some("thread".into());
        assert_eq!(e.backend().as_deref(), Some("turn"));
        assert!(e.observe(
            "thread/tokenUsage/updated",
            &json!({"turnId":"one","tokenUsage":{"last":{"model_provider":"updated"}}}),
            "a",
            "one",
        ));
        assert_eq!(e.backend().as_deref(), Some("updated"));
        assert!(e.observe(
            "thread/settings/updated",
            &json!({"threadId":"a","threadSettings":{"modelId":"next"}}),
            "a",
            "one",
        ));
        assert_eq!(e.thread_default.as_deref(), Some("next"));
        assert_eq!(e.confirmed_model().as_deref(), Some("active"));
        e.continue_with(&json!({"turn":{"id":"two"}}), "a");
        assert_eq!(e.thread_default.as_deref(), Some("next"));
        assert_eq!(e.backend().as_deref(), Some("thread"));
        assert!(e.confirmed_model().is_none());
        assert!(!e.observe(
            "turn/completed",
            &json!({"turn":{"id":"one","modelProvider":"late","model":"late"}}),
            "a",
            "two",
        ));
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
