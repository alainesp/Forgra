pub(crate) mod antigravity;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::process::Command;

use crate::artifacts::{forgra_root, write_json};
use crate::codex_process_pool::CodexProcessPool;
use crate::commands::resolve_command;
use crate::harness_adapters::CodexServiceTier;
use crate::workflows::types::{HarnessKind, HarnessRole};

const CATALOG_FILE: &str = "tui-model-catalog.json";
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(15);
const CODEX_CATALOG_PAGE_SIZE: usize = 100;
const CODEX_CATALOG_MAX_PAGES: usize = 20;
const CODEX_CATALOG_MAX_MODELS: usize = CODEX_CATALOG_PAGE_SIZE * CODEX_CATALOG_MAX_PAGES;
const MODEL_DISPLAY_KEYS: &[&str] = &["display", "display_name", "displayName", "title", "label"];
const MODEL_DEFAULT_KEYS: &[&str] = &["default", "is_default", "isDefault"];
const MODEL_DEFAULT_EFFORT_KEYS: &[&str] = &[
    "defaultReasoningEffort",
    "default_reasoning_effort",
    "defaultReasoningLevel",
    "default_reasoning_level",
];
const ANTIGRAVITY_CATALOG_ARGS: &[&str] = &["models"];
const OPENCODE_CATALOG_ARGS: &[&str] = &["models", "--standalone"];
const OPENCODE_DISCOVERY_ATTEMPTS: usize = 3;
const OPENCODE_DISCOVERY_RETRY_DELAY: Duration = Duration::from_millis(100);
pub const CODEX_FALLBACK_MODEL: &str = "gpt-6.3-astra";
const CODEX_GIT_FALLBACK_MODEL: &str = "gpt-6.2-sol";
pub const CODEX_LUNA_FALLBACK_MODEL: &str = "gpt-6-luna";
pub(crate) const ANTIGRAVITY_DEFAULT_MODEL: &str = "Gemini Neon";
pub(crate) const ANTIGRAVITY_DEFAULT_EFFORT: &str = "High";

#[derive(Debug, thiserror::Error)]
#[error("{harness} model '{model}' {capabilities} and cannot receive image attachments")]
pub(crate) struct UnsupportedImageInput {
    harness: &'static str,
    pub(crate) model: String,
    capabilities: &'static str,
}

pub(crate) fn is_antigravity_default_model(value: &str) -> bool {
    antigravity::is_default_model(value)
}
pub const DEFAULT_REASONING_EFFORT: &str = "medium";
pub const GIT_CONFLICT_REASONING_EFFORT: &str = "xhigh";
// Known choices from the CLI codelab and observed `agy models` output.
const ANTIGRAVITY_FALLBACK_MODELS: &[FallbackHarnessModelInfo] = &[
    FallbackHarnessModelInfo {
        value: ANTIGRAVITY_DEFAULT_MODEL,
        efforts: &["Low", "Medium", ANTIGRAVITY_DEFAULT_EFFORT, "XHigh"],
        is_default: true,
        default_effort: Some(ANTIGRAVITY_DEFAULT_EFFORT),
    },
    FallbackHarnessModelInfo {
        value: "Gemini Carbon",
        efforts: &["Low", "Medium", "High"],
        is_default: false,
        default_effort: None,
    },
    FallbackHarnessModelInfo {
        value: "Gemini Helium",
        efforts: &["Low", "Medium", "High", "XHigh"],
        is_default: false,
        default_effort: None,
    },
    FallbackHarnessModelInfo {
        value: "Gemini Hydrogen",
        efforts: &["Low", "Medium", "High", "XHigh"],
        is_default: false,
        default_effort: None,
    },
    FallbackHarnessModelInfo {
        value: "Gemini Argon",
        efforts: &["Low", "Medium", "High"],
        is_default: false,
        default_effort: None,
    },
    FallbackHarnessModelInfo {
        value: "Orchestrator (Neon)",
        efforts: &[],
        is_default: false,
        default_effort: None,
    },
    FallbackHarnessModelInfo {
        value: "Orchestrator (Carbon)",
        efforts: &[],
        is_default: false,
        default_effort: None,
    },
    FallbackHarnessModelInfo {
        value: "Claude Opus 5.5",
        efforts: &["Low", "Medium", "High"],
        is_default: false,
        default_effort: None,
    },
    FallbackHarnessModelInfo {
        value: "Claude Sonnet 5.5",
        efforts: &["Low", "Medium", "High"],
        is_default: false,
        default_effort: None,
    },
];
const FALLBACK_HARNESS_CATALOGS: &[FallbackHarnessCatalogEntryInfo] = &[
    FallbackHarnessCatalogEntryInfo {
        harness: HarnessKind::Codex,
        efforts: &["low", "medium", "high", "xhigh"],
        models: &[],
    },
    FallbackHarnessCatalogEntryInfo {
        harness: HarnessKind::Antigravity,
        efforts: &[],
        models: ANTIGRAVITY_FALLBACK_MODELS,
    },
    FallbackHarnessCatalogEntryInfo {
        harness: HarnessKind::OpenCode,
        efforts: &[],
        models: &[],
    },
    FallbackHarnessCatalogEntryInfo {
        harness: HarnessKind::Muse,
        efforts: &[],
        models: &[],
    },
    FallbackHarnessCatalogEntryInfo {
        harness: HarnessKind::Claude,
        efforts: &[],
        models: &[],
    },
    FallbackHarnessCatalogEntryInfo {
        harness: HarnessKind::Copilot,
        efforts: &[],
        models: &[],
    },
];
#[derive(Debug, Clone, Copy)]
struct FallbackHarnessCatalogEntryInfo {
    harness: HarnessKind,
    efforts: &'static [&'static str],
    models: &'static [FallbackHarnessModelInfo],
}

#[derive(Debug, Clone, Copy)]
struct FallbackHarnessModelInfo {
    value: &'static str,
    efforts: &'static [&'static str],
    is_default: bool,
    default_effort: Option<&'static str>,
}

impl FallbackHarnessCatalogEntryInfo {
    fn models(self) -> Vec<HarnessModel> {
        self.models
            .iter()
            .map(|model| model.catalog_model(self.efforts))
            .collect()
    }

    fn efforts(self) -> Vec<String> {
        self.efforts.iter().copied().map(str::to_owned).collect()
    }
}

impl FallbackHarnessModelInfo {
    fn catalog_model(self, fallback_efforts: &[&str]) -> HarnessModel {
        let mut model = HarnessModel::plain(self.value);
        model.is_default = self.is_default;
        model.efforts = if self.efforts.is_empty() {
            fallback_efforts
                .iter()
                .copied()
                .map(str::to_owned)
                .collect()
        } else {
            self.efforts()
        };
        model.default_effort = self.default_effort.map(str::to_owned);
        model
    }

