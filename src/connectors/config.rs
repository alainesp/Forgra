use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, anyhow, bail};
use camino::Utf8Path;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::github::{GitHubPrMode, GitHubRepo, GitHubSettings, infer_repo_from_origin};
use crate::runtime_config::tui_document::{
    self, CodeHostConnectorConfigWire, CodeHostProviderWire, ConnectorConfigWire, GitHubPrModeWire,
    GitHubRepoWire, TrackerConnectorConfigWire, TrackerProviderWire,
};

use super::jira::{default_jira_issue_type, default_jira_sync_jql, normalize_jira_site_url};

const DEFAULT_SYNC_INTERVAL_MINUTES: u64 = 15;
#[cfg(test)]
pub(super) use tui_document::TUI_CONFIG_FILE;
pub(super) const DEFAULT_WORKFLOW_ID: &str = "plan_implement_review";
pub const DEFAULT_GITHUB_CONNECTOR_ID: &str = "github";

fn default_sync_interval_minutes() -> u64 {
    DEFAULT_SYNC_INTERVAL_MINUTES
}

fn default_workflow_id() -> String {
    DEFAULT_WORKFLOW_ID.to_owned()
}

pub(crate) fn default_claim_on_start() -> bool {
    true
}

fn is_default_claim_on_start(value: &bool) -> bool {
    *value
}

pub(crate) fn default_create_for_local_tasks() -> bool {
    true
}

