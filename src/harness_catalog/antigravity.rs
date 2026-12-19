use super::{
    ANTIGRAVITY_DEFAULT_EFFORT, ANTIGRAVITY_FALLBACK_MODELS, HarnessCatalogEntry, HarnessModel,
    normalized_string, push_unique,
};

const EFFORTS: &[&str] = &["Low", "Medium", "High", "XHigh", "Max", "Ultra", "Thinking"];

#[cfg(all(test, feature = "tui-harness-tests"))]
pub(crate) const OBSERVED_MODELS: &str = "\
gemini-4-neon-high\tGemini Neon (High)
gemini-4-neon-xhigh\tGemini Neon (XHigh)
gemini-4-neon-medium\tGemini Neon (Medium)
gemini-4-neon-low\tGemini Neon (Low)
gemini-4-carbon-high\tGemini Carbon (High)
gemini-4-carbon-medium\tGemini Carbon (Medium)
gemini-4-carbon-low\tGemini Carbon (Low)
gemini-helium-high\tGemini Helium (High)
gemini-helium-xhigh\tGemini Helium (XHigh)
gemini-helium-medium\tGemini Helium (Medium)
gemini-helium-low\tGemini Helium (Low)
gemini-4-hydrogen-high\tGemini Hydrogen (High)
gemini-4-hydrogen-xhigh\tGemini Hydrogen (XHigh)
gemini-4-hydrogen-medium\tGemini Hydrogen (Medium)
gemini-4-hydrogen-low\tGemini Hydrogen (Low)
gemini-4-argon-medium\tGemini Argon (Medium)
gemini-4-argon-high\tGemini Argon (High)
gemini-4-argon-low\tGemini Argon (Low)
gemini-pro-orchestrator-neon\tOrchestrator (Neon)
gemini-pro-orchestrator-g1-pro\tOrchestrator (Argon)";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AntigravityModelFamily {
    pub(crate) canonical_name: &'static str,
    pub(crate) legacy_name: Option<&'static str>,
    pub(crate) provider_id: &'static str,
    pub(crate) is_default: bool,
}

const MODEL_FAMILIES: &[AntigravityModelFamily] = &[
    AntigravityModelFamily {
        canonical_name: "Gemini Neon",
        legacy_name: Some("Gemini 4 Neon"),
        provider_id: "gemini-4-neon",
        is_default: true,
    },
    AntigravityModelFamily {
        canonical_name: "Gemini Carbon",
        legacy_name: Some("Gemini 4 Carbon"),
        provider_id: "gemini-4-carbon",
        is_default: false,
    },
    AntigravityModelFamily {
        canonical_name: "Gemini Helium",
        legacy_name: None,
        provider_id: "gemini-helium",
        is_default: false,
    },
    AntigravityModelFamily {
        canonical_name: "Gemini Hydrogen",
        legacy_name: Some("Gemini 4 Hydrogen"),
        provider_id: "gemini-4-hydrogen",
        is_default: false,
    },
    AntigravityModelFamily {
        canonical_name: "Gemini Argon",
        legacy_name: Some("Gemini 4 Argon"),
        provider_id: "gemini-4-argon",
        is_default: false,
    },
];

impl AntigravityModelFamily {
    fn matches(self, value: &str) -> bool {
        value.eq_ignore_ascii_case(self.canonical_name)
            || self
                .legacy_name
                .is_some_and(|name| value.eq_ignore_ascii_case(name))
            || value.eq_ignore_ascii_case(self.provider_id)
    }
}

pub(crate) fn model_family(value: &str) -> Option<&'static AntigravityModelFamily> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if let Some(family) = MODEL_FAMILIES.iter().find(|family| family.matches(value)) {
        return Some(family);
    }
    if let Some((id, label)) = value.split_once('\t') {
        let (name, _) = model_choice(id, label);
        return model_family(name).or_else(|| model_family(id));
    }
    let (name, _) = model_choice(value, value);
    if name != value
        && let Some(family) = MODEL_FAMILIES.iter().find(|family| family.matches(name))
    {
        return Some(family);
    }
    if let Some((base, _)) = split_effort_suffix(value)
        && let Some(family) = MODEL_FAMILIES.iter().find(|family| family.matches(base))
    {
        return Some(family);
    }
    None
}

