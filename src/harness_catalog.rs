pub(crate) mod antigravity;

use std::collections::{BTreeMap, BTreeSet};
use std::env;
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
use crate::workflows::types::HarnessKind;

#[cfg(windows)]
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

const CATALOG_FILE: &str = "tui-model-catalog.json";
const ALLOW_PROBE_CATALOG_ENV: &str = "FORGRA_ALLOW_PROBE_MODEL_CATALOG";
const TUI_PROBE_OUT_DIR_ENV: &str = "FORGRA_TUI_PROBE_OUT_DIR";
const FAKE_AGENT_RECORDS_ENV: &str = "FORGRA_FAKE_AGENT_RECORDS";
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
const OPEN_CODE_CATALOG_ARGS: &[&str] = &["models", "--verbose"];
const ANTIGRAVITY_CATALOG_ARGS: &[&str] = &["models"];
pub const CODEX_FALLBACK_MODEL: &str = "gpt-6.2-astra";
pub(crate) const ANTIGRAVITY_DEFAULT_MODEL: &str = "Gemini 4 Neon";
pub(crate) const ANTIGRAVITY_DEFAULT_EFFORT: &str = "High";

pub(crate) fn is_antigravity_default_model(value: &str) -> bool {
    value.eq_ignore_ascii_case(ANTIGRAVITY_DEFAULT_MODEL)
        || value.eq_ignore_ascii_case("gemini-4-neon")
}
pub const DEFAULT_REASONING_EFFORT: &str = "medium";
pub const GIT_CONFLICT_REASONING_EFFORT: &str = "xhigh";
const CLAUDE_FALLBACK_MODELS: &[FallbackHarnessModelInfo] = &[
    FallbackHarnessModelInfo {
        value: "sonnet",
        efforts: &[],
        is_default: false,
        default_effort: None,
    },
    FallbackHarnessModelInfo {
        value: "opus",
        efforts: &[],
        is_default: false,
        default_effort: None,
    },
    FallbackHarnessModelInfo {
        value: "haiku",
        efforts: &[],
        is_default: false,
        default_effort: None,
    },
];
// Known choices from the CLI codelab and observed `agy models` output.
const ANTIGRAVITY_FALLBACK_MODELS: &[FallbackHarnessModelInfo] = &[
    FallbackHarnessModelInfo {
        value: ANTIGRAVITY_DEFAULT_MODEL,
        efforts: &["Low", "Medium", ANTIGRAVITY_DEFAULT_EFFORT, "XHigh"],
        is_default: true,
        default_effort: Some(ANTIGRAVITY_DEFAULT_EFFORT),
    },
    FallbackHarnessModelInfo {
        value: "Gemini 3.5 Flash",
        efforts: &["Medium", "High", "Low"],
        is_default: false,
        default_effort: Some("Medium"),
    },
    FallbackHarnessModelInfo {
        value: "Gemini 3.1 Pro",
        efforts: &["Low", "High"],
        is_default: false,
        default_effort: None,
    },
    FallbackHarnessModelInfo {
        value: "Claude Sonnet 4.6",
        efforts: &["Thinking"],
        is_default: false,
        default_effort: None,
    },
    FallbackHarnessModelInfo {
        value: "Claude Opus 4.6",
        efforts: &["Thinking"],
        is_default: false,
        default_effort: None,
    },
    FallbackHarnessModelInfo {
        value: "GPT-OSS 120B",
        efforts: &["Medium"],
        is_default: false,
        default_effort: None,
    },
    FallbackHarnessModelInfo {
        value: "Gemini 4 Argon",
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
        value: "Orchestrator (Argon)",
        efforts: &[],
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
        harness: HarnessKind::Claude,
        efforts: &["low", "medium", "high", "xhigh", "max"],
        models: CLAUDE_FALLBACK_MODELS,
    },
    FallbackHarnessCatalogEntryInfo {
        harness: HarnessKind::Antigravity,
        efforts: &[],
        models: ANTIGRAVITY_FALLBACK_MODELS,
    },
    FallbackHarnessCatalogEntryInfo {
        harness: HarnessKind::OpenCode,
        efforts: &["low", "medium", "high", "max", "none"],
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
    fn catalog(self) -> HarnessCatalogEntry {
        HarnessCatalogEntry {
            models: self.models(),
            fallback_efforts: self.efforts(),
            ..Default::default()
        }
    }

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
        if let Some(neon) =
            self.model_for_harness(HarnessKind::Antigravity, ANTIGRAVITY_DEFAULT_MODEL)
        {
            *model = Some(neon.value);
            if effort.is_none() {
                *effort = neon.default_effort;
            }
        }
    }

    pub fn with_static_fallbacks() -> Self {
        let mut catalog = Self::default();
        catalog.ensure_static_fallbacks();
        catalog
    }

    pub fn ensure_static_fallbacks(&mut self) {
        if let Some(entry) = self.harnesses.get_mut(&HarnessKind::Antigravity) {
            entry.normalize_antigravity_cache();
        }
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

    pub fn selectable_models_for_harness(&self, harness: HarnessKind) -> Vec<HarnessModel> {
        let models = self.models_for_harness(harness);
        if !models.is_empty() || harness.real_kind() != HarnessKind::Codex {
            return models;
        }
        vec![codex_selectable_fallback_model(
            self.fallback_efforts_for_harness(harness),
        )]
    }

    pub fn default_model_for_harness(&self, harness: HarnessKind) -> Option<String> {
        let harness = harness.real_kind();
        let models = self.models_for_harness(harness);
        models
            .iter()
            .find(|model| harness == HarnessKind::Codex && model.value == CODEX_FALLBACK_MODEL)
            .or_else(|| models.iter().find(|model| model.is_default))
            .or_else(|| models.first())
            .map(|model| model.value.clone())
            .or_else(|| (harness == HarnessKind::Codex).then(|| CODEX_FALLBACK_MODEL.to_owned()))
    }

    pub fn fallback_efforts_for_harness(&self, harness: HarnessKind) -> Vec<String> {
        self.harness(harness).fallback_efforts
    }

    pub fn efforts_for_model(&self, harness: HarnessKind, model: &str) -> Option<Vec<String>> {
        if harness.real_kind() == HarnessKind::Antigravity {
            return self.harness(harness).antigravity_model_efforts(model);
        }
        self.model_for_harness(harness, model)
            .map(|model| model.efforts)
    }

    pub fn default_effort_for_model(
        &self,
        harness: HarnessKind,
        model: Option<&str>,
        preferred: &str,
    ) -> String {
        if let Some(preferred) = normalized_string(preferred) {
            return preferred;
        }
        model
            .and_then(|model| self.model_for_harness(harness, model))
            .and_then(|model| model.default_effort)
            .unwrap_or_else(|| DEFAULT_REASONING_EFFORT.to_owned())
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
            // Older caches could store the keys of a modalities object instead of its inputs.
            && !inputs.iter().any(|input| matches!(input.as_str(), "input" | "output"))
            && !inputs
                .iter()
                .any(|input| input.eq_ignore_ascii_case("image"))
        {
            let capabilities = if model.is_text_only() {
                "is advertised as text-only"
            } else {
                "does not advertise image input"
            };
            bail!(
                "{} model '{}' {capabilities} and cannot receive image attachments",
                harness.real_kind().display_name(),
                model.value
            );
        }
        Ok(())
    }

    pub fn codex_fast_capability(&self, model: Option<&str>) -> CodexFastCapability {
        model
            .and_then(|model| self.model_for_harness(HarnessKind::Codex, model))
            .map(|model| model.codex_fast)
            .unwrap_or(CodexFastCapability::Unknown)
    }

    fn model_for_harness(&self, harness: HarnessKind, model: &str) -> Option<HarnessModel> {
        self.harness(harness)
            .models
            .into_iter()
            .find(|entry| entry.value == model)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessCatalogEntry {
    #[serde(default)]
    pub models: Vec<HarnessModel>,
    #[serde(default)]
    pub fallback_efforts: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub antigravity_model_labels: BTreeMap<String, String>,
}

impl HarnessCatalogEntry {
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
    fn is_text_only(&self) -> bool {
        self.input_modalities.as_ref().is_some_and(|inputs| {
            !inputs.is_empty()
                && inputs
                    .iter()
                    .all(|input| input.eq_ignore_ascii_case("text"))
        })
    }

    fn plain(value: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            display: None,
            is_default: false,
            context_window_tokens: None,
            input_modalities: None,
            efforts: Vec::new(),
            default_effort: None,
            codex_fast: CodexFastCapability::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogRefresh {
    pub catalog: HarnessCatalog,
    pub warnings: Vec<String>,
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

    match serde_json::from_str::<HarnessCatalog>(&text) {
        Ok(mut catalog) => {
            catalog.ensure_static_fallbacks();
            let scrubbed_probe =
                !probe_model_catalogs_allowed() && scrub_probe_model_catalog(&mut catalog);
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

pub fn tui_model_catalog_path(base: &Utf8Path) -> Utf8PathBuf {
    forgra_root(base).join(CATALOG_FILE)
}

pub async fn refresh_tui_model_catalog(
    base: Utf8PathBuf,
    cached: HarnessCatalog,
) -> CatalogRefresh {
    let mut results = Vec::new();
    for harness in HarnessKind::REAL_HARNESSES.iter().copied() {
        results.push((harness, discover_harness_catalog(&base, harness).await));
    }
    let (catalog, mut warnings) = merge_catalog_results(cached, results);
    if let Err(error) = save_tui_model_catalog(&base, &catalog) {
        warnings.push(format!("TUI model catalog cache save failed: {error:#}"));
    }
    CatalogRefresh { catalog, warnings }
}

pub fn merge_catalog_results(
    mut cached: HarnessCatalog,
    results: impl IntoIterator<Item = (HarnessKind, Result<HarnessCatalogEntry>)>,
) -> (HarnessCatalog, Vec<String>) {
    let mut warnings = Vec::new();
    let allow_probe = probe_model_catalogs_allowed();
    if !allow_probe && scrub_probe_model_catalog(&mut cached) {
        warnings
            .push("cached model catalog contained probe fake entries; ignoring them".to_owned());
    }
    for (harness, result) in results {
        match result {
            Ok(mut catalog) => {
                if !allow_probe && scrub_probe_catalog_entry(&mut catalog) {
                    warnings.push(format!(
                        "{} model discovery returned probe fake entries; ignoring them",
                        harness.display_name()
                    ));
                }
                cached.harnesses.insert(harness.real_kind(), catalog);
            }
            Err(error) => {
                warnings.push(format!(
                    "{} model discovery failed; using cached values: {error:#}",
                    harness.display_name()
                ));
            }
        }
    }
    cached.ensure_static_fallbacks();
    (cached, warnings)
}

fn probe_model_catalogs_allowed() -> bool {
    env_truthy(ALLOW_PROBE_CATALOG_ENV)
        || env::var_os(TUI_PROBE_OUT_DIR_ENV).is_some()
        || env::var_os(FAKE_AGENT_RECORDS_ENV).is_some()
}

fn env_truthy(name: &str) -> bool {
    env::var(name)
        .ok()
        .is_some_and(|value| matches!(value.trim(), "1" | "true" | "TRUE" | "yes" | "YES"))
}

fn scrub_probe_model_catalog(catalog: &mut HarnessCatalog) -> bool {
    let mut scrubbed = false;
    for entry in catalog.harnesses.values_mut() {
        scrubbed |= scrub_probe_catalog_entry(entry);
    }
    scrubbed
}

fn scrub_probe_catalog_entry(entry: &mut HarnessCatalogEntry) -> bool {
    let before = entry.models.len();
    entry
        .models
        .retain(|model| !known_probe_model_signature(model));
    entry
        .antigravity_model_labels
        .retain(|id, label| !known_probe_model_text(antigravity::model_choice(id, label).0));
    entry.models.len() != before
}

fn known_probe_model_signature(model: &HarnessModel) -> bool {
    known_probe_model_text(&model.value)
        || model.display.as_deref().is_some_and(known_probe_model_text)
}

fn known_probe_model_text(value: &str) -> bool {
    let normalized = value.trim().to_ascii_lowercase();
    matches!(
        normalized.as_str(),
        "gpt-probe" | "gpt probe" | "probe-model" | "probe/probe-model" | "gemini probe"
    )
}

pub fn parse_codex_debug_models(text: &str) -> Result<HarnessCatalogEntry> {
    parse_harness_models(text, HarnessKind::Codex, collect_codex_models)
}

pub fn parse_open_code_verbose_models(text: &str) -> Result<HarnessCatalogEntry> {
    parse_harness_models(text, HarnessKind::OpenCode, collect_open_code_models)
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

pub fn claude_fallback_catalog() -> HarnessCatalogEntry {
    fallback_harness_catalog(HarnessKind::Claude)
}

async fn discover_harness_catalog(
    base: &Utf8Path,
    harness: HarnessKind,
) -> Result<HarnessCatalogEntry> {
    let harness = harness.real_kind();
    match harness {
        HarnessKind::Codex => discover_codex_catalog(base).await,
        HarnessKind::Claude => Ok(fallback_harness_catalog(harness)),
        HarnessKind::Antigravity => match discover_command_catalog(
            harness,
            ANTIGRAVITY_CATALOG_ARGS,
            parse_antigravity_models,
        )
        .await
        {
            Ok(catalog) => Ok(catalog),
            Err(error) => {
                tracing::debug!(
                    "Antigravity model discovery failed; leaving catalog empty: {error:#}"
                );
                Ok(fallback_harness_catalog(harness))
            }
        },
        HarnessKind::OpenCode => {
            discover_command_catalog(
                harness,
                OPEN_CODE_CATALOG_ARGS,
                parse_open_code_verbose_models,
            )
            .await
        }
        _ => unreachable!("real_kind normalizes fake harness variants"),
    }
}

async fn discover_command_catalog(
    harness: HarnessKind,
    args: &[&str],
    parse: fn(&str) -> Result<HarnessCatalogEntry>,
) -> Result<HarnessCatalogEntry> {
    let output = run_catalog_command(harness, args).await?;
    parse(&output).with_context(|| format!("parsing `{}`", catalog_command_label(harness, args)))
}

fn codex_selectable_fallback_model(fallback_efforts: Vec<String>) -> HarnessModel {
    let mut model = HarnessModel::plain(CODEX_FALLBACK_MODEL);
    model.is_default = true;
    model.efforts = fallback_efforts;
    model.default_effort = Some(DEFAULT_REASONING_EFFORT.to_owned());
    model
}

async fn discover_codex_catalog(base: &Utf8Path) -> Result<HarnessCatalogEntry> {
    let mut client = CodexProcessPool::global().borrow(base).await?;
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
    let command = harness.command_name();
    let executable = resolve_command(command)?;
    let mut child = catalog_command(executable, args);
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

fn catalog_command(executable: impl AsRef<OsStr>, args: &[&str]) -> Command {
    let mut command = Command::new(executable);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    configure_catalog_command_platform(&mut command);
    command
}

#[cfg(windows)]
fn configure_catalog_command_platform(command: &mut Command) {
    command.creation_flags(catalog_command_creation_flags());
}

#[cfg(not(windows))]
fn configure_catalog_command_platform(_command: &mut Command) {}

#[cfg(windows)]
fn catalog_command_creation_flags() -> u32 {
    CREATE_NO_WINDOW
}

fn catalog_command_label(harness: HarnessKind, args: &[&str]) -> String {
    format!("{} {}", harness.command_name(), args.join(" "))
}

fn fallback_harness_catalog(harness: HarnessKind) -> HarnessCatalogEntry {
    fallback_harness_catalog_info(harness).catalog()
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
    model.codex_fast = codex_fast_capability_from_object(object);
    models.push(model);
}

fn collect_open_code_models(value: &Value, models: &mut Vec<HarnessModel>) {
    collect_model_values(value, models, collect_open_code_model);
}

fn collect_open_code_model(object: &Map<String, Value>, models: &mut Vec<HarnessModel>) {
    let Some(id) = first_string(object, &["id", "model", "slug", "name"]) else {
        return;
    };
    let provider = provider_id(object);
    let selectable = match provider {
        Some(provider) if id.starts_with(&format!("{provider}/")) => id,
        Some(provider) => format!("{provider}/{id}"),
        None if id.contains('/') => id,
        None => return,
    };
    let efforts = object
        .get("variants")
        .map(efforts_from_value)
        .unwrap_or_default();
    models.push(discovered_model(object, selectable, efforts));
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
    }
}

fn codex_fast_capability_from_object(object: &Map<String, Value>) -> CodexFastCapability {
    const KEYS: &[&str] = &[
        "serviceTiers",
        "service_tiers",
        "additionalSpeedTiers",
        "additional_speed_tiers",
    ];
    let tier_metadata = KEYS.iter().find_map(|key| object.get(*key)).or_else(|| {
        ["model", "metadata", "capabilities"]
            .iter()
            .filter_map(|key| object.get(*key).and_then(Value::as_object))
            .find_map(|nested| KEYS.iter().find_map(|key| nested.get(*key)))
    });
    let Some(tiers) = tier_metadata else {
        return CodexFastCapability::Unknown;
    };
    if value_mentions_fast_tier(tiers) {
        CodexFastCapability::Supported
    } else {
        CodexFastCapability::Unsupported
    }
}

fn value_mentions_fast_tier(value: &Value) -> bool {
    match value {
        Value::String(value) => value.eq_ignore_ascii_case("fast"),
        Value::Array(values) => values.iter().any(value_mentions_fast_tier),
        Value::Object(object) => object.iter().any(|(key, value)| {
            key.eq_ignore_ascii_case("fast") || value_mentions_fast_tier(value)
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
            // opencode reports a separate boolean per input format.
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

fn provider_id(object: &Map<String, Value>) -> Option<String> {
    match object.get("provider") {
        Some(Value::String(provider)) => normalized_string(provider),
        Some(Value::Object(provider)) => first_string(provider, &["id", "name", "slug"]),
        _ => first_string(object, &["provider_id", "providerID"]),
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
                HarnessKind::Claude,
                HarnessKind::Antigravity,
                HarnessKind::OpenCode,
            ]
        );
        assert_eq!(
            catalog_command_label(HarnessKind::OpenCode, OPEN_CODE_CATALOG_ARGS),
            "opencode models --verbose"
        );
        assert_eq!(
            catalog_command_label(HarnessKind::Antigravity, ANTIGRAVITY_CATALOG_ARGS),
            "agy models"
        );
    }

    #[tokio::test]
    async fn direct_discovery_dispatch_uses_static_and_command_fallbacks() {
        let (_temp, root) = temp_utf8_dir();
        let shim_dir = root.join("bin").into_std_path_buf();
        fs::create_dir_all(&shim_dir).unwrap();
        write_catalog_shim(&shim_dir, "agy", false);
        let _env = PathEnvGuard::prepend(&shim_dir);

        let claude = discover_harness_catalog(&root, HarnessKind::Claude)
            .await
            .unwrap();
        assert_eq!(
            claude
                .models
                .iter()
                .map(|model| model.value.as_str())
                .collect::<Vec<_>>(),
            ["sonnet", "opus", "haiku"]
        );

        let antigravity = discover_harness_catalog(&root, HarnessKind::Antigravity)
            .await
            .unwrap();
        assert_eq!(antigravity.models[0].value, "Gemini 4 Neon");
    }

    #[cfg(windows)]
    #[test]
    fn catalog_commands_use_windows_no_window_flag() {
        assert_eq!(catalog_command_creation_flags(), CREATE_NO_WINDOW);
    }

    #[tokio::test]
    async fn catalog_commands_capture_stdout_and_stderr() {
        let (_temp, root) = temp_utf8_dir();
        let shim_dir = root.join("bin").into_std_path_buf();
        fs::create_dir_all(&shim_dir).unwrap();
        let executable = write_catalog_shim(&shim_dir, "opencode", true);

        let mut child = catalog_command(executable, OPEN_CODE_CATALOG_ARGS)
            .spawn()
            .unwrap();
        let mut stdout = child.stdout.take().expect("catalog stdout is piped");
        let mut stderr = child.stderr.take().expect("catalog stderr is piped");
        let mut stdout_text = String::new();
        let mut stderr_text = String::new();
        stdout.read_to_string(&mut stdout_text).await.unwrap();
        stderr.read_to_string(&mut stderr_text).await.unwrap();
        let status = child.wait().await.unwrap();

        assert!(status.success());
        assert!(stdout_text.contains("\"opencode-model\""), "{stdout_text}");
        assert!(
            stderr_text.contains("captured opencode stderr"),
            "{stderr_text}"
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
                    "Gemini 4 Neon",
                    vec!["Low", "Medium", "High", "XHigh"],
                    true,
                    Some("High")
                ),
                (
                    "Gemini 3.5 Flash",
                    vec!["Medium", "High", "Low"],
                    false,
                    Some("Medium")
                ),
                ("Gemini 3.1 Pro", vec!["Low", "High"], false, None),
                ("Claude Sonnet 4.6", vec!["Thinking"], false, None),
                ("Claude Opus 4.6", vec!["Thinking"], false, None),
                ("GPT-OSS 120B", vec!["Medium"], false, None),
                ("Gemini 4 Argon", vec!["Low", "Medium", "High"], false, None),
                ("Orchestrator (Neon)", vec![], false, None),
                ("Orchestrator (Argon)", vec![], false, None),
            ]
        );
        let catalog = HarnessCatalog::with_static_fallbacks();
        assert_eq!(
            catalog.default_model_for_harness(HarnessKind::Antigravity),
            Some("Gemini 4 Neon".to_owned())
        );
    }

    #[test]
    fn codex_selectable_fallback_model_has_default_fields() {
        let catalog = HarnessCatalog::default();

        let models = catalog.selectable_models_for_harness(HarnessKind::Codex);

        assert_eq!(models.len(), 1);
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
            CodexFastCapability::Supported
        );
        assert_eq!(capabilities["legacy-cache"], CodexFastCapability::Unknown);
    }

    #[test]
    fn older_cached_catalog_defaults_fast_capability_to_unknown() {
        let model: HarnessModel = serde_json::from_value(serde_json::json!({
            "value": "cached",
            "efforts": []
        }))
        .unwrap();

        assert_eq!(model.codex_fast, CodexFastCapability::Unknown);
    }

    #[test]
    fn codex_default_model_prefers_6_2_astra_over_advertised_6_astra() {
        let mut advertised_default = HarnessModel::plain("gpt-6-astra");
        advertised_default.is_default = true;
        let catalog = HarnessCatalog {
            harnesses: BTreeMap::from([(
                HarnessKind::Codex,
                HarnessCatalogEntry {
                    models: vec![advertised_default, HarnessModel::plain("gpt-6.2-astra")],
                    fallback_efforts: Vec::new(),
                    ..Default::default()
                },
            )]),
        };

        assert_eq!(
            catalog.default_model_for_harness(HarnessKind::Codex),
            Some("gpt-6.2-astra".to_owned())
        );
    }

    #[test]
    fn codex_default_model_uses_catalog_default_then_first_when_preferred_is_absent() {
        let first = HarnessModel::plain("gpt-first");
        let mut advertised_default = HarnessModel::plain("gpt-6-astra");
        advertised_default.is_default = true;
        let mut catalog = HarnessCatalog {
            harnesses: BTreeMap::from([(
                HarnessKind::Codex,
                HarnessCatalogEntry {
                    models: vec![first, advertised_default],
                    fallback_efforts: Vec::new(),
                    ..Default::default()
                },
            )]),
        };

        assert_eq!(
            catalog.default_model_for_harness(HarnessKind::Codex),
            Some("gpt-6-astra".to_owned())
        );

        catalog
            .harnesses
            .get_mut(&HarnessKind::Codex)
            .unwrap()
            .models[1]
            .is_default = false;
        assert_eq!(
            catalog.default_model_for_harness(HarnessKind::Codex),
            Some("gpt-first".to_owned())
        );
    }

    #[test]
    fn codex_default_model_uses_shared_fallback_when_catalog_is_empty() {
        assert_eq!(
            HarnessCatalog::default().default_model_for_harness(HarnessKind::Codex),
            Some(CODEX_FALLBACK_MODEL.to_owned())
        );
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
                .default_model_for_harness(HarnessKind::Codex)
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
        let models = parse_open_code_verbose_models(r#"
            {"id":"p/audio","capabilities":{"input":{"image":false,"audio":true},"output":{"image":true}}}
            {"id":"p/vision","capabilities":{"input":{"text":true,"image":true}}}
            {"id":"p/unknown","capabilities":{"output":{"image":false}}}
            {"id":"p/off","capabilities":{"input":{"image":false}}}
            {"id":"p/text","modalities":{"input":["text"],"output":["image"]}}
            {"id":"p/malformed","inputModalities":[null]}
        "#).unwrap();
        let catalog = HarnessCatalog {
            harnesses: BTreeMap::from([(HarnessKind::OpenCode, models)]),
        };
        for id in ["p/audio", "p/off", "p/text"] {
            let message = catalog
                .validate_image_input(HarnessKind::FakeOpenCode, Some(id))
                .unwrap_err()
                .to_string();
            assert!(
                message.contains(id) && message.contains("OpenCode"),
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
                .validate_image_input(HarnessKind::OpenCode, model)
                .unwrap();
        }
        catalog
            .validate_image_input(HarnessKind::Codex, Some("p/text"))
            .unwrap();
    }

    #[test]
    fn parses_open_code_verbose_models_and_variants() {
        let catalog = parse_open_code_verbose_models(
            r#"
            {"provider":"opencode","id":"gpt-5.5","display":"OpenCode GPT","default":true,"variants":[{"id":"low"},{"id":"medium"},{"id":"none"}]}
            {"provider":{"id":"opencode"},"id":"gpt-5.4-mini","display":"opencode/gpt-5.4-mini","variants":[]}
            "#,
        )
        .unwrap();

        assert_eq!(catalog.models.len(), 2);
        assert_eq!(catalog.models[0].value, "opencode/gpt-5.5");
        assert_eq!(catalog.models[0].display.as_deref(), Some("OpenCode GPT"));
        assert!(catalog.models[0].is_default);
        assert_eq!(catalog.models[0].efforts, ["low", "medium", "none"]);
        assert_eq!(catalog.models[1].value, "opencode/gpt-5.4-mini");
        assert!(catalog.models[1].display.is_none());
        assert!(catalog.models[1].efforts.is_empty());
    }

    #[test]
    fn antigravity_cli_and_legacy_cache_agree_on_models_and_efforts() {
        let discovered = parse_antigravity_models(antigravity::OBSERVED_MODELS).unwrap();
        let (_temp, root) = temp_utf8_dir();
        let cached = serde_json::json!({"harnesses": {"antigravity": {"models": [
            {"value": "gemini-4-neon-high\tGemini 4 Neon", "efforts": ["High"]},
            {"value": "gemini-4-neon-xhigh\tGemini 4 Neon", "efforts": ["XHigh"]},
            {"value": "gemini-4-neon-medium\tGemini 4 Neon", "efforts": ["Medium"]},
            {"value": "gemini-4-neon-low\tGemini 4 Neon", "efforts": ["Low"]},
            {"value": "gemini-4-argon-medium\tGemini 4 Argon", "efforts": ["Medium"]},
            {"value": "gemini-4-argon-high\tGemini 4 Argon", "efforts": ["High"]},
            {"value": "gemini-4-argon-low\tGemini 4 Argon", "efforts": ["Low"]},
            {"value": "gemini-pro-orchestrator-neon\tOrchestrator", "efforts": ["Neon"]},
            {"value": "gemini-pro-orchestrator-g1-pro\tOrchestrator", "efforts": ["Argon"]}
        ]}}});
        write_json(tui_model_catalog_path(&root), &cached).unwrap();
        let (loaded, warning) = load_tui_model_catalog(&root);
        assert!(warning.is_none());
        let entry = loaded.harness(HarnessKind::Antigravity);
        assert_eq!(entry, discovered);
        let names: Vec<_> = entry.models.iter().map(|m| m.value.as_str()).collect();
        assert_eq!(
            names,
            [
                "Gemini 4 Neon",
                "Gemini 4 Argon",
                "Orchestrator (Neon)",
                "Orchestrator (Argon)"
            ]
        );
        assert_eq!(entry.models[0].efforts, ["Low", "Medium", "High", "XHigh"]);
        assert!(entry.models[2..].iter().all(|m| m.efforts.is_empty()));
        let saved = Some("gemini-4-neon-xhigh\tGemini 4 Neon");
        assert_eq!(
            entry.antigravity_selection(saved, None),
            (Some("Gemini 4 Neon".into()), Some("XHigh".into()))
        );
        assert_eq!(
            entry.antigravity_selection(saved, Some("Low")).1.as_deref(),
            Some("Low")
        );
        assert_eq!(
            entry.antigravity_selection(
                Some("gemini-pro-orchestrator-g1-pro\tOrchestrator"),
                Some("Argon")
            ),
            (Some("Orchestrator (Argon)".into()), None)
        );
        save_tui_model_catalog(&root, &loaded).unwrap();
        assert_eq!(load_tui_model_catalog(&root).0, loaded);
    }

    #[test]
    fn antigravity_single_column_cache_restores_qualified_models_and_saved_pairs() {
        let (_temp, root) = temp_utf8_dir();
        let cache = serde_json::json!({"harnesses": {"antigravity": {"models": [
            {"value": "Orchestrator", "efforts": ["Neon", "Argon"]}
        ]}}});
        write_json(tui_model_catalog_path(&root), &cache).unwrap();
        let (catalog, warning) = load_tui_model_catalog(&root);
        assert!(warning.is_none());
        let entry = catalog.harness(HarnessKind::Antigravity);
        let choices =
            parse_antigravity_models("Orchestrator (Neon)\nOrchestrator (Argon)").unwrap();
        assert_eq!(entry, choices);
        for qualifier in ["Neon", "Argon"] {
            assert_eq!(
                entry.antigravity_selection(Some("Orchestrator"), Some(qualifier)),
                (Some(format!("Orchestrator ({qualifier})")), None)
            );
        }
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
    fn cached_antigravity_variant_ids_are_merged_on_load() {
        let (_temp, root) = temp_utf8_dir();
        write_json(
            tui_model_catalog_path(&root),
            &serde_json::json!({"harnesses":{"antigravity":{"models":[
                {"value":"gpt-oss-120b-medium\tGPT-OSS 120B","efforts":["Medium"]},
                {"value":"gemini-4-neon-low\tGemini 4 Neon","efforts":["Low"]},
                {"value":"gemini-4-neon-high\tGemini 4 Neon","efforts":["High"]},
                {"value":"Gemini 4 Neon","efforts":["High"]},
                {"value":"Orchestrator","efforts":["Neon", "Argon"]}
            ]}}}),
        )
        .unwrap();
        let (catalog, warning) = load_tui_model_catalog(&root);
        assert!(warning.is_none());
        let harness = HarnessKind::Antigravity;
        let models = catalog.selectable_models_for_harness(harness);
        assert_eq!(models.len(), 4);
        assert_eq!(models[0].value, "GPT-OSS 120B");
        assert_eq!(models[0].efforts, ["Medium"]);
        assert_eq!(models[2].value, "Orchestrator (Neon)");
        assert_eq!(models[3].value, "Orchestrator (Argon)");
        assert_eq!(
            catalog.default_model_for_harness(harness).as_deref(),
            Some("Gemini 4 Neon")
        );
        assert_eq!(models[1].efforts, ["Low", "High"]);
        assert_eq!(models[1].default_effort.as_deref(), Some("High"));
    }

    #[test]
    fn cached_antigravity_static_fallback_is_upgraded() {
        let mut catalog = HarnessCatalog::with_static_fallbacks();
        let prior = &mut catalog
            .harnesses
            .get_mut(&HarnessKind::Antigravity)
            .unwrap()
            .models;
        prior.truncate(6); // The old fallback ended with GPT-OSS.
        prior.remove(0);
        prior[0].is_default = true;
        catalog.ensure_static_fallbacks();
        assert_eq!(
            catalog.models_for_harness(HarnessKind::Antigravity),
            fallback_harness_catalog(HarnessKind::Antigravity).models
        );
    }

    #[test]
    fn claude_fallback_uses_local_aliases_and_efforts() {
        let catalog = claude_fallback_catalog();
        assert_eq!(
            catalog
                .models
                .iter()
                .map(|model| model.value.as_str())
                .collect::<Vec<_>>(),
            ["sonnet", "opus", "haiku"]
        );
        assert_eq!(
            catalog.fallback_efforts,
            ["low", "medium", "high", "xhigh", "max"]
        );
    }

    #[test]
    fn stale_legacy_catalog_key_is_ignored() {
        let catalog: HarnessCatalog = serde_json::from_str(
            r#"{
                "agents": {
                    "codex": {
                        "models": [{ "value": "old-codex" }],
                        "fallback_efforts": ["old"]
                    }
                },
                "harnesses": {
                    "claude": {
                        "models": [{ "value": "new-claude" }],
                        "fallback_efforts": ["new"]
                    }
                },
                "unknown": true
            }"#,
        )
        .unwrap();

        assert!(!catalog.harnesses.contains_key(&HarnessKind::Codex));
        assert_eq!(
            catalog.harnesses[&HarnessKind::Claude].models[0].value,
            "new-claude"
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
                    }],
                    fallback_efforts: vec!["high".to_owned()],
                    ..Default::default()
                },
            )]),
        };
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
                    HarnessKind::OpenCode,
                    Ok(fallback_harness_catalog(HarnessKind::OpenCode)),
                ),
            ],
        );
        assert_eq!(warnings.len(), 1);
        assert_eq!(
            merged.models_for_harness(HarnessKind::Codex)[0].value,
            "cached-codex"
        );
        assert!(merged.harnesses.contains_key(&HarnessKind::OpenCode));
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
            invalid.fallback_efforts_for_harness(HarnessKind::OpenCode),
            ["low", "medium", "high", "max", "none"]
        );

        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        let (_unreadable, warning) = load_tui_model_catalog(&root);
        assert!(warning.unwrap().contains("TUI model catalog ignored"));
    }

    #[test]
    fn load_scrubs_probe_catalog_entries_outside_probe_context() {
        let _env = EnvVarGuard::set([
            (ALLOW_PROBE_CATALOG_ENV, None),
            (TUI_PROBE_OUT_DIR_ENV, None),
            (FAKE_AGENT_RECORDS_ENV, None),
        ]);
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
                        }],
                        fallback_efforts: Vec::new(),
                        ..Default::default()
                    },
                ),
                (
                    HarnessKind::OpenCode,
                    HarnessCatalogEntry {
                        models: vec![HarnessModel {
                            value: "probe/probe-model".to_owned(),
                            display: None,
                            is_default: true,
                            context_window_tokens: None,
                            input_modalities: None,
                            efforts: Vec::new(),
                            default_effort: None,
                            codex_fast: CodexFastCapability::Unknown,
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
            "Gemini 4 Neon"
        );
        assert!(loaded.models_for_harness(HarnessKind::OpenCode).is_empty());
    }

    #[test]
    fn probe_catalog_entries_are_allowed_in_probe_context() {
        let _env = EnvVarGuard::set([
            (ALLOW_PROBE_CATALOG_ENV, Some("1")),
            (TUI_PROBE_OUT_DIR_ENV, None),
            (FAKE_AGENT_RECORDS_ENV, None),
        ]);
        let (_temp, root) = temp_utf8_dir();
        let catalog = HarnessCatalog {
            harnesses: BTreeMap::from([(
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
                    }],
                    fallback_efforts: Vec::new(),
                    ..Default::default()
                },
            )]),
        };
        save_tui_model_catalog(&root, &catalog).unwrap();

        let (loaded, warning) = load_tui_model_catalog(&root);

        assert!(warning.is_none());
        assert_eq!(
            loaded.models_for_harness(HarnessKind::Codex)[0].value,
            "gpt-probe"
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

        let refresh =
            refresh_tui_model_catalog(root.clone(), HarnessCatalog::with_static_fallbacks()).await;

        assert!(refresh.warnings.is_empty(), "{:?}", refresh.warnings);
        assert_eq!(
            refresh.catalog.models_for_harness(HarnessKind::Codex)[0].value,
            "shim-codex"
        );
        assert_eq!(
            refresh.catalog.models_for_harness(HarnessKind::OpenCode)[0].value,
            "shim/opencode-model"
        );
        assert_eq!(
            refresh.catalog.models_for_harness(HarnessKind::Antigravity)[0].value,
            "Gemini Shim"
        );
        assert!(tui_model_catalog_path(&root).is_file());

        let error = run_catalog_command(HarnessKind::OpenCode, &["bad"])
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("opencode bad exited with status"), "{error}");
        assert!(error.contains("bad args bad"), "{error}");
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
                    }],
                    fallback_efforts: vec!["low".to_owned()],
                    ..Default::default()
                },
            )]),
        };
        let refresh = refresh_tui_model_catalog(root, cached).await;

        assert_eq!(refresh.warnings.len(), 2);
        assert_eq!(
            refresh.catalog.models_for_harness(HarnessKind::Codex)[0].value,
            "cached"
        );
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
            refresh.catalog.models_for_harness(HarnessKind::OpenCode)[0].value,
            "shim/opencode-model"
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
            saved.models_for_harness(HarnessKind::OpenCode)[0].value,
            "shim/opencode-model"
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
        fs::write(root.join(".forgra"), "not a directory").unwrap();
        let _env = PathEnvGuard::prepend(&shim_dir);

        let refresh =
            refresh_tui_model_catalog(root, HarnessCatalog::with_static_fallbacks()).await;

        assert_eq!(refresh.warnings.len(), 1);
        assert!(refresh.warnings[0].contains("cache save failed"));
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

        let open_code = parse_open_code_verbose_models(
            r#"
            [
              {"provider_id":"provider","model":"model-a","variants":{"compact":true,"full":true}},
              {"providerID":"provider","id":"provider/model-b"},
              {"id":"standalone/model-c","variants":{"variants":[42, {"value":"none"}]}},
              {"provider":"provider"},
              {"provider":"provider","id":"provider/model-d","variants":true},
              {"id":"missing-provider"}
            ]
            "#,
        )
        .unwrap();
        assert_eq!(
            open_code
                .models
                .iter()
                .map(|model| model.value.as_str())
                .collect::<Vec<_>>(),
            [
                "provider/model-a",
                "provider/model-b",
                "standalone/model-c",
                "provider/model-d"
            ]
        );
        assert_eq!(open_code.models[0].efforts, ["compact", "full"]);
        assert_eq!(open_code.models[2].efforts, ["none"]);

        let codex =
            parse_codex_debug_models(r#"[123, {"id":"codex-alt","supported_efforts":"medium"}]"#)
                .unwrap();
        assert_eq!(codex.models[0].value, "codex-alt");
        assert_eq!(codex.models[0].efforts, ["medium"]);

        assert!(parse_codex_debug_models("").is_err());
        assert!(parse_codex_debug_models("not json").is_err());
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

    struct EnvVarGuard {
        _lock: MutexGuard<'static, ()>,
        originals: Vec<(&'static str, Option<OsString>)>,
    }

    impl EnvVarGuard {
        fn set<const N: usize>(vars: [(&'static str, Option<&str>); N]) -> Self {
            let lock = ENV_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let originals = vars
                .iter()
                .map(|(name, _)| (*name, env::var_os(name)))
                .collect::<Vec<_>>();
            for (name, value) in vars {
                // SAFETY: the test guard serializes and restores environment mutation.
                unsafe {
                    if let Some(value) = value {
                        env::set_var(name, value);
                    } else {
                        env::remove_var(name);
                    }
                }
            }
            Self {
                _lock: lock,
                originals,
            }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            for (name, value) in &self.originals {
                // SAFETY: EnvVarGuard holds ENV_LOCK for the entire mutation window.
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
            let mut originals = vec![("PATH", original_path)];
            originals.push((
                "FORGRA_CATALOG_TEST_ABSENT_ENV",
                env::var_os("FORGRA_CATALOG_TEST_ABSENT_ENV"),
            ));

            #[cfg(windows)]
            {
                originals.push(("PATHEXT", env::var_os("PATHEXT")));
            }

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
                "opencode" => {
                    r#"@echo off
if "%1"=="models" if "%2"=="--verbose" (
  echo captured opencode stderr 1>&2
  echo {"provider":"shim","id":"opencode-model","variants":["none"]}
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
                "opencode" => {
                    r#"#!/bin/sh
if [ "$1" = "models" ] && [ "$2" = "--verbose" ]; then
  echo "captured opencode stderr" >&2
  printf '%s\n' '{"provider":"shim","id":"opencode-model","variants":["none"]}'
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