fn is_default_create_for_local_tasks(value: &bool) -> bool {
    *value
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
        default = "default_claim_on_start",
        skip_serializing_if = "is_default_claim_on_start"
    )]
    pub claim_on_start: bool,
    #[serde(
        default = "default_create_for_local_tasks",
        skip_serializing_if = "is_default_create_for_local_tasks"
    )]
    pub create_for_local_tasks: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub backlog_statuses: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_progress_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backlog_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_progress_label: Option<String>,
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
            claim_on_start: settings.claim_on_start,
            create_for_local_tasks: settings.create_for_local_tasks,
            backlog_statuses: Vec::new(),
            in_progress_status: None,
            backlog_label: settings.backlog_label.clone(),
            in_progress_label: settings.in_progress_label.clone(),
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
        self.backlog_statuses = normalize_case_insensitive_values(self.backlog_statuses);
        self.in_progress_status = normalized_optional_value(self.in_progress_status.as_deref());
        self.backlog_label = normalized_optional_value(self.backlog_label.as_deref());
        self.in_progress_label = normalized_optional_value(self.in_progress_label.as_deref());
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
        if self.provider == TrackerProvider::Jira {
            tui_document::validate_enabled_jira_fields(
                self.enabled,
                self.site_url.as_deref(),
                self.project_key.as_deref(),
            )?;
        }
        if self.provider == TrackerProvider::Jira && self.enabled {
            let project_key = self
                .project_key
                .as_deref()
                .expect("validated enabled Jira connector has a project key");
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

    pub fn auto_create_tracker_config(&self) -> Option<ResolvedTrackerConnector> {
        self.default_tracker_config()
            .filter(|tracker| tracker.config.enabled && tracker.config.create_for_local_tasks)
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

pub fn load_connector_config(base: &Utf8Path) -> Result<ConnectorConfig> {
    ConnectorConfig::from(tui_document::read_connectors(base)?).normalized()
}

pub fn save_connector_config(base: &Utf8Path, config: &ConnectorConfig) -> Result<()> {
    config
        .clone()
        .normalized()
        .context("validating connector configuration")?;
    tui_document::update_connectors(base, &ConnectorConfigWire::from(config.clone()))
}

impl From<TrackerProviderWire> for TrackerProvider {
    fn from(provider: TrackerProviderWire) -> Self {
        match provider {
            TrackerProviderWire::GitHub => Self::GitHub,
            TrackerProviderWire::Linear => Self::Linear,
            TrackerProviderWire::Jira => Self::Jira,
        }
    }
}

impl From<TrackerProvider> for TrackerProviderWire {
    fn from(provider: TrackerProvider) -> Self {
        match provider {
            TrackerProvider::GitHub => Self::GitHub,
            TrackerProvider::Linear => Self::Linear,
            TrackerProvider::Jira => Self::Jira,
        }
    }
}

impl From<CodeHostProviderWire> for CodeHostProvider {
    fn from(provider: CodeHostProviderWire) -> Self {
        match provider {
            CodeHostProviderWire::GitHub => Self::GitHub,
        }
    }
}

impl From<CodeHostProvider> for CodeHostProviderWire {
    fn from(provider: CodeHostProvider) -> Self {
        match provider {
            CodeHostProvider::GitHub => Self::GitHub,
        }
    }
}

impl From<GitHubPrModeWire> for GitHubPrMode {
    fn from(mode: GitHubPrModeWire) -> Self {
        match mode {
            GitHubPrModeWire::DirectApply => Self::DirectApply,
            GitHubPrModeWire::PullRequest => Self::PullRequest,
        }
    }
}

impl From<GitHubPrMode> for GitHubPrModeWire {
    fn from(mode: GitHubPrMode) -> Self {
        match mode {
            GitHubPrMode::DirectApply => Self::DirectApply,
            GitHubPrMode::PullRequest => Self::PullRequest,
        }
    }
}

impl From<GitHubRepoWire> for GitHubRepo {
    fn from(repo: GitHubRepoWire) -> Self {
        Self {
            owner: repo.owner,
            name: repo.name,
        }
    }
}

impl From<GitHubRepo> for GitHubRepoWire {
    fn from(repo: GitHubRepo) -> Self {
        Self {
            owner: repo.owner,
            name: repo.name,
        }
    }
}

impl From<TrackerConnectorConfigWire> for TrackerConnectorConfig {
    fn from(config: TrackerConnectorConfigWire) -> Self {
        Self {
            enabled: config.enabled,
            provider: config.provider.into(),
            sync_interval_minutes: config.sync_interval_minutes,
            default_workflow_id: config.default_workflow_id,
            auto_start_label: config.auto_start_label,
            claim_on_start: config.claim_on_start,
            create_for_local_tasks: config.create_for_local_tasks,
            backlog_statuses: config.backlog_statuses,
            in_progress_status: config.in_progress_status,
            backlog_label: config.backlog_label,
            in_progress_label: config.in_progress_label,
            repo: config.repo.map(Into::into),
            team: config.team,
            team_id: config.team_id,
            default_issue_create_labels: config.default_issue_create_labels,
            default_create_labels: config.default_create_labels,
            site_url: config.site_url,
            project_key: config.project_key,
            sync_jql: config.sync_jql,
            issue_type: config.issue_type,
            create_fields: config.create_fields,
        }
    }
}

impl From<TrackerConnectorConfig> for TrackerConnectorConfigWire {
    fn from(config: TrackerConnectorConfig) -> Self {
        Self {
            enabled: config.enabled,
            provider: config.provider.into(),
            sync_interval_minutes: config.sync_interval_minutes,
            default_workflow_id: config.default_workflow_id,
            auto_start_label: config.auto_start_label,
            claim_on_start: config.claim_on_start,
            create_for_local_tasks: config.create_for_local_tasks,
            backlog_statuses: config.backlog_statuses,
            in_progress_status: config.in_progress_status,
            backlog_label: config.backlog_label,
            in_progress_label: config.in_progress_label,
            repo: config.repo.map(Into::into),
            team: config.team,
            team_id: config.team_id,
            default_issue_create_labels: config.default_issue_create_labels,
            default_create_labels: config.default_create_labels,
            site_url: config.site_url,
            project_key: config.project_key,
            sync_jql: config.sync_jql,
            issue_type: config.issue_type,
            create_fields: config.create_fields,
        }
    }
}

impl From<CodeHostConnectorConfigWire> for CodeHostConnectorConfig {
    fn from(config: CodeHostConnectorConfigWire) -> Self {
        Self {
            enabled: config.enabled,
            provider: config.provider.into(),
            repo: config.repo.map(Into::into),
            pr_mode: config.pr_mode.into(),
            base_branch: config.base_branch,
        }
    }
}

impl From<CodeHostConnectorConfig> for CodeHostConnectorConfigWire {
    fn from(config: CodeHostConnectorConfig) -> Self {
        Self {
            enabled: config.enabled,
            provider: config.provider.into(),
            repo: config.repo.map(Into::into),
            pr_mode: config.pr_mode.into(),
            base_branch: config.base_branch,
        }
    }
}

impl From<ConnectorConfigWire> for ConnectorConfig {
    fn from(config: ConnectorConfigWire) -> Self {
        Self {
            default_tracker: config.default_tracker,
            default_code_host: config.default_code_host,
            trackers: config
                .trackers
                .into_iter()
                .map(|(id, config)| (id, config.into()))
                .collect(),
            code_hosts: config
                .code_hosts
                .into_iter()
                .map(|(id, config)| (id, config.into()))
                .collect(),
        }
    }
}

impl From<ConnectorConfig> for ConnectorConfigWire {
    fn from(config: ConnectorConfig) -> Self {
        Self {
            default_tracker: config.default_tracker,
            default_code_host: config.default_code_host,
            trackers: config
                .trackers
                .into_iter()
                .map(|(id, config)| (id, config.into()))
                .collect(),
            code_hosts: config
                .code_hosts
                .into_iter()
                .map(|(id, config)| (id, config.into()))
                .collect(),
        }
    }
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
    tui_document::normalize_connector_id(id)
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
