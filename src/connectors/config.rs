use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use anyhow::{Context, Result, anyhow, bail};
use camino::Utf8Path;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::artifacts::{forgra_root, write_json};
use crate::github::{GitHubPrMode, GitHubRepo, GitHubSettings, infer_repo_from_origin};

use super::jira::{default_jira_issue_type, default_jira_sync_jql, normalize_jira_site_url};

pub(super) const TUI_CONFIG_FILE: &str = "tui.json";
const DEFAULT_SYNC_INTERVAL_MINUTES: u64 = 15;
pub(super) const DEFAULT_WORKFLOW_ID: &str = "plan_implement_review";
pub const DEFAULT_GITHUB_CONNECTOR_ID: &str = "github";

fn default_sync_interval_minutes() -> u64 {
    DEFAULT_SYNC_INTERVAL_MINUTES
}

fn default_workflow_id() -> String {
    DEFAULT_WORKFLOW_ID.to_owned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackerProvider {
    #[serde(rename = "github")]
    GitHub,
    Linear,
    Jira,
}

impl TrackerProvider {
    pub fn id(self) -> &'static str {
        match self {
            Self::GitHub => "github",
            Self::Linear => "linear",
            Self::Jira => "jira",
        }
    }

    pub fn compact_prefix(self) -> &'static str {
        match self {
            Self::GitHub => "gh",
            Self::Linear => "lin",
            Self::Jira => "jira",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodeHostProvider {
    #[serde(rename = "github")]
    GitHub,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrackerConnectorConfig {
    #[serde(default)]
    pub enabled: bool,
    pub provider: TrackerProvider,
    #[serde(default = "default_sync_interval_minutes")]
    pub sync_interval_minutes: u64,
    #[serde(default = "default_workflow_id")]
    pub default_workflow_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_start_label: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_strict_optional_github_repo"
    )]
    pub repo: Option<GitHubRepo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_issue_create_labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_create_labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_jql: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue_type: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub create_fields: BTreeMap<String, Value>,
}

impl TrackerConnectorConfig {
    pub fn from_github_settings(settings: &GitHubSettings) -> Self {
        Self {
            enabled: settings.enabled,
            provider: TrackerProvider::GitHub,
            sync_interval_minutes: settings.sync_interval_minutes,
            default_workflow_id: settings.default_workflow_id.clone(),
            auto_start_label: settings.auto_start_label.clone(),
            repo: settings.repo.clone(),
            team: None,
            team_id: None,
            default_issue_create_labels: settings.default_issue_create_labels.clone(),
            default_create_labels: Vec::new(),
            site_url: None,
            project_key: None,
            sync_jql: None,
            issue_type: None,
            create_fields: BTreeMap::new(),
        }
    }

    pub fn normalized(mut self) -> Result<Self> {
        if self.sync_interval_minutes == 0 {
            self.sync_interval_minutes = DEFAULT_SYNC_INTERVAL_MINUTES;
        }
        self.default_workflow_id = self.default_workflow_id.trim().to_owned();
        if self.default_workflow_id.is_empty() {
            self.default_workflow_id = DEFAULT_WORKFLOW_ID.to_owned();
        }
        self.auto_start_label = normalized_optional_value(self.auto_start_label.as_deref());
        self.team = normalized_optional_value(self.team.as_deref());
        self.team_id = normalized_optional_value(self.team_id.as_deref());
        self.site_url = match normalized_optional_value(self.site_url.as_deref()) {
            Some(site_url) => Some(normalize_jira_site_url(&site_url)?),
            None => None,
        };
        self.project_key = normalized_optional_value(self.project_key.as_deref());
        self.sync_jql = normalized_optional_value(self.sync_jql.as_deref());
        self.issue_type = normalized_optional_value(self.issue_type.as_deref());
        self.default_issue_create_labels =
            normalize_case_insensitive_values(self.default_issue_create_labels);
        self.default_create_labels = normalize_case_insensitive_values(self.default_create_labels);
        if self.provider == TrackerProvider::Jira && self.enabled {
            let project_key = self.project_key.as_deref().ok_or_else(|| {
                anyhow!("Jira tracker connector requires project_key when enabled")
            })?;
            if self.site_url.is_none() {
                bail!("Jira tracker connector requires site_url when enabled");
            }
            if self.sync_jql.is_none() {
                self.sync_jql = Some(default_jira_sync_jql(project_key));
            }
            if self.issue_type.is_none() {
                self.issue_type = Some(default_jira_issue_type());
            }
        }
        Ok(self)
    }

    pub fn create_labels(&self) -> Vec<String> {
        if self.default_create_labels.is_empty() {
            self.default_issue_create_labels.clone()
        } else {
            self.default_create_labels.clone()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodeHostConnectorConfig {
    #[serde(default)]
    pub enabled: bool,
    pub provider: CodeHostProvider,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_strict_optional_github_repo"
    )]
    pub repo: Option<GitHubRepo>,
    #[serde(default)]
    pub pr_mode: GitHubPrMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_branch: Option<String>,
}

impl CodeHostConnectorConfig {
    pub fn from_github_settings(settings: &GitHubSettings) -> Self {
        Self {
            enabled: settings.enabled,
            provider: CodeHostProvider::GitHub,
            repo: settings.repo.clone(),
            pr_mode: settings.pr_mode,
            base_branch: settings.pr_base_branch.clone(),
        }
    }

    pub fn normalized(mut self) -> Self {
        self.base_branch = normalized_optional_value(self.base_branch.as_deref());
        self
    }

    pub fn repo_or_infer(&self, base: &Utf8Path) -> Result<GitHubRepo> {
        if let Some(repo) = &self.repo {
            return Ok(repo.clone());
        }
        infer_repo_from_origin(base)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectorConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_tracker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_code_host: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub trackers: BTreeMap<String, TrackerConnectorConfig>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub code_hosts: BTreeMap<String, CodeHostConnectorConfig>,
}

impl ConnectorConfig {
    pub fn normalized(mut self) -> Result<Self> {
        self.trackers = normalize_connector_configs(
            "trackers",
            self.trackers,
            TrackerConnectorConfig::normalized,
        )?;
        self.code_hosts = normalize_connector_configs("code_hosts", self.code_hosts, |config| {
            Ok(config.normalized())
        })?;
        self.default_tracker = normalize_default_connector(
            "default_tracker",
            self.default_tracker,
            &self.trackers,
            |config| config.enabled,
        )?;
        self.default_code_host = normalize_default_connector(
            "default_code_host",
            self.default_code_host,
            &self.code_hosts,
            |config| config.enabled,
        )?;
        Ok(self)
    }

    pub fn default_tracker_config(&self) -> Option<ResolvedTrackerConnector> {
        let (id, config) = default_connector_config(&self.default_tracker, &self.trackers)?;
        Some(ResolvedTrackerConnector { id, config })
    }

    pub fn default_code_host_config(&self) -> Option<ResolvedCodeHostConnector> {
        let (id, config) = default_connector_config(&self.default_code_host, &self.code_hosts)?;
        Some(ResolvedCodeHostConnector { id, config })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedTrackerConnector {
    pub id: String,
    pub config: TrackerConnectorConfig,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedCodeHostConnector {
    pub id: String,
    pub config: CodeHostConnectorConfig,
}

#[derive(Debug, Default, Deserialize)]
struct RawTuiConfig {
    #[serde(default)]
    connectors: Option<ConnectorConfig>,
}

pub fn load_connector_config(base: &Utf8Path) -> Result<ConnectorConfig> {
    let path = forgra_root(base).join(TUI_CONFIG_FILE);
    let raw = match fs::read_to_string(&path) {
        Ok(text) => {
            crate::tui::config::validate_tui_config(&text)
                .map_err(|error| anyhow!("parsing {path}: {error:#}"))?;
            serde_json::from_str::<RawTuiConfig>(&text)
                .with_context(|| format!("parsing {path}"))?
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => RawTuiConfig::default(),
        Err(error) => return Err(error).with_context(|| format!("reading {path}")),
    };
    raw.connectors.unwrap_or_default().normalized()
}

pub fn save_connector_config(base: &Utf8Path, config: &ConnectorConfig) -> Result<()> {
    config
        .clone()
        .normalized()
        .context("validating connector configuration")?;
    let path = forgra_root(base).join(TUI_CONFIG_FILE);
    let mut root = match fs::read_to_string(&path) {
        Ok(text) => {
            crate::tui::config::validate_tui_config(&text)
                .map_err(|error| anyhow!("parsing existing TUI config at {path}: {error:#}"))?;
            serde_json::from_str::<Value>(&text)
                .with_context(|| format!("parsing existing TUI config at {path}"))?
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(error) => return Err(error).with_context(|| format!("reading {path}")),
    };
    root.as_object_mut()
        .expect("validated TUI config is an object")
        .insert("connectors".to_owned(), serde_json::to_value(config)?);
    crate::tui::config::validate_tui_config(&serde_json::to_string(&root)?)?;
    write_json(path, &root)
}

fn deserialize_strict_optional_github_repo<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<GitHubRepo>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let Some(value) = Option::<Value>::deserialize(deserializer)? else {
        return Ok(None);
    };
    if let Some(object) = value.as_object()
        && object
            .keys()
            .any(|key| !matches!(key.as_str(), "owner" | "name"))
    {
        return Err(serde::de::Error::custom(
            "GitHub repo object contains an unknown field",
        ));
    }
    serde_json::from_value(value)
        .map(Some)
        .map_err(serde::de::Error::custom)
}

pub fn default_code_host(base: &Utf8Path) -> Result<Option<ResolvedCodeHostConnector>> {
    Ok(load_connector_config(base)?.default_code_host_config())
}

pub fn default_code_host_pr_mode(base: &Utf8Path) -> Result<Option<GitHubPrMode>> {
    Ok(default_code_host(base)?.map(|code_host| code_host.config.pr_mode))
}

pub(super) fn normalize_connector_id(id: &str) -> Option<String> {
    let trimmed = id.trim();
    if is_safe_connector_id_segment(trimmed) {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

fn normalize_connector_configs<T, F>(
    field: &str,
    configs: BTreeMap<String, T>,
    mut normalize_config: F,
) -> Result<BTreeMap<String, T>>
where
    F: FnMut(T) -> Result<T>,
{
    let mut normalized = BTreeMap::new();
    let mut raw_ids = BTreeMap::new();
    for (raw_id, config) in configs {
        let id = normalize_connector_id(&raw_id)
            .ok_or_else(|| anyhow!("invalid connector id '{raw_id}' in connectors.{field}"))?;
        if let Some(previous_raw_id) = raw_ids.insert(id.clone(), raw_id.clone()) {
            bail!(
                "connector ids '{previous_raw_id}' and '{raw_id}' in connectors.{field} both normalize to '{id}'"
            );
        }
        normalized.insert(id, normalize_config(config)?);
    }
    Ok(normalized)
}

fn normalize_default_connector<T, F>(
    field: &str,
    default: Option<String>,
    configs: &BTreeMap<String, T>,
    is_enabled: F,
) -> Result<Option<String>>
where
    F: Fn(&T) -> bool,
{
    if let Some(raw_id) = default {
        if raw_id.trim().is_empty() {
            return Ok(first_enabled_connector(configs, is_enabled));
        }
        return normalize_connector_id(&raw_id)
            .map(Some)
            .ok_or_else(|| anyhow!("invalid connector id '{raw_id}' in connectors.{field}"));
    }
    Ok(first_enabled_connector(configs, is_enabled))
}

fn first_enabled_connector<T, F>(configs: &BTreeMap<String, T>, is_enabled: F) -> Option<String>
where
    F: Fn(&T) -> bool,
{
    configs
        .iter()
        .find_map(|(id, config)| is_enabled(config).then(|| id.clone()))
}

fn default_connector_config<T: Clone>(
    default: &Option<String>,
    configs: &BTreeMap<String, T>,
) -> Option<(String, T)> {
    let id = default.as_ref()?;
    let config = configs.get(id)?;
    Some((id.clone(), config.clone()))
}

fn is_safe_connector_id_segment(id: &str) -> bool {
    !id.is_empty()
        && !id.contains("..")
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

fn normalized_optional_value(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn normalize_case_insensitive_values(values: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut normalized = Vec::new();
    for value in values {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            continue;
        }
        if seen.insert(trimmed.to_ascii_lowercase()) {
            normalized.push(trimmed.to_owned());
        }
    }
    normalized
}
