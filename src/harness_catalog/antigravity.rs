use super::{
    ANTIGRAVITY_DEFAULT_EFFORT, ANTIGRAVITY_FALLBACK_MODELS, HarnessCatalogEntry, HarnessModel,
    is_antigravity_default_model, normalized_string, push_unique,
};

const EFFORTS: &[&str] = &["Low", "Medium", "High", "XHigh", "Max", "Ultra", "Thinking"];

#[cfg(all(test, feature = "tui-harness-tests"))]
pub(crate) const OBSERVED_MODELS: &str = "\
gemini-4-neon-high\tGemini 4 Neon (High)
gemini-4-neon-xhigh\tGemini 4 Neon (XHigh)
gemini-4-neon-medium\tGemini 4 Neon (Medium)
gemini-4-neon-low\tGemini 4 Neon (Low)
gemini-4-argon-medium\tGemini 4 Argon (Medium)
gemini-4-argon-high\tGemini 4 Argon (High)
gemini-4-argon-low\tGemini 4 Argon (Low)
gemini-pro-orchestrator-neon\tOrchestrator (Neon)
gemini-pro-orchestrator-g1-pro\tOrchestrator (Argon)";

fn effort_rank(value: &str) -> Option<usize> {
    EFFORTS.iter().position(|e| e.eq_ignore_ascii_case(value))
}

pub(crate) fn split_effort_suffix(id: &str) -> Option<(&str, &'static str)> {
    let (base, suffix) = id.rsplit_once('-')?;
    Some((base, EFFORTS[effort_rank(suffix)?]))
}

pub(crate) fn effort_name<'a>(id: &str, label: &'a str) -> &'a str {
    effort_rank(id)
        .or_else(|| effort_rank(label))
        .map_or(label, |rank| EFFORTS[rank])
}

/// AGY can advertise effort in the display label, the provider ID, or both.
pub(crate) fn model_choice<'a>(id: &str, label: &'a str) -> (&'a str, Option<&'static str>) {
    let label = label.trim();
    if let Some((name, suffix)) = label.strip_suffix(')').and_then(|s| s.rsplit_once(" ("))
        && let Some(rank) = effort_rank(suffix.trim())
    {
        return (name.trim(), Some(EFFORTS[rank]));
    }
    (label, split_effort_suffix(id).map(|(_, effort)| effort))
}

impl HarnessCatalogEntry {
    pub(crate) fn add_antigravity_choice(&mut self, id: &str, label: &str) {
        let (id, label) = (id.trim(), label.trim());
        if id.is_empty() || label.is_empty() {
            return;
        }
        let (name, effort) = model_choice(id, label);
        self.antigravity_model_labels
            .insert(id.to_owned(), label.to_owned());
        if let Some((model_id, suffix)) = id.rsplit_once('-')
            && effort.is_some_and(|level| level.eq_ignore_ascii_case(suffix))
        {
            self.antigravity_model_labels
                .entry(model_id.to_owned())
                .or_insert_with(|| name.to_owned());
        }
        let model = if let Some(i) = self.models.iter().position(|model| model.value == name) {
            &mut self.models[i]
        } else {
            self.models.push(HarnessModel::plain(name));
            self.models.last_mut().unwrap()
        };
        if let Some(effort) = effort {
            push_unique(&mut model.efforts, effort);
            model.efforts.sort_by_key(|e| effort_rank(e));
        }
    }

    pub(super) fn set_antigravity_defaults(&mut self) {
        for model in &mut self.models {
            model.is_default = is_antigravity_default_model(&model.value);
            if model.is_default {
                model.efforts.sort_by_key(|e| effort_rank(e));
                model.default_effort = model
                    .efforts
                    .iter()
                    .find(|e| e.eq_ignore_ascii_case(ANTIGRAVITY_DEFAULT_EFFORT))
                    .cloned();
            }
        }
    }

    pub(crate) fn antigravity_selection(
        &self,
        model: Option<&str>,
        effort: Option<&str>,
    ) -> (Option<String>, Option<String>) {
        let explicit = effort.and_then(normalized_string);
        let Some(model) = model.map(str::trim).filter(|s| !s.is_empty()) else {
            return (None, explicit);
        };
        let (id, label) = model.split_once('\t').unwrap_or((model, model));
        let label = self
            .antigravity_model_labels
            .get(id)
            .map_or(label, String::as_str);
        let (name, embedded) = model_choice(id, label);
        // Older pickers split every trailing qualifier into the effort field.
        if let Some(qualifier) = explicit.as_deref().filter(|e| effort_rank(e).is_none()) {
            let qualified = format!("{name} ({qualifier})");
            if let Some(actual) = self
                .models
                .iter()
                .map(|m| m.value.as_str())
                .chain(ANTIGRAVITY_FALLBACK_MODELS.iter().map(|m| m.value))
                .chain(["Orchestrator (Argon)"])
                .find(|actual| actual.eq_ignore_ascii_case(&qualified))
            {
                return (Some(actual.to_owned()), None);
            }
            if name
                .strip_suffix(')')
                .and_then(|s| s.rsplit_once(" ("))
                .is_some_and(|(_, suffix)| suffix.eq_ignore_ascii_case(qualifier))
            {
                return (Some(name.to_owned()), None);
            }
        }
        let effort = explicit.or_else(|| embedded.map(str::to_owned));
        let effort = effort.map(|saved| {
            self.antigravity_model_efforts(name)
                .unwrap_or_default()
                .into_iter()
                .find(|e| e.eq_ignore_ascii_case(&saved))
                .unwrap_or(saved)
        });
        (Some(name.to_owned()), effort)
    }

    pub(crate) fn select_antigravity_model(
        &self,
        previous_model: Option<&str>,
        previous_effort: Option<&str>,
        selection: &str,
    ) -> (Option<String>, Option<String>) {
        let (model, _) = self.antigravity_selection(Some(selection), None);
        let effort = match (previous_model, model.as_deref()) {
            (Some(previous), Some(next)) if previous == next => previous_effort.map(str::to_owned),
            (Some(_), Some(next)) => self.antigravity_model_efforts(next).and_then(|efforts| {
                previous_effort
                    .and_then(|effort| efforts.iter().find(|s| s.eq_ignore_ascii_case(effort)))
                    .or_else(|| efforts.iter().max_by_key(|s| effort_rank(s)))
                    .cloned()
            }),
            _ => None,
        };
        (model, effort)
    }

    pub(crate) fn antigravity_model_efforts(&self, name: &str) -> Option<Vec<String>> {
        self.models
            .iter()
            .find(|m| m.value == name)
            .map(|m| m.efforts.clone())
            .or_else(|| {
                ANTIGRAVITY_FALLBACK_MODELS
                    .iter()
                    .find(|m| m.value == name)
                    .map(|m| m.efforts())
            })
            // Keep effort choices for saved models and partial ACP catalogs.
            .or_else(|| {
                let levels: &[&str] = match name {
                    "Gemini 4 Argon" => &["Low", "Medium", "High"],
                    "Gemini 3.5 Flash" => &["Medium", "High", "Low"],
                    "Gemini 3.1 Pro" => &["Low", "High"],
                    "Claude Sonnet 4.6" | "Claude Opus 4.6" => &["Thinking"],
                    "GPT-OSS 120B" => &["Medium"],
                    "Orchestrator (Argon)" => &[],
                    _ => return None,
                };
                Some(levels.iter().map(|level| (*level).to_owned()).collect())
            })
    }
}