    fn efforts(self) -> Vec<String> {
        self.efforts.iter().copied().map(str::to_owned).collect()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HarnessCatalog {
    #[serde(default)]
    pub harnesses: BTreeMap<HarnessKind, HarnessCatalogEntry>,
}

impl HarnessCatalog {
    /// Preview the preferences ACP will negotiate, leaving stored overrides untouched.
    pub(crate) fn preview_antigravity_selection(
        &self,
        model: &mut Option<String>,
        effort: &mut Option<String>,
    ) {
        if model
            .as_deref()
            .is_some_and(|value| !is_antigravity_default_model(value))
        {
            return;
        }
        let entry = self.harness(HarnessKind::Antigravity);
        let Some(neon_name) = antigravity::resolve_offered_name(
            ANTIGRAVITY_DEFAULT_MODEL,
            entry.models.iter().map(|model| model.value.as_str()),
        ) else {
            return;
        };
        let Some(neon) = entry.models.iter().find(|model| model.value == neon_name) else {
            return;
        };
        *model = Some(neon.value.clone());
        if effort.is_none() {
            *effort = neon.default_effort.clone();
        }
    }

    pub fn with_static_fallbacks() -> Self {
        let mut catalog = Self::default();
        catalog.ensure_static_fallbacks();
        catalog
    }

    pub fn ensure_static_fallbacks(&mut self) {
        for harness in HarnessKind::REAL_HARNESSES {
            self.harnesses
                .entry(*harness)
                .or_default()
                .apply_static_fallbacks(*harness);
        }
    }

    pub fn harness(&self, harness: HarnessKind) -> HarnessCatalogEntry {
        let harness = harness.real_kind();
        let mut catalog = self.harnesses.get(&harness).cloned().unwrap_or_default();
        catalog.apply_static_fallbacks(harness);
        catalog
    }

    pub fn models_for_harness(&self, harness: HarnessKind) -> Vec<HarnessModel> {
        self.harness(harness).models
    }

    pub fn selectable_models_for_harness(
        &self,
        harness: HarnessKind,
        role: Option<HarnessRole>,
    ) -> Vec<HarnessModel> {
        let models = self.models_for_harness(harness);
        if !models.is_empty() || harness.real_kind() != HarnessKind::Codex {
            return models;
        }
        let efforts = self.fallback_efforts_for_harness(harness);
        codex_fallback_models(role)
            .iter()
            .enumerate()
            .map(|(index, &value)| HarnessModel {
                is_default: index == 0,
                efforts: efforts.clone(),
                default_effort: Some(DEFAULT_REASONING_EFFORT.to_owned()),
                ..HarnessModel::plain(value)
            })
            .collect()
    }

    pub fn default_model_for_harness(
        &self,
        harness: HarnessKind,
        _role: Option<HarnessRole>,
    ) -> Option<String> {
        let harness = harness.real_kind();
        if matches!(
            harness,
            HarnessKind::Muse | HarnessKind::Claude | HarnessKind::Copilot
        ) {
            return None;
        }
        let models = self.models_for_harness(harness);
        if harness == HarnessKind::Antigravity
            && let Some(name) = antigravity::resolve_offered_name(
                ANTIGRAVITY_DEFAULT_MODEL,
                models.iter().map(|model| model.value.as_str()),
            )
        {
            return Some(name.to_owned());
        }
        // Picker fallback ordering is intentionally separate from runtime
        // preset resolution. Without a discovered catalog, use only the
        // static Codex runtime fallback.
        models
            .iter()
            .find(|model| model.is_default)
            .or_else(|| models.first())
            .map(|model| model.value.clone())
            .or_else(|| (harness == HarnessKind::Codex).then(|| CODEX_FALLBACK_MODEL.to_owned()))
    }

    pub fn fallback_efforts_for_harness(&self, harness: HarnessKind) -> Vec<String> {
        self.harness(harness).fallback_efforts
    }

    pub fn efforts_for_model(&self, harness: HarnessKind, model: &str) -> Option<Vec<String>> {
        self.harness(harness).model_efforts(harness, model)
    }

    pub fn codex_default_effort_for_model(&self, model: Option<&str>, preferred: &str) -> String {
        let preferred =
            normalized_string(preferred).unwrap_or_else(|| DEFAULT_REASONING_EFFORT.to_owned());
        let model = model.and_then(|model| self.model_for_harness(HarnessKind::Codex, model));
        if let Some(model) = model {
            if effort_list_contains(&model.efforts, &preferred) {
                return preferred;
            }
            if model.efforts.is_empty()
                && effort_list_contains(
                    &self.fallback_efforts_for_harness(HarnessKind::Codex),
                    &preferred,
                )
            {
                return preferred;
            }
            return normalized_string(model.default_effort.as_deref().unwrap_or(""))
                .unwrap_or_else(|| DEFAULT_REASONING_EFFORT.to_owned());
        }
        if effort_list_contains(
            &self.fallback_efforts_for_harness(HarnessKind::Codex),
            &preferred,
        ) {
            preferred
        } else {
            DEFAULT_REASONING_EFFORT.to_owned()
        }
    }

    pub fn model_is_text_only(&self, harness: HarnessKind, model: Option<&str>) -> bool {
        model
            .and_then(|id| self.model_for_harness(harness, id))
            .is_some_and(|model| model.is_text_only())
    }

    pub(crate) fn validate_image_input(
        &self,
        harness: HarnessKind,
        model: Option<&str>,
    ) -> Result<()> {
        let Some(model) = model.and_then(|id| self.model_for_harness(harness, id)) else {
            return Ok(());
        };
        if let Some(inputs) = &model.input_modalities
            && !inputs
                .iter()
                .any(|input| input.eq_ignore_ascii_case("image"))
        {
            let capabilities = if model.is_text_only() {
                "is advertised as text-only"
            } else {
                "does not advertise image input"
            };
            bail!(UnsupportedImageInput {
                harness: harness.real_kind().display_name(),
                model: model.value,
                capabilities,
            });
        }
        Ok(())
    }

    pub fn speed_capability(
        &self,
        model: Option<&str>,
        speed: CodexServiceTier,
    ) -> CodexFastCapability {
        if speed == CodexServiceTier::Standard {
            return CodexFastCapability::Supported;
        }
        let Some(model) = model.and_then(|id| self.model_for_harness(HarnessKind::Codex, id))
        else {
            return CodexFastCapability::Unknown;
        };
        if speed == CodexServiceTier::Fast {
            model.codex_fast
        } else {
            model.codex_ultrafast
        }
    }

    pub fn speed_downgrade(
        &self,
        model: Option<&str>,
        current: CodexServiceTier,
    ) -> Option<CodexServiceTier> {
        if self.speed_capability(model, current) != CodexFastCapability::Unsupported {
            return None;
        }
        let fast_supported =
            self.speed_capability(model, CodexServiceTier::Fast) == CodexFastCapability::Supported;
        Some(
            if current == CodexServiceTier::UltraFast && fast_supported {
                CodexServiceTier::Fast
            } else {
                CodexServiceTier::Standard
            },
        )
    }

    fn model_for_harness(&self, harness: HarnessKind, model: &str) -> Option<HarnessModel> {
        self.harness(harness)
            .models
            .into_iter()
            .find(|entry| entry.value == model)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HarnessCatalogEntry {
    #[serde(default)]
    pub models: Vec<HarnessModel>,
    #[serde(default)]
    pub fallback_efforts: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub antigravity_model_labels: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub opencode_agents: Vec<String>,
    /// IDs from the standalone listing, before session and targeted probe additions.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) opencode_listed_models: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) generation: Option<u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) effort_generations: BTreeMap<String, u64>,
    /// Models whose effort list came from an authoritative probe during the
    /// current discovery pass. Merge must not restore stale cached variants
    /// for these entries, even when the discovered list is empty.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) discovered_effort_models: BTreeSet<String>,
}

impl HarnessCatalogEntry {
    fn accepts_effort_probe(
        &self,
        model: &str,
        list_generation: Option<u64>,
        started: u64,
    ) -> bool {
        // An overlapping bulk refresh can start before the probe and publish after it.
        self.effort_generations
            .get(model)
            .is_none_or(|stamp| *stamp <= started)
            && (self.generation == list_generation || self.models.iter().any(|m| m.value == model))
    }

    pub(crate) fn merge_effort_updates(&mut self, other: &Self) {
        for model in &mut self.models {
            let id = &model.value;
            if let Some(&stamp) = other.effort_generations.get(id)
                && self
                    .effort_generations
                    .get(id)
                    .is_none_or(|current| *current < stamp)
                && let Some(old) = other.models.iter().find(|m| m.value == *id)
            {
                model.efforts.clone_from(&old.efforts);
                self.effort_generations.insert(id.clone(), stamp);
                self.discovered_effort_models.insert(id.clone());
            }
        }
    }
    pub(crate) fn publish(&mut self, mut incoming: Self) {
        if incoming.generation >= self.generation {
            incoming.merge_effort_updates(self);
            *self = incoming;
        } else {
            self.merge_effort_updates(&incoming);
        }
    }
    pub(crate) fn model_efforts(&self, harness: HarnessKind, model: &str) -> Option<Vec<String>> {
        if harness.real_kind() == HarnessKind::Antigravity {
            return self.antigravity_model_efforts(model);
        }
        if harness.real_kind() == HarnessKind::Muse
            && !self.discovered_effort_models.contains(model)
        {
            return None;
        }
        self.models
            .iter()
            .find(|entry| entry.value == model)
            .map(|entry| entry.efforts.clone())
    }

    fn apply_static_fallbacks(&mut self, harness: HarnessKind) {
        let fallback = fallback_harness_catalog_info(harness);
        if self.fallback_efforts.is_empty() {
            self.fallback_efforts = fallback.efforts();
        }
        if self.models.is_empty() && !fallback.models.is_empty() {
            self.models = fallback.models();
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HarnessModel {
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_modalities: Option<Vec<String>>,
    #[serde(default)]
    pub efforts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<String>,
    #[serde(default, skip_serializing_if = "CodexFastCapability::is_unknown")]
    pub codex_fast: CodexFastCapability,
    #[serde(default, skip_serializing_if = "CodexFastCapability::is_unknown")]
    pub codex_ultrafast: CodexFastCapability,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodexFastCapability {
    Supported,
    Unsupported,
    #[default]
    Unknown,
}

impl CodexFastCapability {
    pub fn is_unknown(&self) -> bool {
        *self == Self::Unknown
    }
}

impl HarnessModel {
    // Discovery and ACP can each omit details known to the other source.
    fn fill_missing_details(&mut self, previous: &Self) {
        self.fill_missing_metadata(previous);
        if self.efforts.is_empty() {
            self.efforts.clone_from(&previous.efforts);
        }
    }

    fn fill_missing_metadata(&mut self, previous: &Self) {
        if self.display.is_none() {
            self.display.clone_from(&previous.display);
        }
        if self.default_effort.is_none() {
            self.default_effort.clone_from(&previous.default_effort);
        }
    }

    fn is_text_only(&self) -> bool {
        self.input_modalities.as_ref().is_some_and(|inputs| {
            !inputs.is_empty()
                && inputs
                    .iter()
                    .all(|input| input.eq_ignore_ascii_case("text"))
        })
    }

    pub(crate) fn plain(value: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            display: None,
            is_default: false,
            context_window_tokens: None,
            input_modalities: None,
            efforts: Vec::new(),
            default_effort: None,
            codex_fast: CodexFastCapability::Unknown,
            codex_ultrafast: CodexFastCapability::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MuseDiscovery {
    Fresh,
    Empty,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelDiscoveryStatus {
    Success,
    Failure(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelDiscoveryOutcome {
    pub harness: HarnessKind,
    pub status: ModelDiscoveryStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogRefresh {
    pub(crate) muse: Option<(u64, MuseDiscovery)>,
    pub fresh: Vec<HarnessKind>,
    pub catalog: HarnessCatalog,
    pub warnings: Vec<String>,
    /// Structured per-provider discovery results for the whole-list pass.
    /// Local problems (cache lock/save, launch settings, partial effort
    /// discovery) never appear here as failures.
    pub outcomes: Vec<ModelDiscoveryOutcome>,
    /// Diagnostics that are not provider discovery failures. These keep
    /// their ordinary warning behavior in the TUI.
    pub local_warnings: Vec<String>,
}

fn record_discovery_outcome(
    outcomes: &mut Vec<ModelDiscoveryOutcome>,
    harness: HarnessKind,
    status: ModelDiscoveryStatus,
) {
    let harness = harness.real_kind();
    if let Some(existing) = outcomes.iter_mut().find(|o| o.harness == harness) {
        existing.status = status;
    } else {
        outcomes.push(ModelDiscoveryOutcome { harness, status });
    }
}

pub fn load_tui_model_catalog(base: &Utf8Path) -> (HarnessCatalog, Option<String>) {
    let path = tui_model_catalog_path(base);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return (HarnessCatalog::with_static_fallbacks(), None);
        }
        Err(error) => {
            return (
                HarnessCatalog::with_static_fallbacks(),
                Some(format!("TUI model catalog ignored at {path}: {error}")),
            );
        }
    };

    let parsed = serde_json::from_str::<HarnessCatalog>(&text);
    match parsed {
        Ok(mut catalog) => {
            catalog.ensure_static_fallbacks();
            let scrubbed_probe = scrub_probe_model_catalog(&mut catalog);
            if scrubbed_probe {
                catalog.ensure_static_fallbacks();
            }
            (
                catalog,
                scrubbed_probe
                    .then(|| format!("TUI model catalog scrubbed probe fake entries at {path}")),
            )
        }
        Err(error) => (
            HarnessCatalog::with_static_fallbacks(),
            Some(format!("TUI model catalog ignored at {path}: {error}")),
        ),
    }
}

pub fn save_tui_model_catalog(base: &Utf8Path, catalog: &HarnessCatalog) -> Result<()> {
    write_json(tui_model_catalog_path(base), catalog)
}

impl HarnessCatalog {
    /// Merge the model/variant choices advertised by an ACP session into the
    /// cached catalog. The provider session remains authoritative at runtime;
    /// this preserves learned display names and variant ordering for later
    /// previews and pickers.
    pub(crate) fn learn_acp_session(&mut self, session: &crate::acp::Session) -> bool {
        if session.provider() == crate::acp::provider::Provider::Antigravity {
            return false;
        }
        let discovered = self.harness(session.provider().harness_kind());
        let Some(learned) = session.model_catalog(&discovered) else {
            return false;
        };
        let entry = self
            .harnesses
            .entry(session.provider().harness_kind())
            .or_default();
        let agents = learned.opencode_agents;
        let mut changed = !agents.is_empty() && agents != entry.opencode_agents;
        if changed {
            entry.opencode_agents = agents;
        }
        if let Some(model) = session.current_value("model") {
            changed |= entry.discovered_effort_models.insert(model.to_owned());
        }
        for model in learned.models {
            let Some(existing) = entry
                .models
                .iter_mut()
                .find(|existing| existing.value == model.value)
            else {
                entry.models.push(model);
                changed = true;
                continue;
            };
            let mut updated = HarnessModel {
                display: model.display,
                efforts: model.efforts,
                default_effort: model.default_effort,
                ..existing.clone()
            };
            updated.fill_missing_metadata(existing);
            changed |= updated != *existing;
            *existing = updated;
        }
        changed
    }
}

pub(crate) fn persist_acp_session_catalog(
    base: &Utf8Path,
    session: &crate::acp::Session,
) -> Result<bool> {
    if session.provider() == crate::acp::provider::Provider::Antigravity {
        return Ok(false);
    }
    let _lock = catalog_lock(base)?;
    let (mut catalog, warning) = load_tui_model_catalog(base);
    if let Some(warning) = warning {
        bail!("{warning}")
    }
    if !catalog.learn_acp_session(session) {
        return Ok(false);
    }
    if let Some(model) = session.current_value("model") {
        catalog
            .harnesses
            .entry(session.provider().harness_kind())
            .or_default()
            .effort_generations
            .insert(model.to_owned(), generation());
    }
    save_tui_model_catalog(base, &catalog)?;
    Ok(true)
}

pub fn tui_model_catalog_path(base: &Utf8Path) -> Utf8PathBuf {
    forgra_root(base).join(CATALOG_FILE)
}

fn generation() -> u64 {
    time::OffsetDateTime::now_utc().unix_timestamp_nanos() as u64
}
fn catalog_lock(base: &Utf8Path) -> Result<std::fs::File> {
    let path = tui_model_catalog_path(base).with_extension("lock");
    std::fs::create_dir_all(forgra_root(base))?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    lock.lock()?;
    Ok(lock)
}

pub async fn refresh_tui_model_catalog(
    base: Utf8PathBuf,
    cached: HarnessCatalog,
) -> CatalogRefresh {
    refresh_progressively(base, cached, Vec::new(), None, |_| {}).await
}

pub(crate) async fn refresh_progressively(
    base: Utf8PathBuf,
    cached: HarnessCatalog,
    priority: Vec<String>,
    unchanged: Option<BTreeSet<String>>,
    publish: impl FnMut(&CatalogRefresh),
) -> CatalogRefresh {
    #[cfg(test)]
    let muse = std::future::ready(None);
    #[cfg(not(test))]
    let muse = {
        let workspace = base.clone();
        async move {
            Some(
                discover_harness_catalog(&workspace, HarnessKind::Muse)
                    .await
                    .map(|(entry, _)| entry),
            )
        }
    };
    refresh_with_muse(base, cached, priority, unchanged, publish, muse).await
}

async fn refresh_with_muse(
    base: Utf8PathBuf,
    cached: HarnessCatalog,
    priority: Vec<String>,
    unchanged: Option<BTreeSet<String>>,
    mut publish: impl FnMut(&CatalogRefresh),
    muse: impl Future<Output = Option<Result<HarnessCatalogEntry>>>,
) -> CatalogRefresh {
    if let Err(error) = crate::runtime_config::check_launch_harness_settings(&base) {
        let warning = error.to_string();
        return CatalogRefresh {
            muse: Some((generation(), MuseDiscovery::Failed)),
            fresh: vec![],
            catalog: cached,
            warnings: vec![warning.clone()],
            outcomes: vec![],
            local_warnings: vec![warning],
        };
    }
    let started = generation();
    let mut report = CatalogRefresh {
        muse: None,
        fresh: vec![],
        catalog: cached,
        warnings: vec![],
        outcomes: vec![],
        local_warnings: vec![],
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let discover = |kind| {
        let tx = tx.clone();
        let base = base.clone();
        let priority = priority.clone();
        let unchanged = unchanged.as_ref();
        async move {
            if kind == HarnessKind::Claude && crate::commands::resolve_command("claude").is_err() {
                // A missing command is a failed check, but its detailed
                // diagnostic stays in Doctor rather than the warning list.
                let _ = tx.send((
                    kind,
                    Err(anyhow::anyhow!("claude command not found")),
                    false,
                ));
                return;
            }
            // Copilot discovery opens a native session. Unit tests only use
            // deterministic catalogs. The CLI fixtures install their own shim.
            if kind == HarnessKind::Copilot {
                if crate::commands::resolve_command("copilot").is_err() {
                    let _ = tx.send((
                        kind,
                        Err(anyhow::anyhow!("copilot command not found")),
                        false,
                    ));
                    return;
                }
                if cfg!(test) {
                    return;
                }
            }
            let result = if kind == HarnessKind::OpenCode {
                discover_opencode_catalog(&base, priority, unchanged, |entry| {
                    let _ = tx.send((kind, Ok((entry, vec![])), true));
                })
                .await
            } else {
                discover_harness_catalog(&base, kind).await
            };
            let _ = tx.send((kind, result, true));
        }
    };
    let codex = discover(HarnessKind::Codex);
    let antigravity = discover(HarnessKind::Antigravity);
    let opencode = discover(HarnessKind::OpenCode);
    let claude = discover(HarnessKind::Claude);
    let copilot = discover(HarnessKind::Copilot);
    // Move the last sender into the Muse worker so the collector finishes
    // when all provider probes have returned, including skipped probes.
    let muse = async move {
        if let Some(result) = muse.await {
            let _ = tx.send((HarnessKind::Muse, result.map(|entry| (entry, vec![])), true));
        }
    };
    let collect = async {
        let mut muse_failure: Option<String> = None;
        while let Some((kind, result, reportable)) = rx.recv().await {
            if kind == HarnessKind::Muse {
                report.muse = Some((started, MuseDiscovery::Failed));
            }
            let mut outcome_status: Option<ModelDiscoveryStatus> = None;
            let outcome_slot = &mut outcome_status;
            let result = result.and_then(|(mut entry, warnings)| {
                if kind == HarnessKind::Muse {
                    if entry.models.is_empty() {
                        report.muse = Some((started, MuseDiscovery::Empty));
                    }
                    scrub_probe_catalog_entry(&mut entry);
                    anyhow::ensure!(!entry.models.is_empty(), "Muse returned no usable models.");
                } else {
                    anyhow::ensure!(!entry.models.is_empty(), "empty model list");
                }
                report.local_warnings.extend(warnings.iter().cloned());
                report.warnings.extend(warnings);
                let _lock = match catalog_lock(&base) {
                    Ok(lock) => lock,
                    Err(error) => {
                        let warning = format!("TUI model catalog cache lock failed: {error:#}");
                        if !report.warnings.contains(&warning) {
                            report.warnings.push(warning.clone());
                            report.local_warnings.push(warning);
                        }
                        *outcome_slot = Some(ModelDiscoveryStatus::Success);
                        return Ok(());
                    }
                };
                let (disk, _) = load_tui_model_catalog(&base);
                // Reconcile durable entries before staging this result, so a failed
                // save cannot discard the last good in-memory snapshot.
                let current = &mut report.catalog;
                for (k, v) in disk.harnesses {
                    if k == HarnessKind::Muse && v.models.is_empty() {
                        continue;
                    }
                    if k == HarnessKind::OpenCode {
                        current.harnesses.entry(k).or_default().publish(v);
                    } else if v.generation.is_some()
                        && v.generation >= current.harnesses.get(&k).and_then(|h| h.generation)
                    {
                        if v.generation > Some(started) {
                            report.fresh.retain(|kind| *kind != k);
                        }
                        current.harnesses.insert(k, v);
                    }
                }
                entry.generation = Some(started);
                for model in &entry.discovered_effort_models {
                    entry.effort_generations.insert(model.clone(), started);
                }
                let stale = current.harnesses.get(&kind).and_then(|h| h.generation) > Some(started);
                let catalog = if stale {
                    if kind != HarnessKind::OpenCode {
                        return Ok(());
                    }
                    let mut updated = current.clone();
                    updated
                        .harnesses
                        .entry(kind)
                        .or_default()
                        .merge_effort_updates(&entry);
                    updated
                } else {
                    let (catalog, warnings) =
                        merge_catalog_results(current.clone(), [(kind, Ok(entry))]);
                    report.local_warnings.extend(warnings.iter().cloned());
                    report.warnings.extend(warnings);
                    catalog
                };
                if let Err(error) = save_tui_model_catalog(&base, &catalog) {
                    let warning = format!("TUI model catalog cache save failed: {error:#}");
                    if !report.warnings.contains(&warning) {
                        report.warnings.push(warning.clone());
                        report.local_warnings.push(warning);
                    }
                    if !stale {
                        *outcome_slot = Some(ModelDiscoveryStatus::Success);
                    }
                    return Ok(());
                }
                report.catalog = catalog;
                if kind == HarnessKind::Muse {
                    report.muse = Some((started, MuseDiscovery::Fresh));
                }
                if !stale {
                    *outcome_slot = Some(ModelDiscoveryStatus::Success);
                    if !report.fresh.contains(&kind) {
                        report.fresh.push(kind);
                    }
                }
                Ok(())
            });
            let mut failure_detail: Option<String> = None;
            if let Err(error) = result {
                let detail = crate::log_redaction::redact_secrets(&format!("{error:#}"));
                if kind == HarnessKind::Muse {
                    // Other workers may still reconcile a newer durable Muse catalog.
                    if crate::muse::empty_catalog_error(&error) {
                        report.muse = Some((started, MuseDiscovery::Empty));
                    }
                    muse_failure = Some(format!("{error}"));
                    failure_detail = Some(detail);
                } else {
                    if reportable {
                        report.warnings.push(format!(
                            "{} model discovery failed. Retaining previous choices. {}",
                            kind.display_name(),
                            detail
                        ));
                    }
                    failure_detail = Some(detail.clone());
                }
            }
            if let Some(stamp) = report
                .catalog
                .harnesses
                .get(&HarnessKind::Muse)
                .and_then(|entry| entry.generation)
                && stamp > started
            {
                report.muse = Some((stamp, MuseDiscovery::Fresh));
            }
            let superseded = report
                .catalog
                .harnesses
                .get(&kind)
                .and_then(|entry| entry.generation)
                .is_some_and(|stamp| stamp > started);
            if !superseded {
                if let Some(status) = outcome_status.take() {
                    record_discovery_outcome(&mut report.outcomes, kind, status);
                } else if let Some(detail) = failure_detail {
                    record_discovery_outcome(
                        &mut report.outcomes,
                        kind,
                        ModelDiscoveryStatus::Failure(detail),
                    );
                }
            }
            publish(&report);
        }
        if let Some(error) = muse_failure {
            let state = if report.catalog.harness(HarnessKind::Muse).models.is_empty() {
                "No cached models are available."
            } else {
                "Showing cached models."
            };
            report.warnings.push(format!("{error} {state}"));
        }
    };
    tokio::join!(codex, antigravity, opencode, claude, copilot, muse, collect);
    // A concurrent worker may have published a newer durable discovery after
    // an outcome was queued. Drop outcomes for providers that are now
    // superseded by that newer catalog generation.
    let superseded: BTreeSet<HarnessKind> = report
        .catalog
        .harnesses
        .iter()
        .filter(|(_, entry)| entry.generation.is_some_and(|stamp| stamp > started))
        .map(|(&kind, _)| kind.real_kind())
        .collect();
    report
        .outcomes
        .retain(|outcome| !superseded.contains(&outcome.harness.real_kind()));
    report.fresh.sort();
    report
}

pub fn merge_catalog_results(
    mut cached: HarnessCatalog,
    results: impl IntoIterator<Item = (HarnessKind, Result<HarnessCatalogEntry>)>,
) -> (HarnessCatalog, Vec<String>) {
    let mut warnings = Vec::new();
    if scrub_probe_model_catalog(&mut cached) {
        warnings
            .push("cached model catalog contained probe fake entries; ignoring them".to_owned());
    }
    for (harness, result) in results {
        match result {
            Ok(mut catalog) => {
                if scrub_probe_catalog_entry(&mut catalog) {
                    warnings.push(format!(
                        "{} model discovery returned probe fake entries; ignoring them",
                        harness.display_name()
                    ));
                }
                if harness.real_kind() == HarnessKind::Muse && catalog.models.is_empty() {
                    continue;
                }
                if harness.real_kind() == HarnessKind::OpenCode {
                    if let Some(previous) = cached.harnesses.get(&harness.real_kind()) {
                        catalog.merge_effort_updates(previous);
                        // Model listing does not include variants; retain the last
                        // successfully learned display names and effort ordering
                        // only for models the current effort probe did not observe.
                        for model in &mut catalog.models {
                            if let Some(old) =
                                previous.models.iter().find(|old| old.value == model.value)
                            {
                                if catalog.discovered_effort_models.contains(&model.value) {
                                    model.fill_missing_metadata(old);
                                } else {
                                    model.fill_missing_details(old);
                                }
                            }
                        }
                    }
                    if let Some(previous) = cached.harnesses.get(&harness.real_kind()) {
                        if catalog.opencode_agents.is_empty() {
                            catalog
                                .opencode_agents
                                .clone_from(&previous.opencode_agents);
                        }
                        catalog.discovered_effort_models.extend(
                            previous
                                .discovered_effort_models
                                .iter()
                                .filter(|id| catalog.models.iter().any(|m| &m.value == *id))
                                .cloned(),
                        );
                    }
                }
                cached.harnesses.insert(harness.real_kind(), catalog);
            }
            Err(error) => {
                warnings.push(format!(
                    "{} model discovery failed. Retaining previous choices. {}",
                    harness.display_name(),
                    crate::log_redaction::redact_secrets(&format!("{error:#}"))
                ));
            }
        }
    }
    cached.ensure_static_fallbacks();
    (cached, warnings)
}

fn scrub_probe_model_catalog(catalog: &mut HarnessCatalog) -> bool {
    let mut scrubbed = false;
    for entry in catalog.harnesses.values_mut() {
        scrubbed |= scrub_probe_catalog_entry(entry);
    }
    scrubbed
}

fn scrub_probe_catalog_entry(entry: &mut HarnessCatalogEntry) -> bool {
    let before = entry.models.len() + entry.antigravity_model_labels.len();
    entry.models.retain(|model| {
        if known_probe_model_signature(model) {
            entry.discovered_effort_models.remove(&model.value);
            entry.effort_generations.remove(&model.value);
            return false;
        }
        true
    });
    entry.antigravity_model_labels.retain(|id, label| {
        !known_probe_model_text(id)
            && !known_probe_model_text(label)
            && !known_probe_model_text(antigravity::model_choice(id, label).0)
    });
    entry.models.len() + entry.antigravity_model_labels.len() != before
}

fn known_probe_model_signature(model: &HarnessModel) -> bool {
    known_probe_model_text(&model.value)
        || model.display.as_deref().is_some_and(known_probe_model_text)
}

fn known_probe_model_text(value: &str) -> bool {
    let normalized = value.trim().to_ascii_lowercase();
    matches!(
        normalized.as_str(),
        "gpt-probe" | "gpt probe" | "gemini probe"
    )
}

pub fn parse_codex_debug_models(text: &str) -> Result<HarnessCatalogEntry> {
    parse_harness_models(text, HarnessKind::Codex, collect_codex_models)
}

pub fn parse_opencode_models(text: &str) -> Result<HarnessCatalogEntry> {
    let mut models = Vec::new();
    let mut seen = BTreeSet::new();
    for value in text
        .lines()
        .filter_map(|line| line.split_whitespace().next())
    {
        if !value.contains('/') || !seen.insert(value) {
            continue;
        }
        models.push(HarnessModel::plain(value));
    }
    if models.is_empty() {
        bail!("OpenCode model list was empty");
    }
    Ok(HarnessCatalogEntry {
        models,
        opencode_listed_models: seen.into_iter().map(str::to_owned).collect(),
        fallback_efforts: Vec::new(),
        ..Default::default()
    })
}

pub fn parse_antigravity_models(text: &str) -> Result<HarnessCatalogEntry> {
    let mut entry = HarnessCatalogEntry::default();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if let Some((id, label)) = line.split_once('\t') {
            entry.add_antigravity_choice(id, label);
        } else if line.ends_with(')') {
            entry.add_antigravity_choice(line, line);
        }
    }
    entry.set_antigravity_defaults();
    Ok(entry)
}

pub fn split_antigravity_model_effort(value: &str) -> Option<(String, String)> {
    let (id, label) = value.trim().split_once('\t').unwrap_or(("", value));
    let (model, effort) = antigravity::model_choice(id, label);
    Some((normalized_string(model)?, effort?.to_owned()))
}

fn parse_harness_models(
    text: &str,
    harness: HarnessKind,
    collect: fn(&Value, &mut Vec<HarnessModel>),
) -> Result<HarnessCatalogEntry> {
    let values = json_values_from_text(text)?;
    let mut models = Vec::new();
    for value in values {
        collect(&value, &mut models);
    }
    Ok(HarnessCatalogEntry {
        models: dedupe_models(models),
        fallback_efforts: fallback_harness_catalog_info(harness).efforts(),
        ..Default::default()
    })
}

async fn discover_harness_catalog(
    base: &Utf8Path,
    harness: HarnessKind,
) -> Result<(HarnessCatalogEntry, Vec<String>)> {
    let harness = harness.real_kind();
    match harness {
        HarnessKind::Codex => Ok((discover_codex_catalog(base).await?, Vec::new())),
        HarnessKind::Antigravity => Ok((
            discover_command_catalog(harness, ANTIGRAVITY_CATALOG_ARGS, parse_antigravity_models)
                .await?,
            Vec::new(),
        )),
        HarnessKind::Claude => {
            let program = crate::commands::resolve_command("claude")?;
            crate::claude::validate(&program, &Default::default()).await?;
            Ok((crate::acp::claude::discover(&program).await?, vec![]))
        }
        HarnessKind::Copilot => Ok((crate::acp::copilot::discover(true).await?, vec![])),
        HarnessKind::Muse => Ok((crate::muse::catalog().await?, vec![])),
        HarnessKind::OpenCode => discover_opencode_catalog(base, vec![], None, |_| {}).await,
        _ => unreachable!("real_kind normalizes fake harness variants"),
    }
}

async fn discover_opencode_catalog(
    base: &Utf8Path,
    priority: Vec<String>,
    unchanged: Option<&BTreeSet<String>>,
    publish: impl FnOnce(HarnessCatalogEntry),
) -> Result<(HarnessCatalogEntry, Vec<String>)> {
    let harness = HarnessKind::OpenCode;
    let mut attempt = 1;
    loop {
        let mut env = vec![("OPENCODE_DISABLE_AUTOUPDATE", "true")];
        if !crate::opencode_trust::repo_is_trusted(base) {
            env.push(("OPENCODE_DISABLE_PROJECT_CONFIG", "true"));
        }
        let result = run_catalog_command_with_env(harness, OPENCODE_CATALOG_ARGS, &env)
            .await
            .and_then(|output| parse_opencode_models(&output));
        if result.is_ok() || attempt == OPENCODE_DISCOVERY_ATTEMPTS {
            let mut entry = result.with_context(|| {
                format!(
                    "parsing {}",
                    catalog_command_label(harness, OPENCODE_CATALOG_ARGS)
                )
            })?;
            if unchanged == Some(&entry.opencode_listed_models) {
                return Ok((entry, vec![]));
            }
            publish(entry.clone());
            let mut models: Vec<String> = entry
                .models
                .iter()
                .map(|model| model.value.clone())
                .collect();
            models.sort_by_key(|id| priority.iter().position(|p| p == id).unwrap_or(usize::MAX));
            let mut warnings = Vec::new();
            match crate::acp::discover_opencode_model_efforts_report(base, &models).await {
                Ok(discovery) => {
                    entry.opencode_agents = discovery.agents;
                    apply_opencode_efforts(&mut entry, &discovery.efforts);
                    warnings.extend(
                        discovery
                            .warnings
                            .into_iter()
                            .map(|warning| crate::log_redaction::redact_secrets(&warning)),
                    );
                }
                Err(error) => warnings.push(format!(
                    "OpenCode effort discovery failed. Effort variants may be incomplete. {}",
                    crate::log_redaction::redact_secrets(&format!("{error:#}"))
                )),
            }
            return Ok((entry, warnings));
        }
        attempt += 1;
        tokio::time::sleep(OPENCODE_DISCOVERY_RETRY_DELAY).await;
    }
}

pub(crate) async fn probe_selected_opencode_model(
    base: &Utf8Path,
    model: String,
    list_generation: Option<u64>,
) -> Result<HarnessCatalogEntry> {
    crate::runtime_config::check_launch_harness_settings(base)?;
    let started = generation();
    let discovered =
        crate::acp::discover_opencode_model_efforts_report(base, std::slice::from_ref(&model))
            .await?;
    anyhow::ensure!(
        discovered.efforts.contains_key(&model),
        "OpenCode could not verify {model}. {}",
        discovered.warnings.join(" ")
    );
    let _lock = catalog_lock(base)?;
    let (mut catalog, warning) = load_tui_model_catalog(base);
    if let Some(warning) = warning {
        bail!("{warning}")
    }
    let entry = catalog.harnesses.entry(HarnessKind::OpenCode).or_default();
    if !entry.accepts_effort_probe(&model, list_generation, started) {
        return Ok(entry.clone());
    }
    if !entry.models.iter().any(|m| m.value == model) {
        entry.models.push(HarnessModel::plain(model.clone()));
    }
    apply_opencode_efforts(entry, &discovered.efforts);
    if entry.generation <= Some(started) && !discovered.agents.is_empty() {
        entry.opencode_agents = discovered.agents;
    }
    entry.effort_generations.insert(model, started);
    let updated = entry.clone();
    save_tui_model_catalog(base, &catalog)?;
    Ok(updated)
}

fn apply_opencode_efforts(
    entry: &mut HarnessCatalogEntry,
    efforts: &BTreeMap<String, Vec<String>>,
) {
    let mut discovered = BTreeSet::new();
    for model in &mut entry.models {
        if let Some(values) = efforts.get(&model.value) {
            model.efforts = values.clone();
            discovered.insert(model.value.clone());
        }
    }
    entry.discovered_effort_models.extend(discovered);
}

async fn discover_command_catalog(
    harness: HarnessKind,
    args: &[&str],
    parse: fn(&str) -> Result<HarnessCatalogEntry>,
) -> Result<HarnessCatalogEntry> {
    let output = run_catalog_command(harness, args).await?;
    parse(&output).with_context(|| format!("parsing `{}`", catalog_command_label(harness, args)))
}

pub(crate) fn codex_fallback_models(role: Option<HarnessRole>) -> &'static [&'static str] {
    match role {
        Some(HarnessRole::Git | HarnessRole::ImplementLow) => &[
            CODEX_GIT_FALLBACK_MODEL,
            CODEX_FALLBACK_MODEL,
            CODEX_LUNA_FALLBACK_MODEL,
        ],
        _ => &[
            CODEX_FALLBACK_MODEL,
            CODEX_GIT_FALLBACK_MODEL,
            CODEX_LUNA_FALLBACK_MODEL,
        ],
    }
}

async fn discover_codex_catalog(base: &Utf8Path) -> Result<HarnessCatalogEntry> {
    let mut client =
        tokio::time::timeout(DISCOVERY_TIMEOUT, CodexProcessPool::global().borrow(base)).await??;
    client.initialize().await?;
    let mut cursor = None;
    let mut seen_cursors = BTreeSet::new();
    let mut pages = 0usize;
    let mut models = Vec::new();
    loop {
        if pages >= CODEX_CATALOG_MAX_PAGES {
            bail!("Codex model discovery exceeded {CODEX_CATALOG_MAX_PAGES} page limit");
        }
        pages += 1;
        let page = client
            .list_models(
                false,
                Some(CODEX_CATALOG_PAGE_SIZE as u64),
                cursor.as_deref(),
                DISCOVERY_TIMEOUT,
            )
            .await
            .context("calling codex app-server model/list")?;
        collect_codex_models(codex_model_page_data(&page), &mut models);
        if models.len() > CODEX_CATALOG_MAX_MODELS {
            bail!("Codex model discovery exceeded {CODEX_CATALOG_MAX_MODELS} model limit");
        }
        let next_cursor = codex_next_cursor(&page)?;
        if codex_page_has_more(&page) && next_cursor.is_none() {
            bail!("Codex model discovery indicated another page but did not return nextCursor");
        }
        let Some(next_cursor) = next_cursor else {
            break;
        };
        if !seen_cursors.insert(next_cursor.clone()) {
            bail!("Codex model discovery returned repeated nextCursor '{next_cursor}'");
        }
        if pages >= CODEX_CATALOG_MAX_PAGES {
            bail!("Codex model discovery exceeded {CODEX_CATALOG_MAX_PAGES} page limit");
        }
        cursor = Some(next_cursor);
    }
    Ok(HarnessCatalogEntry {
        models: dedupe_models(models),
        fallback_efforts: fallback_harness_catalog_info(HarnessKind::Codex).efforts(),
        ..Default::default()
    })
}

fn codex_model_page_data(page: &Value) -> &Value {
    page.get("data").unwrap_or(page)
}

fn codex_next_cursor(page: &Value) -> Result<Option<String>> {
    match page.get("nextCursor") {
        Some(Value::String(cursor)) => {
            Ok(normalized_string(cursor).filter(|cursor| !cursor.is_empty()))
        }
        Some(Value::Null) | None => Ok(None),
        Some(_) => bail!("Codex model discovery returned non-string nextCursor"),
    }
}

fn codex_page_has_more(page: &Value) -> bool {
    ["hasMore", "has_more", "hasNextPage", "has_next_page"]
        .iter()
        .any(|key| page.get(*key).and_then(Value::as_bool).unwrap_or(false))
}

async fn run_catalog_command(harness: HarnessKind, args: &[&str]) -> Result<String> {
    run_catalog_command_with_env(harness, args, &[]).await
}

async fn run_catalog_command_with_env(
    harness: HarnessKind,
    args: &[&str],
    env: &[(&str, &str)],
) -> Result<String> {
    let command = harness.command_name();
    let executable = resolve_command(command)?;
    let mut child = catalog_command(harness, executable, args);
    for (key, value) in env {
        child.env(key, value);
    }
    let output = tokio::time::timeout(DISCOVERY_TIMEOUT, child.output())
        .await
        .map_err(|_| anyhow!("{command} catalog command timed out"))?
        .with_context(|| format!("running {command} catalog command"))?;
    if !output.status.success() {
        bail!(
            "{} {} exited with status {}: {}",
            command,
            args.join(" "),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn catalog_command(harness: HarnessKind, executable: impl AsRef<OsStr>, args: &[&str]) -> Command {
    let mut command = crate::commands::background_harness_command(harness, executable);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

fn catalog_command_label(harness: HarnessKind, args: &[&str]) -> String {
    format!("{} {}", harness.command_name(), args.join(" "))
}

#[cfg(test)]
fn fallback_harness_catalog(harness: HarnessKind) -> HarnessCatalogEntry {
    let fallback = fallback_harness_catalog_info(harness);
    HarnessCatalogEntry {
        models: fallback.models(),
        fallback_efforts: fallback.efforts(),
        ..Default::default()
    }
}

fn fallback_harness_catalog_info(harness: HarnessKind) -> FallbackHarnessCatalogEntryInfo {
    let harness = harness.real_kind();
    FALLBACK_HARNESS_CATALOGS
        .iter()
        .copied()
        .find(|info| info.harness == harness)
        .expect("all real harnesses have fallback catalog metadata")
}

fn collect_codex_models(value: &Value, models: &mut Vec<HarnessModel>) {
    collect_model_values(value, models, collect_codex_model);
}

pub fn codex_models_from_value(value: &Value) -> Vec<HarnessModel> {
    let mut models = Vec::new();
    collect_codex_models(value, &mut models);
    dedupe_models(models)
}

fn collect_codex_model(object: &Map<String, Value>, models: &mut Vec<HarnessModel>) {
    if hidden_model(object) {
        return;
    }
    let Some(slug) = first_string(
        object,
        &["slug", "model", "id", "name", "model_slug", "model_id"],
    ) else {
        return;
    };
    let efforts = first_value(
        object,
        &[
            "supported_efforts",
            "supportedReasoningEfforts",
            "efforts",
            "supported_reasoning_efforts",
            "reasoning_efforts",
        ],
    )
    .map(efforts_from_value)
    .unwrap_or_default();
    let mut model = discovered_model(object, slug, efforts);
    model.codex_fast = speed_capability_from_object(object, &["fast", "priority"]);
    model.codex_ultrafast = speed_capability_from_object(object, &["ultrafast"]);
    models.push(model);
}

fn collect_model_values(
    value: &Value,
    models: &mut Vec<HarnessModel>,
    collect_object: fn(&Map<String, Value>, &mut Vec<HarnessModel>),
) {
    match value {
        Value::Array(values) => {
            for value in values {
                collect_model_values(value, models, collect_object);
            }
        }
        Value::Object(object) => {
            if let Some(values) = object.get("models") {
                collect_model_values(values, models, collect_object);
                return;
            }
            collect_object(object, models);
        }
        _ => {}
    }
}

fn discovered_model(
    object: &Map<String, Value>,
    value: String,
    efforts: Vec<String>,
) -> HarnessModel {
    let display = first_string(object, MODEL_DISPLAY_KEYS).filter(|display| display != &value);
    HarnessModel {
        value,
        display,
        is_default: bool_field(object, MODEL_DEFAULT_KEYS),
        context_window_tokens: context_window_tokens_from_object(object),
        input_modalities: input_modalities_from_object(object),
        efforts,
        default_effort: first_string(object, MODEL_DEFAULT_EFFORT_KEYS),
        codex_fast: CodexFastCapability::Unknown,
        codex_ultrafast: CodexFastCapability::Unknown,
    }
}

fn speed_capability_from_object(
    object: &Map<String, Value>,
    names: &[&str],
) -> CodexFastCapability {
    const KEYS: &[&str] = &["serviceTiers", "service_tiers"];
    let tier_metadata = KEYS.iter().find_map(|key| object.get(*key)).or_else(|| {
        ["model", "metadata", "capabilities"]
            .iter()
            .filter_map(|key| object.get(*key).and_then(Value::as_object))
            .find_map(|nested| KEYS.iter().find_map(|key| nested.get(*key)))
    });
    let Some(tiers) = tier_metadata.filter(|value| !value.is_null()) else {
        return CodexFastCapability::Unknown;
    };
    if value_mentions_tier(tiers, names) {
        CodexFastCapability::Supported
    } else {
        CodexFastCapability::Unsupported
    }
}

fn value_mentions_tier(value: &Value, names: &[&str]) -> bool {
    let matches = |s: &str| names.iter().any(|name| s.eq_ignore_ascii_case(name));
    match value {
        Value::String(value) => matches(value),
        Value::Array(values) => values.iter().any(|value| value_mentions_tier(value, names)),
        Value::Object(object) => object.iter().any(|(key, value)| {
            matches(key) || (key != "description" && value_mentions_tier(value, names))
        }),
        _ => false,
    }
}

fn input_modalities_from_object(object: &Map<String, Value>) -> Option<Vec<String>> {
    let keys = [
        "inputModalities",
        "input_modalities",
        "input_modalities_supported",
        "supportedInputModalities",
        "supported_input_modalities",
    ];
    std::iter::once(object)
        .chain(
            ["model", "metadata", "capabilities"]
                .iter()
                .filter_map(|key| object.get(*key)?.as_object()),
        )
        .find_map(|object| {
            let value = first_value(object, &keys).or_else(|| object.get("modalities"))?;
            parse_input_modalities(value.get("input").unwrap_or(value))
        })
        .or_else(|| parse_input_modalities(object.get("capabilities")?.get("input")?))
}

fn parse_input_modalities(value: &Value) -> Option<Vec<String>> {
    match value {
        Value::String(name) => Some(vec![normalized_string(name)?]),
        Value::Array(values) => values.iter().map(string_from_value).collect(),
        Value::Object(object) => {
            if let Some(list) = first_value(object, &["values", "variants"]) {
                return parse_input_modalities(list);
            }
            object.get("image")?.as_bool()?;
            Some(
                object
                    .iter()
                    .filter(|(_, enabled)| enabled.as_bool() == Some(true))
                    .map(|(name, _)| name.clone())
                    .collect(),
            )
        }
        _ => None,
    }
}

fn context_window_tokens_from_object(object: &Map<String, Value>) -> Option<u64> {
    context_window_tokens_direct_from_object(object).or_else(|| {
        ["model", "limits", "metadata", "capabilities"]
            .iter()
            .filter_map(|key| object.get(*key).and_then(Value::as_object))
            .find_map(context_window_tokens_direct_from_object)
    })
}

fn context_window_tokens_direct_from_object(object: &Map<String, Value>) -> Option<u64> {
    first_value(
        object,
        &[
            "context_window_tokens",
            "contextWindowTokens",
            "contextWindowTokenLimit",
            "context_window_token_limit",
            "context_window",
            "contextWindow",
            "max_context_tokens",
            "maxContextTokens",
            "max_input_tokens",
            "maxInputTokens",
        ],
    )
    .and_then(context_window_tokens_from_value)
}

fn context_window_tokens_from_value(value: &Value) -> Option<u64> {
    match value {
        Value::Number(_) => value.as_u64(),
        Value::String(value) => value.trim().parse::<u64>().ok(),
        Value::Object(object) => first_value(
            object,
            &[
                "tokens",
                "token_limit",
                "tokenLimit",
                "context_window_tokens",
                "contextWindowTokens",
                "max_tokens",
                "maxTokens",
            ],
        )
        .and_then(context_window_tokens_from_value),
        _ => None,
    }
}

fn hidden_model(object: &Map<String, Value>) -> bool {
    if object
        .get("hidden")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return true;
    }
    if object
        .get("visible")
        .and_then(Value::as_bool)
        .is_some_and(|visible| !visible)
    {
        return true;
    }
    object
        .get("visibility")
        .and_then(Value::as_str)
        .is_some_and(|visibility| visibility.trim().eq_ignore_ascii_case("hide"))
}

fn first_value<'a>(object: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|key| object.get(*key))
}

fn first_string(object: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter()
        .filter_map(|key| object.get(*key))
        .find_map(string_from_value)
}

fn string_from_value(value: &Value) -> Option<String> {
    match value {
        Value::String(value) => normalized_string(value),
        Value::Object(object) => first_string(
            object,
            &[
                "id",
                "name",
                "value",
                "slug",
                "reasoningEffort",
                "reasoning_effort",
            ],
        ),
        _ => None,
    }
}

fn normalized_string(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn bool_field(object: &Map<String, Value>, keys: &[&str]) -> bool {
    keys.iter()
        .filter_map(|key| object.get(*key))
        .find_map(Value::as_bool)
        .unwrap_or(false)
}

fn efforts_from_value(value: &Value) -> Vec<String> {
    let mut efforts = Vec::new();
    match value {
        Value::String(value) => push_unique(&mut efforts, value),
        Value::Array(values) => {
            for value in values {
                if let Some(effort) = string_from_value(value) {
                    push_unique(&mut efforts, &effort);
                }
            }
        }
        Value::Object(object) => {
            if let Some(values) = object.get("values").or_else(|| object.get("variants")) {
                efforts.extend(efforts_from_value(values));
            } else {
                for key in object.keys() {
                    push_unique(&mut efforts, key);
                }
            }
        }
        _ => {}
    }
    efforts
}

fn push_unique(values: &mut Vec<String>, value: &str) {
    if let Some(value) = normalized_string(value)
        && !values.iter().any(|existing| existing == &value)
    {
        values.push(value);
    }
}

fn effort_list_contains(efforts: &[String], effort: &str) -> bool {
    efforts
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(effort))
}

fn dedupe_models(models: Vec<HarnessModel>) -> Vec<HarnessModel> {
    let mut seen = BTreeSet::new();
    let mut deduped = Vec::new();
    for model in models {
        if seen.insert(model.value.clone()) {
            deduped.push(model);
        }
    }
    deduped
}

fn json_values_from_text(text: &str) -> Result<Vec<Value>> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        bail!("catalog output was empty");
    }
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        return Ok(vec![value]);
    }

    let mut stream_values = Vec::new();
    let stream = serde_json::Deserializer::from_str(trimmed).into_iter::<Value>();
    for value in stream {
        match value {
            Ok(value) => stream_values.push(value),
            Err(_) => {
                stream_values.clear();
                break;
            }
        }
    }
    if !stream_values.is_empty() {
        return Ok(stream_values);
    }

    let blocks = json_object_blocks(trimmed);
    let values = blocks
        .iter()
        .filter_map(|block| serde_json::from_str::<Value>(block).ok())
        .collect::<Vec<_>>();
    if values.is_empty() {
        bail!("catalog output did not contain parseable JSON");
    }
    Ok(values)
}

fn json_object_blocks(text: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut start = None;
    let mut depth = 0_u32;
    let mut in_string = false;
    let mut escaped = false;
    for (index, ch) in text.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => {
                if depth == 0 {
                    start = Some(index);
                }
                depth += 1;
            }
            '}' if depth > 0 => {
                depth -= 1;
                if depth == 0
                    && let Some(start) = start.take()
                {
                    blocks.push(text[start..index + ch.len_utf8()].to_owned());
                }
            }
            _ => {}
        }
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifacts::set_before_persist_fault_hook;
    use crate::test_support::{ENV_LOCK, temp_utf8_dir};
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};
    use std::sync::MutexGuard;
    use std::{env, fs};
    use tokio::io::AsyncReadExt;

    #[test]
    fn catalog_discovery_dispatch_follows_real_harnesses() {
        assert_eq!(
            HarnessKind::REAL_HARNESSES,
            &[
                HarnessKind::Codex,
                HarnessKind::Antigravity,
                HarnessKind::OpenCode,
                HarnessKind::Muse,
                HarnessKind::Claude,
                HarnessKind::Copilot,
            ]
        );
        assert_eq!(
            catalog_command_label(HarnessKind::Antigravity, ANTIGRAVITY_CATALOG_ARGS),
            "agy models"
        );
        assert_eq!(
            catalog_command_label(HarnessKind::OpenCode, OPENCODE_CATALOG_ARGS),
            "opencode models --standalone"
        );
    }

    #[tokio::test]
    async fn direct_discovery_dispatch_uses_static_and_command_fallbacks() {
        let (_temp, root) = temp_utf8_dir();
        let shim_dir = root.join("bin").into_std_path_buf();
        fs::create_dir_all(&shim_dir).unwrap();
        write_catalog_shim(&shim_dir, "agy", false);
        let _env = PathEnvGuard::prepend(&shim_dir);

        assert!(
            discover_harness_catalog(&root, HarnessKind::Antigravity)
                .await
                .is_err()
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn catalog_command_has_a_hidden_console() {
        let Some(record) = crate::test_support::fake_harness_record(
            "harness_catalog::tests::catalog_command_has_a_hidden_console",
            "agy",
            "console-probe",
        ) else {
            return;
        };
        run_catalog_command(HarnessKind::Antigravity, ANTIGRAVITY_CATALOG_ARGS)
            .await
            .unwrap();
        crate::test_support::assert_hidden_consoles(&record, &["agy"]);
    }

    #[tokio::test]
    async fn catalog_commands_capture_stdout_and_stderr() {
        let (_temp, root) = temp_utf8_dir();
        let shim_dir = root.join("bin").into_std_path_buf();
        fs::create_dir_all(&shim_dir).unwrap();
        let executable = write_catalog_shim(&shim_dir, "agy", true);

        let mut command = catalog_command(
            HarnessKind::Antigravity,
            executable,
            ANTIGRAVITY_CATALOG_ARGS,
        );
        let mut child = command.spawn().unwrap();
        let mut stdout = child.stdout.take().expect("catalog stdout is piped");
        let mut stderr = child.stderr.take().expect("catalog stderr is piped");
        let mut stdout_text = String::new();
        let mut stderr_text = String::new();
        stdout.read_to_string(&mut stdout_text).await.unwrap();
        stderr.read_to_string(&mut stderr_text).await.unwrap();
        let status = child.wait().await.unwrap();

        assert!(status.success());
        assert!(stdout_text.contains("Gemini Shim"), "{stdout_text}");
        assert!(stderr_text.contains("captured agy stderr"), "{stderr_text}");
    }

    #[test]
    fn saved_argon_selection_keeps_legacy_qualifier_without_adding_a_choice() {
        let catalog = HarnessCatalog::with_static_fallbacks().harness(HarnessKind::Antigravity);
        assert_eq!(
            catalog.antigravity_selection(Some("Orchestrator"), Some("Argon")),
            (Some("Orchestrator (Argon)".into()), None)
        );
        assert!(
            catalog
                .models
                .iter()
                .all(|model| model.value != "Orchestrator (Argon)")
        );
    }

    #[test]
    fn fallback_catalog_metadata_covers_real_harnesses() {
        assert_eq!(
            FALLBACK_HARNESS_CATALOGS
                .iter()
                .map(|info| info.harness)
                .collect::<Vec<_>>(),
            HarnessKind::REAL_HARNESSES.to_vec()
        );
        for info in FALLBACK_HARNESS_CATALOGS {
            assert_eq!(
                fallback_harness_catalog(info.harness).fallback_efforts,
                info.efforts()
            );
        }
        let antigravity = fallback_harness_catalog(HarnessKind::Antigravity);
        assert_eq!(
            antigravity
                .models
                .iter()
                .map(|model| (
                    model.value.as_str(),
                    model.efforts.iter().map(String::as_str).collect::<Vec<_>>(),
                    model.is_default,
                    model.default_effort.as_deref()
                ))
                .collect::<Vec<_>>(),
            [
                (
                    "Gemini Neon",
                    vec!["Low", "Medium", "High", "XHigh"],
                    true,
                    Some("High")
                ),
                ("Gemini Carbon", vec!["Low", "Medium", "High"], false, None),
                (
                    "Gemini Helium",
                    vec!["Low", "Medium", "High", "XHigh"],
                    false,
                    None
                ),
                (
                    "Gemini Hydrogen",
                    vec!["Low", "Medium", "High", "XHigh"],
                    false,
                    None
                ),
                ("Gemini Argon", vec!["Low", "Medium", "High"], false, None),
                ("Orchestrator (Neon)", vec![], false, None),
                ("Orchestrator (Carbon)", vec![], false, None),
                (
                    "Claude Opus 5.5",
                    vec!["Low", "Medium", "High"],
                    false,
                    None
                ),
                (
                    "Claude Sonnet 5.5",
                    vec!["Low", "Medium", "High"],
                    false,
                    None
                ),
            ]
        );
        let catalog = HarnessCatalog::with_static_fallbacks();
        assert_eq!(
            catalog.default_model_for_harness(HarnessKind::Antigravity, None),
            Some("Gemini Neon".to_owned())
        );
    }

    #[test]
    fn codex_selectable_fallback_model_has_default_fields() {
        let catalog = HarnessCatalog::default();

        let models = catalog.selectable_models_for_harness(HarnessKind::Codex, None);

        assert_eq!(
            models
                .iter()
                .map(|model| model.value.as_str())
                .collect::<Vec<_>>(),
            [
                CODEX_FALLBACK_MODEL,
                CODEX_GIT_FALLBACK_MODEL,
                CODEX_LUNA_FALLBACK_MODEL
            ]
        );
        let model = &models[0];
        assert_eq!(model.value, CODEX_FALLBACK_MODEL);
        assert!(model.is_default);
        assert_eq!(model.efforts, ["low", "medium", "high", "xhigh"]);
        assert_eq!(
            model.default_effort.as_deref(),
            Some(DEFAULT_REASONING_EFFORT)
        );
        assert!(model.display.is_none());
        assert!(model.context_window_tokens.is_none());
        assert!(model.input_modalities.is_none());
        assert_eq!(model.codex_fast, CodexFastCapability::Unknown);
        assert_eq!(model.codex_ultrafast, CodexFastCapability::Unknown);
        for other in &models[1..] {
            assert!(!other.is_default);
            assert_eq!(other.efforts, model.efforts);
            assert_eq!(other.default_effort, model.default_effort);
        }
    }

    #[test]
    fn codex_fast_capability_distinguishes_modern_deprecated_and_absent_metadata() {
        let models = codex_models_from_value(&serde_json::json!([
            {
                "id": "modern-fast",
                "serviceTiers": [{"id": "fast", "name": "Fast", "description": "Fast"}]
            },
            {
                "id": "modern-standard-only",
                "serviceTiers": [{"id": "default", "name": "Standard", "description": "Standard"}]
            },
            {
                "id": "deprecated-fast",
                "additionalSpeedTiers": ["fast"]
            },
            {
                "id": "legacy-cache"
            }
        ]));
        let capabilities = models
            .iter()
            .map(|model| (model.value.as_str(), model.codex_fast))
            .collect::<BTreeMap<_, _>>();

        assert_eq!(capabilities["modern-fast"], CodexFastCapability::Supported);
        assert_eq!(
            capabilities["modern-standard-only"],
            CodexFastCapability::Unsupported
        );
        assert_eq!(
            capabilities["deprecated-fast"],
            CodexFastCapability::Unknown
        );
        assert_eq!(capabilities["legacy-cache"], CodexFastCapability::Unknown);
    }

    #[test]
    fn speed_capabilities_and_downgrades_are_independent() {
        use CodexFastCapability::{Supported, Unknown, Unsupported};
        use CodexServiceTier::{Fast, Standard, UltraFast};

        let models = codex_models_from_value(&serde_json::json!([
            {"id": "fast-only", "serviceTiers": [{"id": "priority"}]},
            {"id": "ultra-only", "serviceTiers": ["ultrafast"]},
            {"id": "both", "service_tiers": ["fast", "ultrafast"]},
            {"id": "neither", "serviceTiers": []},
            {"id": "legacy"}
        ]));
        let mut catalog = HarnessCatalog::default();
        catalog
            .harnesses
            .entry(HarnessKind::Codex)
            .or_default()
            .models = models;
        for (id, fast, ultra, replacement) in [
            ("fast-only", Supported, Unsupported, Some(Fast)),
            ("ultra-only", Unsupported, Supported, None),
            ("both", Supported, Supported, None),
            ("neither", Unsupported, Unsupported, Some(Standard)),
            ("legacy", Unknown, Unknown, None),
        ] {
            assert_eq!(catalog.speed_capability(Some(id), Fast), fast);
            assert_eq!(catalog.speed_capability(Some(id), UltraFast), ultra);
            assert_eq!(catalog.speed_downgrade(Some(id), UltraFast), replacement);
            assert_eq!(catalog.speed_downgrade(Some(id), Standard), None);
            assert_eq!(
                catalog.speed_downgrade(Some(id), Fast),
                (fast == Unsupported).then_some(Standard)
            );
        }
    }

    #[test]
    fn omitted_fast_capability_is_unknown() {
        let model: HarnessModel = serde_json::from_value(serde_json::json!({
            "value": "cached",
            "efforts": []
        }))
        .unwrap();

        assert_eq!(model.codex_fast, CodexFastCapability::Unknown);
        assert_eq!(model.codex_ultrafast, CodexFastCapability::Unknown);
    }

    #[test]
    fn codex_default_model_uses_the_advertised_or_static_default_independent_of_role() {
        let mut advertised_default = HarnessModel::plain("gpt-6.2-astra");
        advertised_default.is_default = true;
        let catalog = HarnessCatalog {
            harnesses: BTreeMap::from([(
                HarnessKind::Codex,
                HarnessCatalogEntry {
                    models: vec![
                        advertised_default,
                        HarnessModel::plain("gpt-6.3-astra"),
                        HarnessModel::plain("gpt-6.2-sol"),
                    ],
                    fallback_efforts: Vec::new(),
                    ..Default::default()
                },
            )]),
        };

        for role in [
            None,
            Some(HarnessRole::ConflictResolution),
            Some(HarnessRole::Git),
        ] {
            assert_eq!(
                catalog.default_model_for_harness(HarnessKind::Codex, role),
                Some("gpt-6.2-astra".to_owned()),
                "{role:?}"
            );
        }
    }

    #[test]
    fn codex_default_model_uses_catalog_default_then_first_when_preferred_is_absent() {
        for (role, astra) in [
            (None, "gpt-6.2-astra"),
            (Some(HarnessRole::WorkflowPlan), "gpt-6.2-astra"),
            (Some(HarnessRole::Git), "gpt-6.3-astra"),
        ] {
            for (marked, expected) in [(true, "gpt-default"), (false, "gpt-first")] {
                let entry = HarnessCatalogEntry {
                    models: codex_models_from_value(&serde_json::json!([
                        {"id": "gpt-first"},
                        {"id": "gpt-default", "isDefault": marked},
                        {"id": astra}
                    ])),
                    ..Default::default()
                };
                let catalog = HarnessCatalog {
                    harnesses: BTreeMap::from([(HarnessKind::Codex, entry)]),
                };
                assert_eq!(
                    catalog
                        .default_model_for_harness(HarnessKind::Codex, role)
                        .as_deref(),
                    Some(expected),
                    "role: {role:?}, marked: {marked}"
                );
            }
        }
    }

    #[test]
    fn codex_default_model_uses_static_fallback_when_catalog_is_empty() {
        let catalog = HarnessCatalog::default();
        for role in [
            None,
            Some(HarnessRole::Git),
            Some(HarnessRole::WorkflowPlan),
        ] {
            assert_eq!(
                catalog.default_model_for_harness(HarnessKind::Codex, role),
                Some(CODEX_FALLBACK_MODEL.to_owned()),
                "{role:?}"
            );
        }
    }

    #[test]
    fn codex_default_effort_uses_supported_preferred_or_downgrades() {
        let catalog = HarnessCatalog {
            harnesses: BTreeMap::from([(
                HarnessKind::Codex,
                HarnessCatalogEntry {
                    models: vec![
                        HarnessModel {
                            value: "limited".to_owned(),
                            display: None,
                            is_default: false,
                            context_window_tokens: None,
                            input_modalities: None,
                            efforts: vec!["low".to_owned(), "medium".to_owned()],
                            default_effort: Some("low".to_owned()),
                            codex_fast: CodexFastCapability::Unknown,
                            codex_ultrafast: CodexFastCapability::Unknown,
                        },
                        HarnessModel {
                            value: "basic".to_owned(),
                            display: None,
                            is_default: false,
                            context_window_tokens: None,
                            input_modalities: None,
                            efforts: vec!["low".to_owned(), "medium".to_owned()],
                            default_effort: None,
                            codex_fast: CodexFastCapability::Unknown,
                            codex_ultrafast: CodexFastCapability::Unknown,
                        },
                    ],
                    fallback_efforts: vec![
                        "low".to_owned(),
                        "medium".to_owned(),
                        "high".to_owned(),
                        "xhigh".to_owned(),
                    ],
                    ..Default::default()
                },
            )]),
        };

        assert_eq!(
            catalog.codex_default_effort_for_model(Some("unknown"), "xhigh"),
            "xhigh"
        );
        assert_eq!(
            catalog.codex_default_effort_for_model(Some("limited"), "xhigh"),
            "low"
        );
        assert_eq!(
            catalog.codex_default_effort_for_model(Some("basic"), "high"),
            "medium"
        );
    }

    #[test]
    fn model_catalog_fault_before_persist_preserves_existing_file() {
        let (_temp, root) = temp_utf8_dir();
        let path = tui_model_catalog_path(&root);
        let old_bytes = br#"{"harnesses":{}}"#;
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, old_bytes).unwrap();

        let _fault = set_before_persist_fault_hook({
            let path = path.clone();
            move |persist_path| {
                if persist_path == path.as_std_path() {
                    anyhow::bail!("injected catalog persist failure");
                }
                Ok(())
            }
        });

        let error =
            save_tui_model_catalog(&root, &HarnessCatalog::with_static_fallbacks()).unwrap_err();
        let error = format!("{error:#}");

        assert!(
            error.contains("injected catalog persist failure"),
            "{error}"
        );
        assert_eq!(fs::read(path).unwrap(), old_bytes.to_vec());
    }

    #[test]
    fn parses_codex_models_and_hides_hidden_entries() {
        let catalog = parse_codex_debug_models(
            r#"{
                "models": [
                    {
                        "slug": "gpt-5.5",
                        "display": "GPT 5.5",
                        "default": true,
                        "supported_efforts": ["low", "medium", "high", "xhigh"],
                        "defaultReasoningEffort": "medium",
                        "visibility": "show"
                    },
                    {
                        "slug": "hidden-model",
                        "visibility": "hide",
                        "supported_efforts": ["low"]
                    }
                ]
            }"#,
        )
        .unwrap();

        assert_eq!(catalog.models.len(), 1);
        assert_eq!(catalog.models[0].value, "gpt-5.5");
        assert_eq!(catalog.models[0].display.as_deref(), Some("GPT 5.5"));
        assert!(catalog.models[0].is_default);
        assert_eq!(catalog.models[0].default_effort.as_deref(), Some("medium"));
        assert_eq!(
            catalog.models[0].efforts,
            ["low", "medium", "high", "xhigh"]
        );
    }

    #[test]
    fn parses_codex_0153_astra_capabilities_and_honors_advertised_default() {
        let entry = parse_codex_debug_models(
            r#"{
                "models": [
                    {
                        "id": "gpt-6-astra",
                        "model": "gpt-6-astra",
                        "displayName": "GPT-6 Astra",
                        "hidden": false,
                        "supportedReasoningEfforts": [
                            {"reasoningEffort": "low", "description": "Low"},
                            {"reasoningEffort": "medium", "description": "Medium"},
                            {"reasoningEffort": "high", "description": "High"},
                            {"reasoningEffort": "xhigh", "description": "Extra high"},
                            {"reasoningEffort": "max", "description": "Maximum"},
                            {"reasoningEffort": "ultra", "description": "Ultra"}
                        ],
                        "defaultReasoningEffort": "high",
                        "isDefault": false,
                        "inputModalities": ["text", "image"],
                        "serviceTiers": [
                            {"id": "fast", "name": "Fast", "description": "Priority processing"}
                        ]
                    },
                    {
                        "id": "gpt-5.6-sol",
                        "model": "gpt-5.6-sol",
                        "hidden": false,
                        "supportedReasoningEfforts": [
                            {"reasoningEffort": "medium", "description": "Medium"}
                        ],
                        "defaultReasoningEffort": "medium",
                        "isDefault": true,
                        "inputModalities": ["text"]
                    }
                ]
            }"#,
        )
        .unwrap();
        let astra = &entry.models[0];

        assert_eq!(
            astra.efforts,
            ["low", "medium", "high", "xhigh", "max", "ultra"]
        );
        assert_eq!(
            astra.input_modalities.as_ref().unwrap().as_slice(),
            ["text", "image"]
        );
        assert_eq!(astra.codex_fast, CodexFastCapability::Supported);
        let catalog = HarnessCatalog {
            harnesses: BTreeMap::from([(HarnessKind::Codex, entry)]),
        };
        assert_eq!(
            catalog
                .default_model_for_harness(HarnessKind::Codex, None)
                .as_deref(),
            Some("gpt-5.6-sol")
        );
        assert_eq!(
            catalog.efforts_for_model(HarnessKind::Codex, "gpt-6-astra"),
            Some(vec![
                "low".to_owned(),
                "medium".to_owned(),
                "high".to_owned(),
                "xhigh".to_owned(),
                "max".to_owned(),
                "ultra".to_owned(),
            ])
        );
    }

    #[test]
    fn parses_codex_context_window_token_variants() {
        let catalog = parse_codex_debug_models(
            r#"{
                "models": [
                    {"id": "snake", "context_window_tokens": 272000},
                    {"id": "camel", "contextWindowTokens": "128000"},
                    {"id": "nested", "contextWindow": {"tokenLimit": 64000}},
                    {"id": "max-input", "maxInputTokens": 32000},
                    {"id": "nested-model", "model": {"contextWindowTokens": 16000}}
                ]
            }"#,
        )
        .unwrap();

        assert_eq!(
            catalog
                .models
                .iter()
                .map(|model| (model.value.as_str(), model.context_window_tokens))
                .collect::<Vec<_>>(),
            [
                ("snake", Some(272_000)),
                ("camel", Some(128_000)),
                ("nested", Some(64_000)),
                ("max-input", Some(32_000)),
                ("nested-model", Some(16_000)),
            ]
        );
    }

    #[test]
    fn parses_codex_input_modalities_and_detects_text_only_models() {
        let entry = parse_codex_debug_models(
            r#"{
                "models": [
                    {"id": "text-only", "inputModalities": ["text"]},
                    {"id": "vision", "model": {"inputModalities": ["text", "image"]}},
                    {"id": "unknown"}
                ]
            }"#,
        )
        .unwrap();

        assert_eq!(
            entry.models[0]
                .input_modalities
                .as_ref()
                .unwrap()
                .as_slice(),
            ["text"]
        );
        assert_eq!(
            entry.models[1]
                .input_modalities
                .as_ref()
                .unwrap()
                .as_slice(),
            ["text", "image"]
        );
        assert!(entry.models[2].input_modalities.is_none());

        let catalog = HarnessCatalog {
            harnesses: BTreeMap::from([(HarnessKind::Codex, entry)]),
        };
        assert!(catalog.model_is_text_only(HarnessKind::Codex, Some("text-only")));
        assert!(!catalog.model_is_text_only(HarnessKind::Codex, Some("vision")));
        assert!(!catalog.model_is_text_only(HarnessKind::Codex, Some("unknown")));
        assert!(!catalog.model_is_text_only(HarnessKind::Codex, Some("missing")));
        assert!(!catalog.model_is_text_only(HarnessKind::Codex, None));
    }

    #[test]
    fn image_input_validation_uses_the_resolved_harness_and_only_advertised_inputs() {
        let models = parse_codex_debug_models(r#"
            {"id":"p/audio","capabilities":{"input":{"image":false,"audio":true},"output":{"image":true}}}
            {"id":"p/vision","capabilities":{"input":{"text":true,"image":true}}}
            {"id":"p/unknown","capabilities":{"output":{"image":false}}}
            {"id":"p/off","capabilities":{"input":{"image":false}}}
            {"id":"p/text","modalities":{"input":["text"],"output":["image"]}}
            {"id":"p/malformed","inputModalities":[null]}
        "#).unwrap();
        let catalog = HarnessCatalog {
            harnesses: BTreeMap::from([(HarnessKind::Codex, models)]),
        };
        for id in ["p/audio", "p/off", "p/text"] {
            let message = catalog
                .validate_image_input(HarnessKind::FakeCodex, Some(id))
                .unwrap_err()
                .to_string();
            assert!(
                message.contains(id) && message.contains("Codex"),
                "{message}"
            );
        }
        for model in [
            Some("p/vision"),
            Some("p/unknown"),
            Some("p/malformed"),
            Some("p/missing"),
            None,
        ] {
            catalog
                .validate_image_input(HarnessKind::Codex, model)
                .unwrap();
        }
        catalog
            .validate_image_input(HarnessKind::Antigravity, Some("p/text"))
            .unwrap();
    }

    #[test]
    fn parses_antigravity_models_by_final_parenthesized_effort() {
        let catalog = parse_antigravity_models(
            r#"
            Gemini 3.5 Flash (High)
            Gemini 3.5 Flash (Low)
            Gemini Experimental (Preview) (Max)
            no suffix ignored
            "#,
        )
        .unwrap();

        assert_eq!(catalog.models.len(), 2);
        assert_eq!(catalog.models[0].value, "Gemini 3.5 Flash");
        assert_eq!(catalog.models[0].efforts, ["Low", "High"]);
        assert_eq!(catalog.models[1].value, "Gemini Experimental (Preview)");
        assert_eq!(catalog.models[1].efforts, ["Max"]);
        assert!(catalog.fallback_efforts.is_empty());
        assert!(parse_antigravity_models("").unwrap().models.is_empty());
    }

    #[test]
    fn antigravity_discovery_groups_cli_variants_and_prefers_high_in_any_order() {
        for rows in [
            "gemini-4-neon-low\tGemini 4 Neon (Low)\ngemini-4-neon-high\tGemini 4 Neon (High)",
            "Gemini 4 Neon (High)\nGemini 4 Neon (Low)",
        ] {
            let entry = parse_antigravity_models(&format!(
                "gemini-other\tGemini Other\n{rows}\nGemini 4 Neon (High)\ngemini-pro-orchestrator-neon\tOrchestrator (Neon)\ngemini-pro-orchestrator-g1-pro\tOrchestrator (Argon)\ngpt-oss-120b-medium\tGPT-OSS 120B (Medium)"
            ))
            .unwrap();
            assert_eq!(entry.models.len(), 5);
            assert_eq!(entry.models[0].value, "Gemini Other");
            assert!(entry.models[0].efforts.is_empty());
            let neon = &entry.models[1];
            assert_eq!(neon.value, "Gemini 4 Neon");
            assert_eq!(neon.efforts.len(), 2);
            assert!(neon.is_default);
            assert_eq!(neon.default_effort.as_deref(), Some("High"));
            for (model, name) in entry.models[2..4]
                .iter()
                .zip(["Orchestrator (Neon)", "Orchestrator (Argon)"])
            {
                assert_eq!(model.value, name);
                assert!(model.efforts.is_empty());
            }
            assert_eq!(entry.models[4].value, "GPT-OSS 120B");
            assert_eq!(entry.models[4].efforts, ["Medium"]);
        }
    }

    #[test]
    fn antigravity_parses_renamed_models_and_gemini_helium() {
        let entry = parse_antigravity_models(
            "\
gemini-4-neon-low\tGemini Neon (Low)
gemini-4-neon-high\tGemini Neon (High)
gemini-4-carbon-low\tGemini Carbon (Low)
gemini-4-carbon-high\tGemini Carbon (High)
gemini-helium-low\tGemini Helium (Low)
gemini-helium-high\tGemini Helium (High)
gemini-helium-xhigh\tGemini Helium (XHigh)
gemini-4-hydrogen-low\tGemini Hydrogen (Low)
gemini-4-hydrogen-high\tGemini Hydrogen (High)
gemini-4-argon-low\tGemini Argon (Low)
gemini-4-argon-high\tGemini Argon (High)
gemini-pro-orchestrator-neon\tOrchestrator (Neon)",
        )
        .unwrap();
        assert_eq!(
            entry
                .models
                .iter()
                .map(|model| (
                    model.value.as_str(),
                    model.efforts.iter().map(String::as_str).collect::<Vec<_>>(),
                    model.is_default,
                    model.default_effort.as_deref(),
                ))
                .collect::<Vec<_>>(),
            [
                ("Gemini Neon", vec!["Low", "High"], true, Some("High")),
                ("Gemini Carbon", vec!["Low", "High"], false, None),
                ("Gemini Helium", vec!["Low", "High", "XHigh"], false, None),
                ("Gemini Hydrogen", vec!["Low", "High"], false, None),
                ("Gemini Argon", vec!["Low", "High"], false, None),
                ("Orchestrator (Neon)", vec![], false, None),
            ]
        );
        assert_eq!(
            entry
                .antigravity_model_labels
                .get("gemini-helium-xhigh")
                .map(String::as_str),
            Some("Gemini Helium (XHigh)")
        );
        assert_eq!(
            split_antigravity_model_effort("gemini-helium-high\tGemini Helium (High)"),
            Some(("Gemini Helium".into(), "High".into()))
        );
        for value in [
            "Gemini Neon",
            "Gemini 4 Neon",
            "gemini-4-neon",
            "gemini-4-neon-high",
        ] {
            assert!(is_antigravity_default_model(value), "{value}");
        }
        for value in [
            "Gemini Helium",
            "gemini-helium",
            "Gemini Hydrogen",
            "Gemini 4 Hydrogen",
            "Orchestrator (Neon)",
            "Orchestrator (Carbon)",
        ] {
            assert!(!is_antigravity_default_model(value), "{value}");
        }
    }

    #[test]
    fn antigravity_alias_resolution_handles_rollout_states_and_distinct_models() {
        use antigravity::resolve_offered_name;
        let new_only = ["Opaque", "Gemini Neon"];
        assert_eq!(
            resolve_offered_name("Gemini 4 Neon", new_only),
            Some("Gemini Neon")
        );
        assert_eq!(
            resolve_offered_name("gemini-4-neon", new_only),
            Some("Gemini Neon")
        );
        assert_eq!(resolve_offered_name("Gemini Carbon", new_only), None);
        assert_eq!(resolve_offered_name("Custom", new_only), None);
        let legacy_only = ["Gemini 4 Neon", "Other"];
        assert_eq!(
            resolve_offered_name("Gemini Neon", legacy_only),
            Some("Gemini 4 Neon")
        );
        assert_eq!(
            resolve_offered_name("gemini-4-neon", legacy_only),
            Some("Gemini 4 Neon")
        );
        let both = ["Gemini 4 Neon", "Gemini Neon"];
        assert_eq!(
            resolve_offered_name("Gemini 4 Neon", both),
            Some("Gemini Neon")
        );
        assert_eq!(
            resolve_offered_name("gemini-4-neon", both),
            Some("Gemini Neon")
        );
        let others = ["Gemini Helium", "Orchestrator (Neon)", "Custom"];
        assert_eq!(resolve_offered_name("Gemini 4 Hydrogen", others), None);
        assert_eq!(resolve_offered_name("Gemini Hydrogen", others), None);
        assert_eq!(
            resolve_offered_name("Gemini Helium", others),
            Some("Gemini Helium")
        );
        assert_eq!(resolve_offered_name("Gemini 4 Helium", others), None);
        assert_eq!(
            resolve_offered_name("Orchestrator (Neon)", others),
            Some("Orchestrator (Neon)")
        );
        assert_eq!(resolve_offered_name("Custom", others), Some("Custom"));
    }

    #[test]
    fn antigravity_cached_selection_and_preview_resolve_renames_without_guessing() {
        let catalog = HarnessCatalog::with_static_fallbacks();
        let entry = catalog.harness(HarnessKind::Antigravity);
        assert_eq!(
            entry.antigravity_selection(Some("Gemini 4 Neon"), Some("high")),
            (Some("Gemini Neon".into()), Some("High".into()))
        );
        assert_eq!(
            entry.antigravity_selection(Some("gemini-4-neon-xhigh\tGemini 4 Neon"), None),
            (Some("Gemini Neon".into()), Some("XHigh".into()))
        );
        assert_eq!(
            entry.antigravity_selection(Some("Gemini 4 Hydrogen"), None),
            (Some("Gemini Hydrogen".into()), None)
        );
        let mut model = Some("Gemini 4 Neon".to_owned());
        let mut effort = None;
        catalog.preview_antigravity_selection(&mut model, &mut effort);
        assert_eq!(model.as_deref(), Some("Gemini Neon"));
        assert_eq!(effort.as_deref(), Some("High"));
        assert_eq!(
            entry.select_antigravity_model(Some("Gemini 4 Neon"), None, "Gemini Neon"),
            (Some("Gemini Neon".into()), None)
        );
        assert_eq!(
            entry.select_antigravity_model(Some("Gemini 4 Neon"), Some("Medium"), "Gemini Neon"),
            (Some("Gemini Neon".into()), Some("Medium".into()))
        );
        assert_eq!(
            entry.select_antigravity_model(Some("Gemini Neon"), None, "Gemini Helium"),
            (Some("Gemini Helium".into()), Some("XHigh".into()))
        );

        let legacy = HarnessCatalog {
            harnesses: BTreeMap::from([(
                HarnessKind::Antigravity,
                parse_antigravity_models("gemini-4-neon-high\tGemini 4 Neon (High)").unwrap(),
            )]),
        };
        let mut model = None;
        let mut effort = None;
        legacy.preview_antigravity_selection(&mut model, &mut effort);
        assert_eq!(model.as_deref(), Some("Gemini 4 Neon"));
        assert_eq!(effort.as_deref(), Some("High"));
        assert_eq!(
            legacy
                .harness(HarnessKind::Antigravity)
                .antigravity_selection(Some("Gemini Neon"), None),
            (Some("Gemini 4 Neon".into()), None)
        );

        let both = HarnessCatalog {
            harnesses: BTreeMap::from([(
                HarnessKind::Antigravity,
                parse_antigravity_models(
                    "gemini-4-neon-high\tGemini 4 Neon (High)\ngemini-4-neon-low\tGemini Neon (Low)",
                )
                .unwrap(),
            )]),
        };
        let mut model = Some("Gemini 4 Neon".to_owned());
        let mut effort = None;
        both.preview_antigravity_selection(&mut model, &mut effort);
        assert_eq!(model.as_deref(), Some("Gemini Neon"));

        let unavailable = HarnessCatalog {
            harnesses: BTreeMap::from([(
                HarnessKind::Antigravity,
                parse_antigravity_models("gemini-helium-high\tGemini Helium (High)").unwrap(),
            )]),
        };
        let entry = unavailable.harness(HarnessKind::Antigravity);
        assert_eq!(
            entry.antigravity_selection(Some("Gemini 4 Hydrogen"), None),
            (Some("Gemini 4 Hydrogen".into()), None)
        );
        assert_eq!(
            entry.antigravity_selection(Some("Gemini 4 Neon"), None),
            (Some("Gemini 4 Neon".into()), None)
        );
        let mut model = Some("Gemini 1 Custom".to_owned());
        let mut effort = Some("High".to_owned());
        unavailable.preview_antigravity_selection(&mut model, &mut effort);
        assert_eq!(model.as_deref(), Some("Gemini 1 Custom"));
        assert_eq!(effort.as_deref(), Some("High"));
    }

    #[test]
    fn antigravity_default_model_prefers_canonical_name_during_rollout() {
        let catalog = HarnessCatalog {
            harnesses: BTreeMap::from([(
                HarnessKind::Antigravity,
                parse_antigravity_models(
                    "gemini-4-neon-high\tGemini 4 Neon (High)\ngemini-4-neon-low\tGemini Neon (Low)",
                )
                .unwrap(),
            )]),
        };
        assert_eq!(
            catalog.default_model_for_harness(HarnessKind::Antigravity, None),
            Some("Gemini Neon".to_owned())
        );
    }

    #[test]
    fn rejects_unknown_catalog_fields() {
        assert!(
            serde_json::from_str::<HarnessCatalog>(
                r#"{
                "agents": {
                    "codex": {
                        "models": [{ "value": "old-codex" }],
                        "fallback_efforts": ["old"]
                    }
                },
                "harnesses": {
                    "antigravity": {
                        "models": [{ "value": "new-agy" }],
                        "fallback_efforts": ["new"]
                    }
                },
                "unknown": true
            }"#,
            )
            .is_err()
        );
    }

    #[test]
    fn cache_round_trip_and_partial_failure_merge_keep_stale_harness() {
        let (_temp, root) = temp_utf8_dir();
        let cached = HarnessCatalog {
            harnesses: BTreeMap::from([(
                HarnessKind::Codex,
                HarnessCatalogEntry {
                    models: vec![HarnessModel {
                        value: "cached-codex".to_owned(),
                        display: None,
                        is_default: false,
                        context_window_tokens: None,
                        input_modalities: None,
                        efforts: vec!["high".to_owned()],
                        default_effort: None,
                        codex_fast: CodexFastCapability::Unknown,
                        codex_ultrafast: CodexFastCapability::Unknown,
                    }],
                    fallback_efforts: vec!["high".to_owned()],
                    ..Default::default()
                },
            )]),
        };
        let mut old_cache = serde_json::to_value(&cached).unwrap();
        old_cache["harnesses"]["opencode"] = serde_json::json!({"models":[]});
        old_cache["harnesses"]["fake_claude"] = serde_json::json!({"models":[{"value":"sonnet"}]});
        write_json(tui_model_catalog_path(&root), &old_cache).unwrap();
        let before = fs::read(tui_model_catalog_path(&root)).unwrap();
        assert!(load_tui_model_catalog(&root).1.is_some());
        assert_eq!(fs::read(tui_model_catalog_path(&root)).unwrap(), before);
        save_tui_model_catalog(&root, &cached).unwrap();
        let (loaded, warning) = load_tui_model_catalog(&root);
        assert!(warning.is_none());
        assert_eq!(
            loaded.models_for_harness(HarnessKind::Codex)[0].value,
            "cached-codex"
        );

        let (merged, warnings) = merge_catalog_results(
            loaded,
            [
                (HarnessKind::Codex, Err(anyhow!("missing codex"))),
                (
                    HarnessKind::Antigravity,
                    Ok(fallback_harness_catalog(HarnessKind::Antigravity)),
                ),
            ],
        );
        assert_eq!(warnings.len(), 1);
        assert_eq!(
            merged.models_for_harness(HarnessKind::Codex)[0].value,
            "cached-codex"
        );
        assert!(merged.harnesses.contains_key(&HarnessKind::Antigravity));
    }

    #[test]
    fn catalog_load_handles_missing_invalid_and_unreadable_cache() {
        let (_temp, root) = temp_utf8_dir();

        let (missing, warning) = load_tui_model_catalog(&root);
        assert!(warning.is_none());
        assert_eq!(
            missing.fallback_efforts_for_harness(HarnessKind::Codex),
            ["low", "medium", "high", "xhigh"]
        );

        let path = tui_model_catalog_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "not json").unwrap();
        let (invalid, warning) = load_tui_model_catalog(&root);
        assert!(warning.unwrap().contains("TUI model catalog ignored"));
        assert_eq!(
            invalid.default_model_for_harness(HarnessKind::Antigravity, None),
            Some("Gemini Neon".to_owned())
        );

        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        let (_unreadable, warning) = load_tui_model_catalog(&root);
        assert!(warning.unwrap().contains("TUI model catalog ignored"));
    }

    #[test]
    fn load_scrubs_probe_catalog_entries() {
        let (_temp, root) = temp_utf8_dir();
        let catalog = HarnessCatalog {
            harnesses: BTreeMap::from([
                (
                    HarnessKind::Codex,
                    HarnessCatalogEntry {
                        models: vec![HarnessModel {
                            value: "gpt-probe".to_owned(),
                            display: Some("GPT Probe".to_owned()),
                            is_default: true,
                            context_window_tokens: None,
                            input_modalities: None,
                            efforts: Vec::new(),
                            default_effort: None,
                            codex_fast: CodexFastCapability::Unknown,
                            codex_ultrafast: CodexFastCapability::Unknown,
                        }],
                        fallback_efforts: Vec::new(),
                        ..Default::default()
                    },
                ),
                (
                    HarnessKind::Antigravity,
                    HarnessCatalogEntry {
                        models: vec![HarnessModel {
                            value: "Gemini Probe".to_owned(),
                            display: None,
                            is_default: true,
                            context_window_tokens: None,
                            input_modalities: None,
                            efforts: vec!["High".to_owned()],
                            default_effort: None,
                            codex_fast: CodexFastCapability::Unknown,
                            codex_ultrafast: CodexFastCapability::Unknown,
                        }],
                        fallback_efforts: Vec::new(),
                        ..Default::default()
                    },
                ),
            ]),
        };
        save_tui_model_catalog(&root, &catalog).unwrap();

        let (loaded, warning) = load_tui_model_catalog(&root);

        assert!(warning.unwrap().contains("scrubbed probe fake entries"));
        assert!(loaded.models_for_harness(HarnessKind::Codex).is_empty());
        assert_eq!(
            loaded.models_for_harness(HarnessKind::Antigravity)[0].value,
            "Gemini Neon"
        );
    }

    #[test]
    fn merge_scrubs_probe_catalog_entries_and_preserves_real_choices() {
        let mut entry = HarnessCatalogEntry::default();
        for name in ["Gemini Probe", "Gemini 3.5 Flash"] {
            entry
                .models
                .push(discovered_model(&Map::new(), name.into(), vec![]));
            entry
                .antigravity_model_labels
                .insert(name.into(), name.into());
        }
        entry
            .antigravity_model_labels
            .insert("old".into(), "Gemini Probe".into());
        let mut cached = HarnessCatalog::default();
        cached
            .harnesses
            .entry(HarnessKind::Codex)
            .or_default()
            .models
            .push(discovered_model(&Map::new(), "gpt-probe".into(), vec![]));
        let (merged, warnings) =
            merge_catalog_results(cached, [(HarnessKind::Antigravity, Ok(entry))]);
        assert_eq!(warnings.len(), 2);
        assert!(merged.models_for_harness(HarnessKind::Codex).is_empty());
        let entry = &merged.harnesses[&HarnessKind::Antigravity];
        assert_eq!(entry.models.len(), 1);
        assert_eq!(entry.models[0].value, "Gemini 3.5 Flash");
        assert_eq!(entry.antigravity_model_labels.len(), 1);
        assert!(
            entry
                .antigravity_model_labels
                .contains_key("Gemini 3.5 Flash")
        );
    }

    #[tokio::test]
    async fn refresh_discovers_models_with_path_shims_and_reports_command_errors() {
        let (_temp, root) = temp_utf8_dir();
        let shim_dir = root.join("bin").into_std_path_buf();
        fs::create_dir_all(&shim_dir).unwrap();
        write_catalog_shim(&shim_dir, "codex", true);
        write_catalog_shim(&shim_dir, "agy", true);
        write_catalog_shim(&shim_dir, "opencode", true);
        let _env = PathEnvGuard::prepend(&shim_dir);

        let settings = crate::harness_config::config_path(&root);
        fs::create_dir_all(settings.parent().unwrap()).unwrap();
        fs::write(&settings, r#"{"harnesses":{"enabled":["fake_claude"]}}"#).unwrap();
        let cached = HarnessCatalog::with_static_fallbacks();
        let skipped =
            refresh_with_muse(root.clone(), cached.clone(), vec![], None, |_| {}, async {
                panic!("invalid configuration must prevent Muse discovery")
            })
            .await;
        assert_eq!(skipped.catalog, cached);
        assert!(skipped.warnings[0].contains("harnesses.enabled[0]"));
        assert!(!tui_model_catalog_path(&root).exists());
        fs::write(settings, "{}").unwrap();
        let refresh = tokio::time::timeout(
            Duration::from_secs(30),
            refresh_tui_model_catalog(root.clone(), HarnessCatalog::with_static_fallbacks()),
        )
        .await
        .expect("catalog refresh must finish after all provider workers return");

        assert!(refresh.warnings.is_empty(), "{:?}", refresh.warnings);
        assert_eq!(
            refresh.catalog.models_for_harness(HarnessKind::Codex)[0].value,
            "shim-codex"
        );
        assert_eq!(
            refresh.catalog.models_for_harness(HarnessKind::Antigravity)[0].value,
            "Gemini Shim"
        );
        assert_eq!(
            refresh.catalog.models_for_harness(HarnessKind::OpenCode)[0].value,
            "opencode/shim-model"
        );
        for kind in [
            HarnessKind::Codex,
            HarnessKind::Antigravity,
            HarnessKind::OpenCode,
        ] {
            assert!(
                refresh.outcomes.iter().any(|outcome| {
                    outcome.harness == kind && outcome.status == ModelDiscoveryStatus::Success
                }),
                "{kind:?}: {:?}",
                refresh.outcomes
            );
        }
        assert!(refresh.local_warnings.is_empty());
        assert!(tui_model_catalog_path(&root).is_file());

        let error = run_catalog_command(HarnessKind::Antigravity, &["bad"])
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("agy bad exited with status"), "{error}");
        assert!(error.contains("bad args bad"), "{error}");
    }

    #[tokio::test]
    async fn muse_progressive_refresh_preserves_durable_efforts_and_generation() {
        let (_temp, root) = temp_utf8_dir();
        let bin = root.join("bin").into_std_path_buf();
        fs::create_dir_all(&bin).unwrap();
        for name in ["codex", "agy", "opencode"] {
            write_catalog_shim(&bin, name, true);
        }
        let _env = PathEnvGuard::prepend(&bin);
        let muse = HarnessKind::Muse;
        let entry = |name: &str| {
            let mut model = HarnessModel::plain(name);
            model.efforts = vec!["high".into(), "low".into()];
            HarnessCatalogEntry {
                models: vec![model],
                discovered_effort_models: BTreeSet::from([name.to_owned()]),
                ..Default::default()
            }
        };
        let cold = refresh_with_muse(
            root.clone(),
            HarnessCatalog::with_static_fallbacks(),
            vec![],
            None,
            |_| {},
            async { Some(Err(anyhow::anyhow!("Muse returned no models."))) },
        )
        .await;
        assert_eq!(cold.muse.unwrap().1, MuseDiscovery::Failed);
        assert!(cold.catalog.harness(muse).models.is_empty());
        assert_eq!(cold.catalog.default_model_for_harness(muse, None), None);
        assert!(!cold.fresh.contains(&muse));
        assert!(cold.warnings[0].contains("No cached models"));
        let ready = tokio::sync::Notify::new();
        let mut accepted = BTreeSet::new();
        let report = refresh_with_muse(
            root.clone(),
            HarnessCatalog::with_static_fallbacks(),
            vec![],
            None,
            |partial| {
                if partial.fresh.contains(&muse) {
                    accepted.insert(partial.catalog.harness(muse).generation.unwrap());
                } else if partial.fresh.len() == 3 {
                    ready.notify_one();
                }
            },
            async {
                tokio::time::timeout(Duration::from_secs(10), ready.notified())
                    .await
                    .unwrap();
                assert!(tui_model_catalog_path(&root).exists());
                Some(Ok(entry("ember")))
            },
        )
        .await;
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert_eq!(report.muse.unwrap().1, MuseDiscovery::Fresh);
        assert_eq!(accepted.len(), 1);
        let saved = load_tui_model_catalog(&root).0.harness(muse);
        assert_eq!(saved.models[0].efforts, ["high", "low"]);
        assert_eq!(
            saved.generation,
            saved.effort_generations.get("ember").copied()
        );
        for (result, expected) in [
            (
                Err(anyhow::anyhow!("Muse returned no models.")),
                MuseDiscovery::Failed,
            ),
            (Ok(entry("gpt-probe")), MuseDiscovery::Failed),
            (Ok(HarnessCatalogEntry::default()), MuseDiscovery::Empty),
        ] {
            let failed = refresh_with_muse(
                root.clone(),
                report.catalog.clone(),
                vec![],
                None,
                |_| {},
                async { Some(result) },
            )
            .await;
            assert_eq!(failed.muse.unwrap().1, expected);
            assert!(!failed.fresh.contains(&muse));
            assert_eq!(failed.warnings.len(), 1);
            assert!(failed.warnings[0].contains("Showing cached models"));
            assert_eq!(failed.catalog.harness(muse), saved);
            assert_eq!(load_tui_model_catalog(&root).0.harness(muse), saved);
        }
        let stale = refresh_with_muse(
            root.clone(),
            report.catalog.clone(),
            vec![],
            None,
            |_| {},
            async {
                let mut newer = report.catalog.clone();
                newer.harnesses.get_mut(&muse).unwrap().generation = Some(generation());
                save_tui_model_catalog(&root, &newer).unwrap();
                Some(Ok(entry("older")))
            },
        )
        .await;
        assert!(!stale.fresh.contains(&muse));
        assert_eq!(stale.catalog.harness(muse).models, saved.models);
        let newer = stale.catalog.harness(muse).generation.unwrap();
        assert_eq!(stale.muse, Some((newer, MuseDiscovery::Fresh)));
        assert!(!stale.outcomes.iter().any(|outcome| outcome.harness == muse));

        // A late failure must not replace a newer durable success, even
        // when Muse is the last worker to finish.
        let mut reconciled = stale.catalog.clone();
        reconciled.harnesses.get_mut(&muse).unwrap().generation = Some(u64::MAX);
        let (_other_temp, other_root) = temp_utf8_dir();
        let late = refresh_with_muse(
            other_root,
            reconciled,
            vec![],
            None,
            |partial| assert_eq!(partial.muse, Some((u64::MAX, MuseDiscovery::Fresh))),
            async { Some(Err(anyhow::anyhow!("disconnected"))) },
        )
        .await;
        assert_eq!(late.muse, Some((u64::MAX, MuseDiscovery::Fresh)));
        assert!(!late.outcomes.iter().any(|outcome| outcome.harness == muse));

        let path = tui_model_catalog_path(&root);
        let durable = fs::read(&path).unwrap();
        let _fault = set_before_persist_fault_hook(move |candidate| {
            anyhow::ensure!(candidate != path.as_std_path(), "injected save failure");
            Ok(())
        });
        let failed = refresh_with_muse(
            root.clone(),
            stale.catalog.clone(),
            vec![],
            None,
            |_| {},
            async { Some(Ok(entry("unsaved"))) },
        )
        .await;
        assert_eq!(failed.muse.unwrap().1, MuseDiscovery::Failed);
        assert_eq!(failed.catalog.harness(muse), stale.catalog.harness(muse));
        assert!(!failed.fresh.contains(&muse));
        assert!(
            failed
                .warnings
                .iter()
                .any(|w| w.contains("cache save failed"))
        );
        assert_eq!(fs::read(tui_model_catalog_path(&root)).unwrap(), durable);
    }

    #[tokio::test]
    async fn refresh_keeps_persisted_catalog_authoritative_when_save_fails() {
        let (_temp, root) = temp_utf8_dir();
        let shim_dir = root.join("bin").into_std_path_buf();
        fs::create_dir_all(&shim_dir).unwrap();
        write_catalog_shim(&shim_dir, "codex", true);
        write_catalog_shim(&shim_dir, "agy", true);
        write_catalog_shim(&shim_dir, "opencode", true);
        let _env = PathEnvGuard::prepend(&shim_dir);

        let persisted = HarnessCatalog {
            harnesses: BTreeMap::from([(
                HarnessKind::Codex,
                HarnessCatalogEntry {
                    models: vec![HarnessModel {
                        value: "gpt-6.2-astra".to_owned(),
                        display: Some("GPT-6.2 Astra".to_owned()),
                        is_default: true,
                        context_window_tokens: None,
                        input_modalities: None,
                        efforts: vec!["high".to_owned()],
                        default_effort: Some("high".to_owned()),
                        codex_fast: CodexFastCapability::Unknown,
                        codex_ultrafast: CodexFastCapability::Unknown,
                    }],
                    fallback_efforts: vec!["high".to_owned()],
                    ..Default::default()
                },
            )]),
        };
        save_tui_model_catalog(&root, &persisted).unwrap();
        let catalog_path = tui_model_catalog_path(&root);

        let _fault = set_before_persist_fault_hook(move |path| {
            anyhow::ensure!(
                path != catalog_path.as_std_path(),
                "injected catalog persist failure"
            );
            Ok(())
        });

        let refresh = refresh_tui_model_catalog(root.clone(), persisted.clone()).await;
        assert!(
            refresh
                .warnings
                .iter()
                .any(|w| w.contains("TUI model catalog cache save failed")
                    && w.contains("injected catalog persist failure")),
            "{:?}",
            refresh.warnings
        );
        assert_eq!(
            refresh
                .catalog
                .models_for_harness(HarnessKind::Codex)
                .iter()
                .map(|m| m.value.as_str())
                .collect::<Vec<_>>(),
            vec!["gpt-6.2-astra"]
        );
    }

    #[tokio::test]
    async fn refresh_keeps_cached_catalog_when_shim_discovery_fails() {
        let (_temp, root) = temp_utf8_dir();
        let shim_dir = root.join("bin").into_std_path_buf();
        fs::create_dir_all(&shim_dir).unwrap();
        write_catalog_shim(&shim_dir, "codex", false);
        write_catalog_shim(&shim_dir, "agy", false);
        write_catalog_shim(&shim_dir, "opencode", false);
        let _env = PathEnvGuard::prepend(&shim_dir);

        let cached = HarnessCatalog {
            harnesses: BTreeMap::from([(
                HarnessKind::Codex,
                HarnessCatalogEntry {
                    models: vec![HarnessModel {
                        value: "cached".to_owned(),
                        display: None,
                        is_default: false,
                        context_window_tokens: None,
                        input_modalities: None,
                        efforts: vec!["low".to_owned()],
                        default_effort: None,
                        codex_fast: CodexFastCapability::Unknown,
                        codex_ultrafast: CodexFastCapability::Unknown,
                    }],
                    fallback_efforts: vec!["low".to_owned()],
                    ..Default::default()
                },
            )]),
        };
        let mut cached = cached;
        let mut agy = cached.harness(HarnessKind::Codex);
        agy.models[0].value = "prior-agy".into();
        cached.harnesses.insert(HarnessKind::Antigravity, agy);
        let refresh = refresh_tui_model_catalog(root, cached).await;

        assert!(refresh.fresh.is_empty());
        assert_eq!(
            refresh.catalog.models_for_harness(HarnessKind::Antigravity)[0].value,
            "prior-agy"
        );
        assert_eq!(refresh.warnings.len(), 3);
        assert_eq!(
            refresh.catalog.models_for_harness(HarnessKind::Codex)[0].value,
            "cached"
        );
        for kind in [
            HarnessKind::Codex,
            HarnessKind::Antigravity,
            HarnessKind::OpenCode,
        ] {
            assert!(
                refresh.outcomes.iter().any(|outcome| {
                    outcome.harness == kind
                        && matches!(outcome.status, ModelDiscoveryStatus::Failure(_))
                }),
                "{kind:?}: {:?}",
                refresh.outcomes
            );
        }
        assert!(refresh.local_warnings.is_empty());
    }

    #[tokio::test]
    async fn refresh_skips_outcomes_superseded_by_newer_durable_discovery() {
        let (_temp, root) = temp_utf8_dir();
        let shim_dir = root.join("bin").into_std_path_buf();
        fs::create_dir_all(&shim_dir).unwrap();
        for name in ["codex", "agy", "opencode"] {
            write_catalog_shim(&shim_dir, name, true);
        }
        let _env = PathEnvGuard::prepend(&shim_dir);
        let mut durable = HarnessCatalog::with_static_fallbacks();

        let codex = durable.harnesses.entry(HarnessKind::Codex).or_default();
        codex.models = vec![HarnessModel::plain("durable-codex")];
        codex.generation = Some(u64::MAX);
        save_tui_model_catalog(&root, &durable).unwrap();

        let refresh =
            refresh_tui_model_catalog(root, HarnessCatalog::with_static_fallbacks()).await;

        assert!(
            !refresh
                .outcomes
                .iter()
                .any(|outcome| outcome.harness == HarnessKind::Codex),
            "{:?}",
            refresh.outcomes
        );
        assert_eq!(
            refresh.catalog.harness(HarnessKind::Codex).models[0].value,
            "durable-codex"
        );
        assert_eq!(
            refresh.catalog.harness(HarnessKind::Codex).generation,
            Some(u64::MAX)
        );
    }

    #[tokio::test]
    async fn refresh_reports_missing_commands_as_discovery_failures() {
        let (_temp, root) = temp_utf8_dir();
        let empty_bin = root.join("empty-bin");
        fs::create_dir_all(&empty_bin).unwrap();
        let _env = PathEnvGuard::replace(empty_bin.as_std_path());

        let refresh = tokio::time::timeout(
            Duration::from_secs(10),
            refresh_tui_model_catalog(root, HarnessCatalog::with_static_fallbacks()),
        )
        .await
        .expect("missing commands must not hang discovery");

        for kind in [
            HarnessKind::Codex,
            HarnessKind::Antigravity,
            HarnessKind::OpenCode,
            HarnessKind::Claude,
            HarnessKind::Copilot,
        ] {
            assert!(
                refresh.outcomes.iter().any(|outcome| {
                    outcome.harness == kind
                        && matches!(
                            &outcome.status,
                            ModelDiscoveryStatus::Failure(detail) if !detail.is_empty()
                        )
                }),
                "{kind:?}: {:?}",
                refresh.outcomes
            );
        }
        assert!(refresh.local_warnings.is_empty());
    }

    #[tokio::test]
    async fn refresh_keeps_cached_codex_and_saves_non_codex_after_codex_pagination_error() {
        let (_temp, root) = temp_utf8_dir();
        let shim_dir = root.join("bin").into_std_path_buf();
        fs::create_dir_all(&shim_dir).unwrap();
        write_codex_repeated_cursor_shim(&shim_dir);
        write_catalog_shim(&shim_dir, "agy", true);
        write_catalog_shim(&shim_dir, "opencode", true);
        let _env = PathEnvGuard::prepend(&shim_dir);
        let cached = HarnessCatalog {
            harnesses: BTreeMap::from([(
                HarnessKind::Codex,
                HarnessCatalogEntry {
                    models: vec![HarnessModel {
                        value: "cached-codex".to_owned(),
                        display: None,
                        is_default: true,
                        context_window_tokens: None,
                        input_modalities: None,
                        efforts: vec!["medium".to_owned()],
                        default_effort: Some("medium".to_owned()),
                        codex_fast: CodexFastCapability::Unknown,
                        codex_ultrafast: CodexFastCapability::Unknown,
                    }],
                    fallback_efforts: vec!["medium".to_owned()],
                    ..Default::default()
                },
            )]),
        };

        let refresh = refresh_tui_model_catalog(root.clone(), cached).await;

        assert_eq!(
            refresh.catalog.models_for_harness(HarnessKind::Codex)[0].value,
            "cached-codex"
        );
        assert_eq!(
            refresh.catalog.models_for_harness(HarnessKind::Antigravity)[0].value,
            "Gemini Shim"
        );
        assert!(
            refresh
                .warnings
                .iter()
                .any(|warning| warning.contains("repeated nextCursor")),
            "{:?}",
            refresh.warnings
        );
        let saved: HarnessCatalog =
            serde_json::from_str(&fs::read_to_string(tui_model_catalog_path(&root)).unwrap())
                .unwrap();
        assert_eq!(
            saved.models_for_harness(HarnessKind::Codex)[0].value,
            "cached-codex"
        );
        assert_eq!(
            saved.models_for_harness(HarnessKind::Antigravity)[0].value,
            "Gemini Shim"
        );
    }

    #[tokio::test]
    async fn refresh_reports_cache_save_failure_after_successful_discovery() {
        let (_temp, root) = temp_utf8_dir();
        let shim_dir = root.join("bin").into_std_path_buf();
        fs::create_dir_all(&shim_dir).unwrap();
        write_catalog_shim(&shim_dir, "codex", true);
        write_catalog_shim(&shim_dir, "agy", true);
        write_catalog_shim(&shim_dir, "opencode", true);
        let catalog_path = tui_model_catalog_path(&root);
        let _fault = set_before_persist_fault_hook(move |path| {
            anyhow::ensure!(
                path != catalog_path.as_std_path(),
                "injected catalog persist failure"
            );
            Ok(())
        });
        let _env = PathEnvGuard::prepend(&shim_dir);

        let refresh =
            refresh_tui_model_catalog(root, HarnessCatalog::with_static_fallbacks()).await;

        assert_eq!(refresh.warnings.len(), 1, "{:?}", refresh.warnings);
        let warning = &refresh.warnings[0];
        assert!(
            warning.contains("TUI model catalog cache save failed"),
            "{warning}"
        );
        assert!(
            warning.contains("injected catalog persist failure"),
            "{warning}"
        );
        assert_eq!(refresh.local_warnings, refresh.warnings);
        assert!(refresh.fresh.is_empty());
        assert_eq!(refresh.catalog, HarnessCatalog::with_static_fallbacks());
        for kind in [
            HarnessKind::Codex,
            HarnessKind::Antigravity,
            HarnessKind::OpenCode,
        ] {
            assert!(
                refresh.outcomes.iter().any(|outcome| {
                    outcome.harness == kind && outcome.status == ModelDiscoveryStatus::Success
                }),
                "{kind:?}: {:?}",
                refresh.outcomes
            );
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "requires installed agy.exe on PATH"]
    async fn live_windows_antigravity_catalog_command_smoke() {
        let output = tokio::time::timeout(
            Duration::from_secs(5),
            run_catalog_command(HarnessKind::Antigravity, ANTIGRAVITY_CATALOG_ARGS),
        )
        .await
        .expect("agy models did not finish within the smoke timeout")
        .expect("agy models catalog command");
        let _catalog = parse_antigravity_models(&output).expect("parse agy models output");
    }

    #[test]
    fn parser_accepts_alternate_shapes_and_rejects_empty_text() {
        let codex = parse_codex_debug_models(
            r#"
            noise before {"models":[
              {"model":{"id":"nested-codex"},"display_name":"nested","is_default":true,"efforts":{"values":["low","low","high"]}},
              {"name":"invisible","visible":false},
              {"title":"no slug"}
            ]} noise after
            "#,
        )
        .unwrap();
        assert_eq!(codex.models.len(), 1);
        assert_eq!(codex.models[0].value, "nested-codex");
        assert_eq!(codex.models[0].display.as_deref(), Some("nested"));
        assert_eq!(codex.models[0].efforts, ["low", "high"]);

        let codex =
            parse_codex_debug_models(r#"[123, {"id":"codex-alt","supported_efforts":"medium"}]"#)
                .unwrap();
        assert_eq!(codex.models[0].value, "codex-alt");
        assert_eq!(codex.models[0].efforts, ["medium"]);

        assert!(parse_codex_debug_models("").is_err());
        assert!(parse_codex_debug_models("not json").is_err());
    }

    #[test]
    fn opencode_parser_keeps_provider_qualified_ids_and_rejects_empty() {
        let parsed = parse_opencode_models(
            "opencode/deepseek-v4.1-flash-free\nopencode/deepseek-v4.1-flash-free\nnonsense\nacme/model-two\n",
        )
        .unwrap();
        assert_eq!(
            parsed
                .models
                .iter()
                .map(|model| model.value.as_str())
                .collect::<Vec<_>>(),
            ["opencode/deepseek-v4.1-flash-free", "acme/model-two"]
        );
        assert!(parse_opencode_models("").is_err());
        assert!(parse_opencode_models("not-a-provider-model").is_err());
    }

    #[test]
    fn opencode_targeted_effort_survives_bulk_and_not_removal() {
        let mut early = HarnessCatalogEntry {
            generation: Some(1),
            models: vec![HarnessModel::plain("p/m")],
            ..Default::default()
        };
        let mut bulk = early.clone();
        early.models.push(HarnessModel::plain("p/removed"));
        early.models[0].efforts = vec!["high".into()];
        early.effort_generations.insert("p/m".into(), 3);
        bulk.generation = Some(2);
        bulk.effort_generations.insert("p/m".into(), 2);
        assert!(bulk.accepts_effort_probe("p/m", early.generation, 3));
        assert!(!bulk.accepts_effort_probe("p/removed", early.generation, 3));
        assert!(bulk.accepts_effort_probe("p/new", bulk.generation, 3));
        early.publish(bulk);
        assert_eq!(early.models[0].efforts, ["high"]);
        assert_eq!(early.models.len(), 1);
        let mut removed = HarnessCatalogEntry {
            generation: Some(4),
            ..Default::default()
        };
        removed.publish(early);
        assert!(removed.models.is_empty());
    }

    #[test]
    fn opencode_discovered_efforts_apply_to_matching_models_only() {
        let mut entry = parse_opencode_models("opencode/one\nopencode/two\n").unwrap();
        let efforts = BTreeMap::from([
            (
                "opencode/one".to_owned(),
                vec!["low".to_owned(), "high".to_owned()],
            ),
            ("opencode/two".to_owned(), Vec::new()),
            ("opencode/missing".to_owned(), vec!["max".to_owned()]),
        ]);

        apply_opencode_efforts(&mut entry, &efforts);

        assert_eq!(entry.models[0].efforts, ["low", "high"]);
        assert!(entry.models[1].efforts.is_empty());
        assert_eq!(entry.models.len(), 2);
    }

    #[test]
    fn opencode_merge_preserves_learned_variants_and_cold_start_cache() {
        let cached = HarnessCatalog {
            harnesses: BTreeMap::from([(
                HarnessKind::OpenCode,
                HarnessCatalogEntry {
                    models: vec![HarnessModel {
                        value: "opencode/deepseek-v4.1-flash-free".into(),
                        display: Some("DeepSeek V4.1 Flash Free".into()),
                        efforts: vec!["low".into(), "high".into()],
                        default_effort: None,
                        ..HarnessModel::plain("opencode/deepseek-v4.1-flash-free")
                    }],
                    ..Default::default()
                },
            )]),
        };
        let discovered =
            parse_opencode_models("opencode/deepseek-v4.1-flash-free\nacme/model-two\n").unwrap();
        let (merged, warnings) =
            merge_catalog_results(cached.clone(), [(HarnessKind::OpenCode, Ok(discovered))]);
        assert!(warnings.is_empty(), "{warnings:?}");
        let model = &merged.models_for_harness(HarnessKind::OpenCode)[0];
        assert_eq!(model.display.as_deref(), Some("DeepSeek V4.1 Flash Free"));
        assert_eq!(model.efforts, ["low", "high"]);
        assert_eq!(
            merged.models_for_harness(HarnessKind::OpenCode)[1].value,
            "acme/model-two"
        );

        let (cold, warnings) = merge_catalog_results(
            cached.clone(),
            [(HarnessKind::OpenCode, Err(anyhow!("empty model list")))],
        );
        assert_eq!(
            cold.models_for_harness(HarnessKind::OpenCode),
            cached.models_for_harness(HarnessKind::OpenCode)
        );
        assert_eq!(
            cold.models_for_harness(HarnessKind::Codex),
            cached.models_for_harness(HarnessKind::Codex)
        );
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("Retaining previous choices"));
    }

    #[test]
    fn opencode_merge_keeps_discovered_empty_efforts_and_only_preserves_unprobed_models() {
        let cached = HarnessCatalog {
            harnesses: BTreeMap::from([(
                HarnessKind::OpenCode,
                HarnessCatalogEntry {
                    models: vec![
                        HarnessModel {
                            value: "opencode/one".into(),
                            display: Some("One".into()),
                            efforts: vec!["low".into(), "high".into()],
                            default_effort: None,
                            ..HarnessModel::plain("opencode/one")
                        },
                        HarnessModel {
                            value: "opencode/two".into(),
                            display: Some("Two".into()),
                            efforts: vec!["medium".into()],
                            default_effort: None,
                            ..HarnessModel::plain("opencode/two")
                        },
                    ],
                    ..Default::default()
                },
            )]),
        };
        let mut discovered = parse_opencode_models("opencode/one\nopencode/two\n").unwrap();
        let efforts = BTreeMap::from([("opencode/one".to_owned(), Vec::new())]);
        apply_opencode_efforts(&mut discovered, &efforts);

        let (merged, warnings) =
            merge_catalog_results(cached, [(HarnessKind::OpenCode, Ok(discovered))]);

        assert!(warnings.is_empty(), "{warnings:?}");
        let models = merged.models_for_harness(HarnessKind::OpenCode);
        assert_eq!(models[0].value, "opencode/one");
        assert_eq!(models[0].display.as_deref(), Some("One"));
        assert!(models[0].efforts.is_empty());
        assert_eq!(models[1].value, "opencode/two");
        assert_eq!(models[1].display.as_deref(), Some("Two"));
        assert_eq!(models[1].efforts, ["medium"]);
    }

    #[test]
    fn json_block_extractor_handles_strings_escapes_and_unbalanced_text() {
        let blocks = json_object_blocks(r#"pre {"a":"{\"nested\":true}"} middle {"b":2} tail {"#);
        assert_eq!(blocks, [r#"{"a":"{\"nested\":true}"}"#, r#"{"b":2}"#]);
        assert!(json_object_blocks("plain text").is_empty());
    }

    #[test]
    #[should_panic]
    fn windows_catalog_shim_helper_rejects_unknown_harness_names() {
        let temp = tempfile::tempdir().unwrap();
        let _ = write_catalog_shim(temp.path(), "unknown", true);
    }

    struct PathEnvGuard {
        _lock: MutexGuard<'static, ()>,
        originals: Vec<(&'static str, Option<OsString>)>,
    }

    impl PathEnvGuard {
        fn prepend(path: &Path) -> Self {
            let lock = ENV_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let original_path = env::var_os("PATH");
            let mut paths = vec![path.to_path_buf()];
            if let Some(original_path) = &original_path {
                paths.extend(env::split_paths(original_path));
            }
            let joined_path = env::join_paths(paths).expect("join PATH entries");
            Self::set_path(lock, original_path, joined_path)
        }

        fn replace(path: &Path) -> Self {
            let lock = ENV_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let original_path = env::var_os("PATH");
            let joined_path = env::join_paths([path]).expect("join PATH entries");
            Self::set_path(lock, original_path, joined_path)
        }

        fn set_path(
            lock: MutexGuard<'static, ()>,
            original_path: Option<OsString>,
            joined_path: OsString,
        ) -> Self {
            let mut originals = vec![
                ("PATH", original_path),
                (
                    "FORGRA_CATALOG_TEST_ABSENT_ENV",
                    env::var_os("FORGRA_CATALOG_TEST_ABSENT_ENV"),
                ),
            ];
            #[cfg(windows)]
            originals.push(("PATHEXT", env::var_os("PATHEXT")));

            // SAFETY: the test guard serializes and restores environment mutation.
            unsafe {
                env::set_var("PATH", joined_path);
            }
            #[cfg(windows)]
            {
                // SAFETY: covered by the same serialized environment mutation.
                unsafe {
                    env::set_var("PATHEXT", ".COM;.EXE;.BAT;.CMD");
                }
            }

            Self {
                _lock: lock,
                originals,
            }
        }
    }

    impl Drop for PathEnvGuard {
        fn drop(&mut self) {
            for (name, value) in &self.originals {
                // SAFETY: PathEnvGuard holds ENV_LOCK for the entire mutation window.
                unsafe {
                    if let Some(value) = value {
                        env::set_var(name, value);
                    } else {
                        env::remove_var(name);
                    }
                }
            }
        }
    }

    #[cfg(windows)]
    fn write_codex_repeated_cursor_shim(dir: &Path) -> PathBuf {
        let shim = dir.join("codex.cmd");
        fs::write(
            &shim,
            r#"@echo off
if "%1"=="app-server" if "%2"=="--stdio" (
  echo {"id":1,"result":{"userAgent":"forgra-catalog-shim/0.0.0","codexHome":"C:\\fake","platformFamily":"windows","platformOs":"windows"}}
  echo {"id":2,"result":{"data":[{"id":"codex-page-1","model":"codex-page-1","displayName":"Codex Page 1","hidden":false,"supportedReasoningEfforts":[{"reasoningEffort":"medium","description":"medium"}],"defaultReasoningEffort":"medium","isDefault":true}],"nextCursor":"repeat"}}
  echo {"id":3,"result":{"data":[{"id":"codex-page-2","model":"codex-page-2","displayName":"Codex Page 2","hidden":false,"supportedReasoningEfforts":[{"reasoningEffort":"medium","description":"medium"}],"defaultReasoningEffort":"medium","isDefault":false}],"nextCursor":"repeat"}}
  more > nul
  exit /b 0
)
echo bad args %* 1>&2
exit /b 7
"#,
        )
        .unwrap();
        shim
    }

    #[cfg(windows)]
    fn write_catalog_shim(dir: &Path, name: &str, success: bool) -> PathBuf {
        let shim = dir.join(format!("{name}.cmd"));
        let body = if success {
            match name {
                "codex" => {
                    r#"@echo off
if "%1"=="app-server" if "%2"=="--stdio" (
  echo {"id":1,"result":{"userAgent":"forgra-catalog-shim/0.0.0","codexHome":"C:\\fake","platformFamily":"windows","platformOs":"windows"}}
  echo {"id":2,"result":{"data":[{"id":"shim-codex","model":"shim-codex","displayName":"Shim Codex","hidden":false,"supportedReasoningEfforts":[{"reasoningEffort":"low","description":"low"}],"defaultReasoningEffort":"low","isDefault":true}],"nextCursor":null}}
  more > nul
  exit /b 0
)
echo bad args %* 1>&2
exit /b 7
"#
                }
                "agy" => {
                    r#"@echo off
if "%1"=="models" (
  echo captured agy stderr 1>&2
  echo Gemini Shim ^(High^)
  echo Gemini Shim ^(Low^)
  exit /b 0
)
echo bad args %* 1>&2
exit /b 7
"#
                }
                "opencode" => {
                    r#"@echo off
if "%1"=="models" if "%2"=="--standalone" (
  echo opencode/shim-model
  exit /b 0
)
if "%1"=="acp" (
  echo {"id":1,"result":{"protocolVersion":1}}
  echo {"id":2,"result":{"sessionId":"probe","configOptions":[{"id":"model","category":"model","currentValue":"opencode/shim-model","options":[{"value":"opencode/shim-model","name":"Shim Model"}]},{"id":"effort","category":"thought_level","currentValue":"default","options":[{"value":"low","name":"Low"},{"value":"default","name":"Default"}]}]}}
  echo {"id":3,"result":{"configOptions":[{"id":"model","category":"model","currentValue":"opencode/shim-model","options":[{"value":"opencode/shim-model","name":"Shim Model"}]},{"id":"effort","category":"thought_level","currentValue":"default","options":[{"value":"low","name":"Low"},{"value":"default","name":"Default"}]}]}}
  echo {"id":4,"result":{}}
  more > nul
  exit /b 0
)
echo bad args %* 1>&2
exit /b 7
"#
                }
                _ => unreachable!(),
            }
        } else {
            "@echo off\r\necho failed discovery 1>&2\r\nexit /b 9\r\n"
        };
        fs::write(&shim, body).unwrap();
        shim
    }

    #[cfg(unix)]
    fn write_codex_repeated_cursor_shim(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let shim = dir.join("codex");
        fs::write(
            &shim,
            r#"#!/bin/sh
if [ "$1" = "app-server" ] && [ "$2" = "--stdio" ]; then
  printf '%s\n' '{"id":1,"result":{"userAgent":"forgra-catalog-shim/0.0.0","codexHome":"/tmp/fake","platformFamily":"unix","platformOs":"unix"}}'
  printf '%s\n' '{"id":2,"result":{"data":[{"id":"codex-page-1","model":"codex-page-1","displayName":"Codex Page 1","hidden":false,"supportedReasoningEfforts":[{"reasoningEffort":"medium","description":"medium"}],"defaultReasoningEffort":"medium","isDefault":true}],"nextCursor":"repeat"}}'
  printf '%s\n' '{"id":3,"result":{"data":[{"id":"codex-page-2","model":"codex-page-2","displayName":"Codex Page 2","hidden":false,"supportedReasoningEfforts":[{"reasoningEffort":"medium","description":"medium"}],"defaultReasoningEffort":"medium","isDefault":false}],"nextCursor":"repeat"}}'
  cat >/dev/null
  exit 0
fi
echo "bad args $*" >&2
exit 7
"#,
        )
        .unwrap();
        let mut permissions = fs::metadata(&shim).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&shim, permissions).unwrap();
        shim
    }

    #[cfg(unix)]
    fn write_catalog_shim(dir: &Path, name: &str, success: bool) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let shim = dir.join(name);
        let body = if success {
            match name {
                "codex" => {
                    r#"#!/bin/sh
if [ "$1" = "app-server" ] && [ "$2" = "--stdio" ]; then
  printf '%s\n' '{"id":1,"result":{"userAgent":"forgra-catalog-shim/0.0.0","codexHome":"/tmp/fake","platformFamily":"unix","platformOs":"unix"}}'
  printf '%s\n' '{"id":2,"result":{"data":[{"id":"shim-codex","model":"shim-codex","displayName":"Shim Codex","hidden":false,"supportedReasoningEfforts":[{"reasoningEffort":"low","description":"low"}],"defaultReasoningEffort":"low","isDefault":true}],"nextCursor":null}}'
  cat >/dev/null
  exit 0
fi
echo "bad args $*" >&2
exit 7
"#
                }
                "agy" => {
                    r#"#!/bin/sh
if [ "$1" = "models" ]; then
  echo "captured agy stderr" >&2
  printf '%s\n' 'Gemini Shim (High)'
  printf '%s\n' 'Gemini Shim (Low)'
  exit 0
fi
echo "bad args $*" >&2
exit 7
"#
                }
                "opencode" => {
                    r#"#!/bin/sh
if [ "$1" = "models" ] && [ "$2" = "--standalone" ]; then
  printf '%s\n' 'opencode/shim-model'
  exit 0
fi
if [ "$1" = "acp" ]; then
  printf '%s\n' '{"id":1,"result":{"protocolVersion":1}}'
  printf '%s\n' '{"id":2,"result":{"sessionId":"probe","configOptions":[{"id":"model","category":"model","currentValue":"opencode/shim-model","options":[{"value":"opencode/shim-model","name":"Shim Model"}]},{"id":"effort","category":"thought_level","currentValue":"default","options":[{"value":"low","name":"Low"},{"value":"default","name":"Default"}]}]}}'
  printf '%s\n' '{"id":3,"result":{"configOptions":[{"id":"model","category":"model","currentValue":"opencode/shim-model","options":[{"value":"opencode/shim-model","name":"Shim Model"}]},{"id":"effort","category":"thought_level","currentValue":"default","options":[{"value":"low","name":"Low"},{"value":"default","name":"Default"}]}]}}'
  printf '%s\n' '{"id":4,"result":{}}'
  cat >/dev/null
  exit 0
fi
echo "bad args $*" >&2
exit 7
"#
                }
                _ => unreachable!(),
            }
        } else {
            "#!/bin/sh\necho failed discovery >&2\nexit 9\n"
        };
        fs::write(&shim, body).unwrap();
        let mut permissions = fs::metadata(&shim).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&shim, permissions).unwrap();
        shim
    }
}