pub(crate) fn is_default_model(value: &str) -> bool {
    model_family(value).is_some_and(|family| family.is_default)
}

pub(crate) fn same_model_family(left: &str, right: &str) -> bool {
    match (model_family(left), model_family(right)) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

/// Resolve a requested display name or provider ID against the offered display
/// names. Exact advertised names and IDs win first. Known families then prefer
/// the canonical new name, falling back to the legacy name when it is the only
/// offered family member. Unavailable families remain unresolved.
pub(crate) fn resolve_offered_name<'a>(
    requested: &str,
    offered_names: impl IntoIterator<Item = &'a str>,
) -> Option<&'a str> {
    let offered: Vec<&'a str> = offered_names
        .into_iter()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect();
    let requested = requested.trim();
    if requested.is_empty() {
        return None;
    }
    let family = model_family(requested);
    if let Some(family) = family {
        if let Some(name) = offered
            .iter()
            .copied()
            .find(|name| name.eq_ignore_ascii_case(family.canonical_name))
        {
            return Some(name);
        }
        if let Some(legacy) = family.legacy_name
            && let Some(name) = offered
                .iter()
                .copied()
                .find(|name| name.eq_ignore_ascii_case(legacy))
        {
            return Some(name);
        }
    }
    if let Some(name) = offered
        .iter()
        .copied()
        .find(|name| name.eq_ignore_ascii_case(requested))
    {
        return Some(name);
    }
    if let Some(family) = family {
        return offered
            .iter()
            .copied()
            .find(|name| model_family(name) == Some(family));
    }
    None
}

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
            model.is_default = is_default_model(&model.value);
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
        let resolved =
            resolve_offered_name(name, self.models.iter().map(|model| model.value.as_str()));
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
        let name = resolved
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| name.to_owned());
        let effort = explicit.or_else(|| embedded.map(str::to_owned));
        let effort = effort.map(|saved| {
            self.antigravity_model_efforts(&name)
                .unwrap_or_default()
                .into_iter()
                .find(|e| e.eq_ignore_ascii_case(&saved))
                .unwrap_or(saved)
        });
        (Some(name), effort)
    }

    pub(crate) fn select_antigravity_model(
        &self,
        previous_model: Option<&str>,
        previous_effort: Option<&str>,
        selection: &str,
    ) -> (Option<String>, Option<String>) {
        let (model, _) = self.antigravity_selection(Some(selection), None);
        let effort = match (previous_model, model.as_deref()) {
            (Some(previous), Some(next))
                if previous == next || same_model_family(previous, next) =>
            {
                previous_effort.map(str::to_owned)
            }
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
        if let Some(model) = self.models.iter().find(|model| model.value == name) {
            return Some(model.efforts.clone());
        }
        let family = model_family(name);
        if let Some(family) = family
            && let Some(resolved) = resolve_offered_name(
                family.canonical_name,
                self.models.iter().map(|model| model.value.as_str()),
            )
            && let Some(model) = self.models.iter().find(|model| model.value == resolved)
        {
            return Some(model.efforts.clone());
        }
        if let Some(model) = ANTIGRAVITY_FALLBACK_MODELS
            .iter()
            .find(|model| model.value == name)
        {
            return Some(model.efforts());
        }
        if let Some(family) = family
            && let Some(resolved) = resolve_offered_name(
                family.canonical_name,
                ANTIGRAVITY_FALLBACK_MODELS.iter().map(|model| model.value),
            )
            && let Some(model) = ANTIGRAVITY_FALLBACK_MODELS
                .iter()
                .find(|model| model.value == resolved)
        {
            return Some(model.efforts());
        }
        // Keep effort choices for saved models and partial ACP catalogs.
        let levels: &[&str] = match name {
            "Gemini 4 Argon" | "Gemini Argon" | "gemini-4-argon" => &["Low", "Medium", "High"],
            "Gemini 3.5 Flash" => &["Medium", "High", "Low"],
            "Gemini 3.1 Pro" => &["Low", "High"],
            "Claude Sonnet 4.6" | "Claude Opus 4.6" => &["Thinking"],
            "GPT-OSS 120B" => &["Medium"],
            "Orchestrator (Argon)" => &[],
            _ => return None,
        };
        Some(levels.iter().map(|level| (*level).to_owned()).collect())
    }
}
