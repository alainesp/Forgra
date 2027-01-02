use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;

use anyhow::{Context, Result, anyhow, bail};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value, json};
use url::Url;

use crate::artifacts::{TaskDeliveryOptions, forgra_root, write_json};
use crate::harness_adapters::{ApprovalPolicy, CodexServiceTierOverride};
use crate::json_object::JsonObject;
use crate::labels::{normalize_label, sanitize_label_description};
use crate::skills::validate_skill_name;
use crate::task_options::StepSkillOverride;
use crate::workflows::types::{HarnessKind, StepAutomationMode};

pub(crate) const TUI_CONFIG_FILE: &str = "tui.json";
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ModelImages {
    #[default]
    Auto,
    Blocks,
    Labels,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DashboardTasksMode {
    #[default]
    Compact,
    ExpandedProgress,
}

impl DashboardTasksMode {
    pub(crate) const ALL: [Self; 2] = [Self::Compact, Self::ExpandedProgress];

    pub(crate) fn display_label(self) -> &'static str {
        match self {
            Self::Compact => "Compact",
            Self::ExpandedProgress => "Expanded progress",
        }
    }

    pub(crate) fn hint(self) -> &'static str {
        match self {
            Self::Compact => "Open Agent Progress on click.",
            Self::ExpandedProgress => "Show checklist and subagents inline.",
        }
    }
}

const DEFAULT_MAX_AUTO_OPEN_PANES: usize = 6;
const MIN_MAX_AUTO_OPEN_PANES: usize = 1;
const MAX_MAX_AUTO_OPEN_PANES: usize = 12;
const MIN_MAX_ACTIVE_TASKS: usize = 1;
const MIN_DASHBOARD_MAX_AGE_HOURS: usize = 0;
const MAX_DASHBOARD_MAX_AGE_HOURS: usize = 168;
const DEFAULT_SYNC_INTERVAL_MINUTES: u64 = 15;
const DEFAULT_WORKFLOW_ID: &str = "plan_implement_review";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidatedTuiDocument {
    pub(crate) footer: Option<ValidatedFooterConfig>,
    pub(crate) model_images: ModelImages,
    pub(crate) icons: Option<IconModeId>,
    pub(crate) theme: Option<ThemeId>,
    pub(crate) colors: BTreeMap<ColorToken, ColorValue>,
    pub(crate) composer: Option<ValidatedComposerConfig>,
    pub(crate) max_auto_open_panes: usize,
    pub(crate) max_active_tasks: Option<usize>,
    pub(crate) dashboard_max_age_hours: Option<usize>,
    pub(crate) dashboard_tasks: Option<DashboardTasksMode>,
    pub(crate) git: GitConfig,
    pub(crate) labels: Option<Vec<ValidatedLabelDefinition>>,
    pub(crate) connectors: ConnectorConfigWire,
    pub(crate) workflow_overrides: ValidatedWorkflowOverrides,
    pub(crate) workflow_git_delivery: BTreeMap<String, TaskDeliveryOptions>,
    pub(crate) chat_default_mode_approval: ApprovalPolicy,
    pub(crate) onboarding: ValidatedOnboardingConfig,
    // True when the source document had no saved Replan automation choice.
    // The validated overrides already carry the resolved choice; this
    // nonserialized flag distinguishes an inherited value from an explicit one.
    pub(crate) replan_automation_needs_migration: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidatedFooterConfig {
    pub(crate) fields: Option<Vec<FooterFieldId>>,
    pub(crate) right_fields: Option<Vec<FooterFieldId>>,
    pub(crate) model_label: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FooterFieldId {
    Workspace,
    WorkspacePath,
    GitBranch,
    GitStatus,
    DoctorStatus,
    Worktrees,
    HarnessLimits,
    View,
    Workflow,
    TaskStatus,
    Harness,
    Model,
    Message,
}

impl FooterFieldId {
    fn parse(value: &str) -> Result<Self> {
        match value {
            "workspace" => Ok(Self::Workspace),
            "workspace_path" => Ok(Self::WorkspacePath),
            "git_branch" => Ok(Self::GitBranch),
            "git_status" => Ok(Self::GitStatus),
            "doctor_status" => Ok(Self::DoctorStatus),
            "worktrees" => Ok(Self::Worktrees),
            "harness_limits" => Ok(Self::HarnessLimits),
            "view" => Ok(Self::View),
            "workflow" => Ok(Self::Workflow),
            "task_status" | "run_status" => Ok(Self::TaskStatus),
            "harness" => Ok(Self::Harness),
            "model" => Ok(Self::Model),
            "message" => Ok(Self::Message),
            _ => bail!("unknown footer field '{value}'"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IconModeId {
    Nerd,
    Unicode,
    Ascii,
}

impl IconModeId {
    fn parse(value: &str) -> Result<Self> {
        match value {
            "nerd" => Ok(Self::Nerd),
            "unicode" => Ok(Self::Unicode),
            "ascii" => Ok(Self::Ascii),
            _ => bail!("unknown icon mode '{value}'"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ThemeId {
    Default,
    Dark,
    Light,
    HighContrast,
}

impl ThemeId {
    pub(crate) const ALL: [Self; 4] = [Self::Default, Self::Dark, Self::Light, Self::HighContrast];

    pub(crate) fn from_id(value: &str) -> Option<Self> {
        match value {
            "default" => Some(Self::Default),
            "dark" => Some(Self::Dark),
            "light" => Some(Self::Light),
            "high-contrast" => Some(Self::HighContrast),
            _ => None,
        }
    }

    fn parse(value: &str) -> Result<Self> {
        Self::from_id(value).ok_or_else(|| anyhow!("unknown theme '{value}'"))
    }

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Dark => "dark",
            Self::Light => "light",
            Self::HighContrast => "high-contrast",
        }
    }

    pub(crate) fn display_label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Dark => "Dark",
            Self::Light => "Light",
            Self::HighContrast => "High Contrast",
        }
    }

    pub(crate) fn hint(self) -> &'static str {
        match self {
            Self::Default => "Follows terminal background.",
            Self::Dark => "Dark canvas and subdued surfaces.",
            Self::Light => "Light canvas and syntax palette.",
            Self::HighContrast => "High-contrast colors on black.",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ColorToken {
    Background,
    Text,
    Muted,
    Border,
    Separator,
    Accent,
    ComposerBg,
    ComposerHint,
    FooterBg,
    SelectionFg,
    SelectionBg,
    Success,
    Warning,
    Error,
    Renamed,
    Skipped,
    DiffAddBg,
    DiffModifyBg,
    DiffDeleteBg,
}

impl ColorToken {
    fn parse(value: &str) -> Result<Self> {
        match value {
            "background" => Ok(Self::Background),
            "text" => Ok(Self::Text),
            "muted" => Ok(Self::Muted),
            "border" => Ok(Self::Border),
            "separator" => Ok(Self::Separator),
            "accent" => Ok(Self::Accent),
            "composer_bg" => Ok(Self::ComposerBg),
            "composer_hint" => Ok(Self::ComposerHint),
            "footer_bg" => Ok(Self::FooterBg),
            "selection_fg" => Ok(Self::SelectionFg),
            "selection_bg" => Ok(Self::SelectionBg),
            "success" => Ok(Self::Success),
            "warning" => Ok(Self::Warning),
            "error" => Ok(Self::Error),
            "renamed" => Ok(Self::Renamed),
            "skipped" => Ok(Self::Skipped),
            "diff_add_bg" => Ok(Self::DiffAddBg),
            "diff_modify_bg" => Ok(Self::DiffModifyBg),
            "diff_delete_bg" => Ok(Self::DiffDeleteBg),
            _ => bail!("unknown color token '{value}'"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ColorValue {
    Reset,
    Black,
    Red,
    Green,
    Yellow,
    Blue,
    Magenta,
    Cyan,
    Gray,
    DarkGray,
    LightRed,
    LightGreen,
    LightYellow,
    LightBlue,
    LightMagenta,
    LightCyan,
    White,
    Rgb(u8, u8, u8),
}

impl ColorValue {
    pub(crate) fn parse(value: &str) -> Result<Self> {
        let trimmed = value.trim();
        if let Some(hex) = trimmed.strip_prefix('#') {
            if hex.len() != 6 || !hex.is_ascii() {
                bail!("hex colors must use #RRGGBB");
            }
            return Ok(Self::Rgb(
                u8::from_str_radix(&hex[0..2], 16)?,
                u8::from_str_radix(&hex[2..4], 16)?,
                u8::from_str_radix(&hex[4..6], 16)?,
            ));
        }
        match trimmed
            .to_ascii_lowercase()
            .replace([' ', '-'], "_")
            .as_str()
        {
            "reset" => Ok(Self::Reset),
            "black" => Ok(Self::Black),
            "red" => Ok(Self::Red),
            "green" => Ok(Self::Green),
            "yellow" => Ok(Self::Yellow),
            "blue" => Ok(Self::Blue),
            "magenta" => Ok(Self::Magenta),
            "cyan" => Ok(Self::Cyan),
            "gray" | "grey" => Ok(Self::Gray),
            "dark_gray" | "dark_grey" => Ok(Self::DarkGray),
            "light_red" => Ok(Self::LightRed),
            "light_green" => Ok(Self::LightGreen),
            "light_yellow" => Ok(Self::LightYellow),
            "light_blue" => Ok(Self::LightBlue),
            "light_magenta" => Ok(Self::LightMagenta),
            "light_cyan" => Ok(Self::LightCyan),
            "white" => Ok(Self::White),
            _ => bail!("unknown color '{value}'"),
        }
    }

    pub(crate) fn config_value(self) -> String {
        match self {
            Self::Reset => "reset".to_owned(),
            Self::Black => "black".to_owned(),
            Self::Red => "red".to_owned(),
            Self::Green => "green".to_owned(),
            Self::Yellow => "yellow".to_owned(),
            Self::Blue => "blue".to_owned(),
            Self::Magenta => "magenta".to_owned(),
            Self::Cyan => "cyan".to_owned(),
            Self::Gray => "gray".to_owned(),
            Self::DarkGray => "dark_gray".to_owned(),
            Self::LightRed => "light_red".to_owned(),
            Self::LightGreen => "light_green".to_owned(),
            Self::LightYellow => "light_yellow".to_owned(),
            Self::LightBlue => "light_blue".to_owned(),
            Self::LightMagenta => "light_magenta".to_owned(),
            Self::LightCyan => "light_cyan".to_owned(),
            Self::White => "white".to_owned(),
            Self::Rgb(red, green, blue) => format!("#{red:02x}{green:02x}{blue:02x}"),
        }
    }

    pub(crate) fn to_github_hex(self) -> Option<String> {
        let hex = match self {
            Self::Reset => return None,
            Self::Rgb(r, g, b) => return Some(format!("{r:02x}{g:02x}{b:02x}")),
            Self::Black => "000000",
            Self::Red => "d73a4a",
            Self::Green => "2da44e",
            Self::Yellow => "d29922",
            Self::Blue => "0969da",
            Self::Magenta => "8250df",
            Self::Cyan => "1b7c83",
            Self::Gray => "6e7781",
            Self::DarkGray => "57606a",
            Self::LightRed => "ff6b6b",
            Self::LightGreen => "56d364",
            Self::LightYellow => "e3b341",
            Self::LightBlue => "58a6ff",
            Self::LightMagenta => "bc8cff",
            Self::LightCyan => "39c5cf",
            Self::White => "ffffff",
        };
        Some(hex.to_owned())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComposerModeId {
    Workflow,
    Interactive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum InteractiveHarnessId {
    Codex,
    Antigravity,
    OpenCode,
    Muse,
    Claude,
    Copilot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InteractivePresetId {
    Default,
    Plan,
    Review,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidatedComposerConfig {
    pub(crate) mode: ComposerModeId,
    pub(crate) workflow: String,
    pub(crate) interactive_harness: InteractiveHarnessId,
    pub(crate) interactive_preset: InteractivePresetId,
    pub(crate) targets: BTreeMap<InteractiveHarnessId, ValidatedComposerTargetConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidatedComposerTargetConfig {
    pub(crate) model: Option<String>,
    pub(crate) effort: Option<String>,
    pub(crate) codex_service_tier: Option<CodexServiceTierOverride>,
    pub(crate) model_presets: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidatedLabelDefinition {
    pub(crate) name: String,
    pub(crate) color: ColorValue,
    pub(crate) remote_name: Option<String>,
    pub(crate) description: Option<String>,
}

pub(crate) const DEFAULT_LABEL_DEFINITIONS: [(&str, ColorValue); 8] = [
    ("bug", ColorValue::Red),
    ("feature", ColorValue::Green),
    ("refactor", ColorValue::Blue),
    ("docs", ColorValue::Cyan),
    ("tests", ColorValue::Yellow),
    ("chore", ColorValue::Gray),
    ("research", ColorValue::Magenta),
    ("review", ColorValue::LightYellow),
];

pub(crate) fn effective_label_definitions(
    doc: Option<&ValidatedTuiDocument>,
) -> Vec<ValidatedLabelDefinition> {
    match doc.and_then(|doc| doc.labels.as_deref()) {
        Some(labels) => labels.to_vec(),
        None => DEFAULT_LABEL_DEFINITIONS
            .iter()
            .map(|(name, color)| ValidatedLabelDefinition {
                name: (*name).to_owned(),
                color: *color,
                remote_name: None,
                description: None,
            })
            .collect(),
    }
}

pub(crate) fn label_definitions_to_json(labels: &[ValidatedLabelDefinition]) -> Value {
    Value::Array(
        labels
            .iter()
            .map(|definition| {
                let mut object = Map::new();
                object.insert("name".to_owned(), Value::String(definition.name.clone()));
                object.insert(
                    "color".to_owned(),
                    Value::String(definition.color.config_value()),
                );
                if let Some(remote_name) = definition
                    .remote_name
                    .as_deref()
                    .filter(|remote| !remote.is_empty() && *remote != definition.name)
                {
                    object.insert(
                        "remote_name".to_owned(),
                        Value::String(remote_name.to_owned()),
                    );
                }
                if let Some(description) = definition
                    .description
                    .as_deref()
                    .filter(|desc| !desc.is_empty())
                {
                    object.insert(
                        "description".to_owned(),
                        Value::String(description.to_owned()),
                    );
                }
                Value::Object(object)
            })
            .collect(),
    )
}

pub(crate) type ValidatedWorkflowOverrides =
    BTreeMap<String, BTreeMap<String, ValidatedWorkflowNodeOverride>>;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ValidatedWorkflowNodeOverride {
    pub(crate) role_selection: Option<crate::task_options::RoleSelection>,
    pub(crate) follow_opencode_role: bool,
    pub(crate) remembered_opencode: Option<crate::harness_config::OpenCodeSelection>,
    pub(crate) harness: Option<HarnessKind>,
    pub(crate) model: Option<String>,
    pub(crate) effort: Option<String>,
    pub(crate) codex_service_tier: Option<CodexServiceTierOverride>,
    pub(crate) approval_policy: Option<ApprovalPolicy>,
    pub(crate) skill: Option<StepSkillOverride>,
    pub(crate) commands: Option<Vec<Vec<String>>>,
    pub(crate) automation: Option<StepAutomationMode>,
}

impl ValidatedWorkflowNodeOverride {
    fn is_empty(&self) -> bool {
        !self.follow_opencode_role
            && self.remembered_opencode.is_none()
            && self.role_selection.is_none()
            && self.harness.is_none()
            && self.model.is_none()
            && self.effort.is_none()
            && self.codex_service_tier.is_none()
            && self.approval_policy.is_none()
            && self.skill.is_none()
            && self.commands.is_none()
            && self.automation.is_none()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ValidatedOnboardingConfig {
    pub(crate) model_preset: crate::harness_config::ModelPreset,
    pub(crate) project_tests_pending: bool,
    pub(crate) completed_version: Option<u32>,
    pub(crate) completed_at: Option<String>,
    pub(crate) skipped: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TrackerProviderWire {
    #[serde(rename = "github")]
    GitHub,
    Linear,
    Jira,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CodeHostProviderWire {
    #[serde(rename = "github")]
    GitHub,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum GitHubPrModeWire {
    #[default]
    DirectApply,
    PullRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct GitHubRepoWire {
    pub(crate) owner: String,
    pub(crate) name: String,
}

impl GitHubRepoWire {
    fn parse(input: &str) -> Result<Self> {
        let parts = input.trim().split('/').collect::<Vec<_>>();
        if parts.len() != 2 || parts.iter().any(|part| part.trim().is_empty()) {
            bail!("GitHub repo must use owner/name");
        }
        Ok(Self {
            owner: parts[0].trim().to_owned(),
            name: parts[1].trim().trim_end_matches(".git").to_owned(),
        })
    }
}

impl<'de> Deserialize<'de> for GitHubRepoWire {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        if let Some(slug) = value.as_str() {
            return Self::parse(slug).map_err(serde::de::Error::custom);
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct RawRepo {
            owner: String,
            name: String,
        }
        let raw = RawRepo::deserialize(value).map_err(serde::de::Error::custom)?;
        Self::parse(&format!("{}/{}", raw.owner, raw.name)).map_err(serde::de::Error::custom)
    }
}

fn default_claim_on_start() -> bool {
    true
}

fn is_default_claim_on_start(value: &bool) -> bool {
    *value
}

fn default_create_for_local_tasks() -> bool {
    true
}

fn is_default_create_for_local_tasks(value: &bool) -> bool {
    *value
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TrackerConnectorConfigWire {
    #[serde(default)]
    pub(crate) enabled: bool,
    pub(crate) provider: TrackerProviderWire,
    #[serde(default = "default_sync_interval_minutes")]
    pub(crate) sync_interval_minutes: u64,
    #[serde(default = "default_workflow_id")]
    pub(crate) default_workflow_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) auto_start_label: Option<String>,
    #[serde(
        default = "default_claim_on_start",
        skip_serializing_if = "is_default_claim_on_start"
    )]
    pub(crate) claim_on_start: bool,
    #[serde(
        default = "default_create_for_local_tasks",
        skip_serializing_if = "is_default_create_for_local_tasks"
    )]
    pub(crate) create_for_local_tasks: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) backlog_statuses: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) in_progress_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) backlog_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) in_progress_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) repo: Option<GitHubRepoWire>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) team: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) team_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) default_issue_create_labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) default_create_labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) site_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) project_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sync_jql: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) issue_type: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) create_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CodeHostConnectorConfigWire {
    #[serde(default)]
    pub(crate) enabled: bool,
    pub(crate) provider: CodeHostProviderWire,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) repo: Option<GitHubRepoWire>,
    #[serde(default)]
    pub(crate) pr_mode: GitHubPrModeWire,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) base_branch: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ConnectorConfigWire {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) default_tracker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) default_code_host: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) trackers: BTreeMap<String, TrackerConnectorConfigWire>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) code_hosts: BTreeMap<String, CodeHostConnectorConfigWire>,
}

fn default_sync_interval_minutes() -> u64 {
    DEFAULT_SYNC_INTERVAL_MINUTES
}

fn default_workflow_id() -> String {
    DEFAULT_WORKFLOW_ID.to_owned()
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTuiConfig {
    footer: Option<RawFooterConfig>,
    #[serde(default)]
    model_images: ModelImages,
    icons: Option<String>,
    theme: Option<String>,
    colors: Option<BTreeMap<String, String>>,
    composer: Option<RawComposerConfig>,
    panes: Option<RawPaneConfig>,
    tasks: Option<RawTaskConfig>,
    #[serde(default)]
    git: GitConfig,
    labels: Option<Vec<RawLabelDefinition>>,
    connectors: Option<ConnectorConfigWire>,
    workflow_overrides: Option<BTreeMap<String, BTreeMap<String, RawWorkflowNodeOverride>>>,
    workflow_git_delivery: Option<BTreeMap<String, RawTaskDeliveryOptions>>,
    chats: Option<ChatsConfig>,
    onboarding: Option<RawOnboardingConfig>,
}

// Require a named-field object like GitConfig: derived structs would
// otherwise also accept positional arrays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(from = "Option<JsonObject<RawChatsConfig>>")]
struct ChatsConfig {
    default_mode_approval: Option<ApprovalPolicy>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawChatsConfig {
    #[serde(default)]
    default_mode_approval: Option<ApprovalPolicy>,
}

impl From<Option<JsonObject<RawChatsConfig>>> for ChatsConfig {
    fn from(chats: Option<JsonObject<RawChatsConfig>>) -> Self {
        Self {
            default_mode_approval: chats.and_then(|chats| chats.0.default_mode_approval),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFooterConfig {
    fields: Option<Vec<String>>,
    right_fields: Option<Vec<String>>,
    model_label: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawComposerConfig {
    mode: Option<String>,
    workflow: Option<String>,
    interactive_harness: Option<String>,
    interactive_preset: Option<String>,
    targets: Option<BTreeMap<String, RawComposerTargetConfig>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawComposerTargetConfig {
    model: Option<String>,
    effort: Option<String>,
    codex_service_tier: Option<CodexServiceTierOverride>,
    #[serde(default)]
    model_presets: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWorkflowNodeOverride {
    #[serde(default)]
    follow_opencode_role: bool,
    remembered_opencode: Option<crate::harness_config::OpenCodeSelection>,
    role_selection: Option<crate::task_options::RoleSelection>,
    harness: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    codex_service_tier: Option<CodexServiceTierOverride>,
    approval_policy: Option<ApprovalPolicy>,
    #[serde(default, deserialize_with = "deserialize_raw_skill_override")]
    skill: RawSkillOverride,
    commands: Option<Vec<Vec<String>>>,
    automation: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum RawSkillOverride {
    #[default]
    Inherit,
    None,
    Skill(String),
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPaneConfig {
    max_auto_open: Option<usize>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTaskConfig {
    max_active: Option<usize>,
    dashboard_max_age_hours: Option<usize>,
    dashboard_tasks: Option<DashboardTasksMode>,
}

// Only named settings in JSON objects may enable automatic push, including by
// omitting the preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(from = "Option<JsonObject<RawGitPreferences>>")]
pub(crate) struct GitConfig {
    pub(crate) remote_push_after_task_delivery: bool,
    pub(crate) pr_ui_preview: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGitPreferences {
    #[serde(default = "default_push_preference")]
    remote_push_after_task_delivery: Option<bool>,
    #[serde(default = "default_pr_ui_preview")]
    pr_ui_preview: bool,
}

fn default_push_preference() -> Option<bool> {
    Some(GitConfig::default().remote_push_after_task_delivery)
}

pub(crate) fn default_pr_ui_preview() -> bool {
    true
}

impl From<Option<JsonObject<RawGitPreferences>>> for GitConfig {
    fn from(git: Option<JsonObject<RawGitPreferences>>) -> Self {
        // Explicit nulls were accepted as push-off preferences in existing workspaces.
        // `pr_ui_preview` has no legacy-null semantics: an absent/`null` `git`
        // section resolves to the enabled default, while an explicit `null`
        // for the key itself is rejected by serde (bool does not accept null).
        Self {
            pr_ui_preview: git.as_ref().is_none_or(|git| git.0.pr_ui_preview),
            remote_push_after_task_delivery: git
                .and_then(|git| git.0.remote_push_after_task_delivery)
                .unwrap_or(false),
        }
    }
}

impl Default for GitConfig {
    fn default() -> Self {
        Self {
            remote_push_after_task_delivery: true,
            pr_ui_preview: true,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLabelDefinition {
    name: String,
    color: String,
    #[serde(default)]
    remote_name: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOnboardingConfig {
    #[serde(default)]
    model_preset: crate::harness_config::ModelPreset,
    #[serde(default)]
    project_tests_pending: bool,
    completed_version: Option<u32>,
    completed_at: Option<String>,
    skipped: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTaskDeliveryOptions {
    branch_mode: crate::artifacts::TaskDeliveryBranchMode,
    push: bool,
    pull_request: bool,
}

fn deserialize_raw_skill_override<'de, D>(
    deserializer: D,
) -> std::result::Result<RawSkillOverride, D::Error>
where
    D: Deserializer<'de>,
{
    match Value::deserialize(deserializer)? {
        Value::Null => Ok(RawSkillOverride::None),
        Value::String(skill) => Ok(RawSkillOverride::Skill(skill)),
        other => Err(serde::de::Error::custom(format!(
            "skill override must be null or string, got {other}"
        ))),
    }
}

pub(crate) fn parse_and_validate_strict(text: &str) -> Result<ValidatedTuiDocument> {
    validate_raw_document(serde_json::from_str::<JsonObject<_>>(text)?.0)
}

fn validate_raw_document(raw: RawTuiConfig) -> Result<ValidatedTuiDocument> {
    let footer = raw.footer.map(validate_footer).transpose()?;
    let icons = raw.icons.as_deref().map(IconModeId::parse).transpose()?;
    let theme = raw.theme.as_deref().map(ThemeId::parse).transpose()?;
    let mut colors = BTreeMap::new();
    for (token, value) in raw.colors.unwrap_or_default() {
        colors.insert(
            ColorToken::parse(&token)?,
            ColorValue::parse(&value)
                .with_context(|| format!("invalid color value for '{token}'"))?,
        );
    }
    let composer = raw.composer.map(validate_composer).transpose()?;
    let max_auto_open_panes = raw
        .panes
        .and_then(|panes| panes.max_auto_open)
        .unwrap_or(DEFAULT_MAX_AUTO_OPEN_PANES);
    if !(MIN_MAX_AUTO_OPEN_PANES..=MAX_MAX_AUTO_OPEN_PANES).contains(&max_auto_open_panes) {
        bail!(
            "panes.max_auto_open must be between {MIN_MAX_AUTO_OPEN_PANES} and {MAX_MAX_AUTO_OPEN_PANES}"
        );
    }
    let tasks = raw.tasks.unwrap_or_default();
    if let Some(max_active) = tasks.max_active {
        let cpu_limit = crate::runtime_config::available_cpus();
        if !(MIN_MAX_ACTIVE_TASKS..=cpu_limit).contains(&max_active) {
            bail!("tasks.max_active must be between {MIN_MAX_ACTIVE_TASKS} and {cpu_limit}");
        }
    }
    if let Some(max_age) = tasks.dashboard_max_age_hours
        && !(MIN_DASHBOARD_MAX_AGE_HOURS..=MAX_DASHBOARD_MAX_AGE_HOURS).contains(&max_age)
    {
        bail!(
            "tasks.dashboard_max_age_hours must be between {MIN_DASHBOARD_MAX_AGE_HOURS} and {MAX_DASHBOARD_MAX_AGE_HOURS}"
        );
    }
    let labels = raw.labels.map(validate_labels).transpose()?;
    let connectors = raw.connectors.unwrap_or_default();
    validate_connectors(&connectors)?;
    let mut workflow_overrides =
        validate_workflow_overrides(raw.workflow_overrides.unwrap_or_default())?;
    let replan_automation_needs_migration = resolve_replan_automation(&mut workflow_overrides);
    let workflow_git_delivery =
        validate_workflow_git_delivery(raw.workflow_git_delivery.unwrap_or_default())?;
    // Missing chats sections and supported nulls resolve to Full Access;
    // there is no migration from the former Implement approval source.
    let chat_default_mode_approval = raw
        .chats
        .and_then(|chats| chats.default_mode_approval)
        .unwrap_or(ApprovalPolicy::FullAccess);
    let onboarding = raw
        .onboarding
        .map_or_else(ValidatedOnboardingConfig::default, |raw| {
            ValidatedOnboardingConfig {
                project_tests_pending: raw.project_tests_pending,
                completed_version: raw.completed_version,
                completed_at: normalized_optional_value(raw.completed_at.as_deref()),
                model_preset: raw.model_preset,
                skipped: raw.skipped.unwrap_or(false),
            }
        });
    Ok(ValidatedTuiDocument {
        footer,
        icons,
        model_images: raw.model_images,
        theme,
        colors,
        composer,
        max_auto_open_panes,
        max_active_tasks: tasks.max_active,
        dashboard_max_age_hours: tasks.dashboard_max_age_hours,
        dashboard_tasks: tasks.dashboard_tasks,
        git: raw.git,
        labels,
        connectors,
        workflow_overrides,
        workflow_git_delivery,
        chat_default_mode_approval,
        onboarding,
        replan_automation_needs_migration,
    })
}

fn validate_footer(raw: RawFooterConfig) -> Result<ValidatedFooterConfig> {
    Ok(ValidatedFooterConfig {
        fields: raw.fields.map(validate_footer_fields).transpose()?,
        right_fields: raw.right_fields.map(validate_footer_fields).transpose()?,
        model_label: raw.model_label,
    })
}

fn validate_footer_fields(fields: Vec<String>) -> Result<Vec<FooterFieldId>> {
    fields
        .iter()
        .map(|field| FooterFieldId::parse(field))
        .collect()
}

fn validate_composer(raw: RawComposerConfig) -> Result<ValidatedComposerConfig> {
    let mode = match raw.mode.as_deref().unwrap_or("workflow") {
        "workflow" => ComposerModeId::Workflow,
        "interactive" => ComposerModeId::Interactive,
        mode => bail!("unknown composer mode '{mode}'"),
    };
    let interactive_harness = parse_interactive_harness(
        raw.interactive_harness.as_deref().unwrap_or("codex"),
        "composer.interactive_harness",
    )?;
    let interactive_preset = match raw.interactive_preset.as_deref().unwrap_or("default") {
        "default" => InteractivePresetId::Default,
        "plan" => InteractivePresetId::Plan,
        "review" => InteractivePresetId::Review,
        preset => bail!("unknown composer interactive preset '{preset}'"),
    };
    let mut targets = BTreeMap::new();
    for (target, config) in raw.targets.unwrap_or_default() {
        let harness = parse_interactive_harness(&target, &format!("composer.targets.{target}"))?;
        if harness != InteractiveHarnessId::Codex && config.codex_service_tier.is_some() {
            bail!(
                "composer target '{target}' sets codex_service_tier, but codex_service_tier is only valid for codex targets"
            );
        }
        if config
            .model
            .as_deref()
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("default"))
        {
            bail!("composer target '{target}' sets model to the retired 'default' sentinel");
        }
        if harness != InteractiveHarnessId::OpenCode
            && config
                .effort
                .as_deref()
                .is_some_and(|value| value.trim().eq_ignore_ascii_case("default"))
        {
            bail!("composer target '{target}' sets effort to the retired 'default' sentinel");
        }
        targets.insert(
            harness,
            ValidatedComposerTargetConfig {
                model: normalized_optional_value(config.model.as_deref()),
                effort: normalized_optional_value(config.effort.as_deref()),
                codex_service_tier: config.codex_service_tier,
                model_presets: config
                    .model_presets
                    .iter()
                    .filter_map(|preset| normalized_optional_value(Some(preset)))
                    .collect(),
            },
        );
    }
    Ok(ValidatedComposerConfig {
        mode,
        workflow: raw.workflow.unwrap_or_else(default_workflow_id),
        interactive_harness,
        interactive_preset,
        targets,
    })
}

fn parse_interactive_harness(value: &str, label: &str) -> Result<InteractiveHarnessId> {
    match value {
        "codex" => Ok(InteractiveHarnessId::Codex),
        "antigravity" | "agy" => Ok(InteractiveHarnessId::Antigravity),
        "opencode" => Ok(InteractiveHarnessId::OpenCode),
        "copilot" => Ok(InteractiveHarnessId::Copilot),
        "muse" => Ok(InteractiveHarnessId::Muse),
        "claude" => Ok(InteractiveHarnessId::Claude),
        value => bail!("unknown {label} '{value}'"),
    }
}

fn validate_labels(raw: Vec<RawLabelDefinition>) -> Result<Vec<ValidatedLabelDefinition>> {
    let mut labels = Vec::new();
    let mut seen = BTreeSet::new();
    for definition in raw {
        let name = normalize_label(&definition.name)
            .with_context(|| format!("invalid label definition '{}'", definition.name))?;
        if !seen.insert(name.to_ascii_lowercase()) {
            continue;
        }
        let color = ColorValue::parse(&definition.color)
            .with_context(|| format!("invalid color for label '{name}'"))?;
        let remote_name = match definition.remote_name {
            Some(raw_remote) => {
                if raw_remote.chars().any(char::is_control) {
                    bail!("remote_name for label '{name}' cannot contain control characters");
                }
                let trimmed = raw_remote.trim();
                (!trimmed.is_empty() && trimmed != name).then(|| trimmed.to_owned())
            }
            None => None,
        };
        let description = definition
            .description
            .as_deref()
            .and_then(sanitize_label_description);
        labels.push(ValidatedLabelDefinition {
            name,
            color,
            remote_name,
            description,
        });
    }
    Ok(labels)
}

fn validate_workflow_overrides(
    raw: BTreeMap<String, BTreeMap<String, RawWorkflowNodeOverride>>,
) -> Result<ValidatedWorkflowOverrides> {
    let mut workflows = BTreeMap::new();
    for (workflow_id, steps) in raw {
        if workflow_id.is_empty() || workflow_id.trim() != workflow_id {
            bail!("workflow_overrides contains an invalid workflow id {workflow_id:?}");
        }
        if steps.contains_key("checks") {
            bail!("workflow_overrides.{workflow_id}.checks is unsupported, use tests");
        }
        let mut validated_steps = BTreeMap::new();
        for (step_id, raw_override) in steps {
            if step_id.is_empty() || step_id.trim() != step_id {
                bail!("workflow_overrides.{workflow_id} contains an invalid step id {step_id:?}");
            }
            let harness = raw_override
                .harness
                .as_deref()
                .map(|harness| {
                    HarnessKind::from_harness_id(harness)
                        .ok_or_else(|| anyhow!("unknown harness '{harness}'"))
                })
                .transpose()
                .with_context(|| {
                    format!("invalid workflow_overrides.{workflow_id}.{step_id}.harness")
                })?;
            if raw_override.role_selection.is_some()
                && (workflow_id != crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
                    || !matches!(step_id.as_str(), "implement" | "review"))
            {
                bail!("invalid role selection for '{workflow_id}.{step_id}'");
            }
            if raw_override.role_selection != Some(crate::task_options::RoleSelection::ByDifficulty)
                && harness.is_some_and(|harness| harness.real_kind() != HarnessKind::Codex)
                && raw_override.codex_service_tier.is_some()
            {
                bail!(
                    "workflow override '{workflow_id}.{step_id}' sets codex_service_tier with an explicit non-Codex harness"
                );
            }
            if harness.is_some_and(|harness| harness.real_kind() != HarnessKind::OpenCode)
                && (raw_override.follow_opencode_role || raw_override.remembered_opencode.is_some())
            {
                bail!(
                    "workflow override '{workflow_id}.{step_id}' sets OpenCode-only fields with an explicit non-OpenCode harness"
                );
            }
            let commands = raw_override
                .commands
                .map(validate_commands)
                .transpose()
                .with_context(|| {
                    format!("invalid run_tests commands for '{workflow_id}.{step_id}'")
                })?;
            let automation = raw_override
                .automation
                .as_deref()
                .map(|automation| match automation {
                    "manual" => Ok(StepAutomationMode::Manual),
                    "auto" => Ok(StepAutomationMode::Automatic),
                    other => bail!("unknown step automation mode '{other}'"),
                })
                .transpose()
                .with_context(|| {
                    format!("invalid automation override for '{workflow_id}.{step_id}'")
                })?;
            let skill = match raw_override.skill {
                RawSkillOverride::Inherit => None,
                RawSkillOverride::None => Some(StepSkillOverride::None),
                RawSkillOverride::Skill(skill) => {
                    let skill = skill.trim().to_owned();
                    validate_skill_name(&skill).with_context(|| {
                        format!("invalid skill override for '{workflow_id}.{step_id}'")
                    })?;
                    Some(StepSkillOverride::Skill(skill))
                }
            };
            let node = ValidatedWorkflowNodeOverride {
                role_selection: raw_override.role_selection,
                follow_opencode_role: raw_override.follow_opencode_role,
                remembered_opencode: raw_override.remembered_opencode,
                harness,
                model: normalized_optional_value(raw_override.model.as_deref()),
                effort: normalized_optional_value(raw_override.effort.as_deref()),
                codex_service_tier: raw_override.codex_service_tier,
                approval_policy: raw_override.approval_policy,
                skill,
                commands,
                automation,
            };
            if !node.is_empty() {
                validated_steps.insert(step_id, node);
            }
        }
        if !validated_steps.is_empty() {
            workflows.insert(workflow_id, validated_steps);
        }
    }
    Ok(workflows)
}

/// Fill a missing Replan automation choice from Plan's validated override,
/// falling back explicitly to Manual (the enum default is Automatic).
/// Returns whether the source document lacked a saved Replan choice, so a
/// resolved value stays distinguishable from an explicit one. Empty Replan
/// nodes were pruned during validation, so an absent node also counts as
/// unset; other settings on the node are preserved.
fn resolve_replan_automation(workflow_overrides: &mut ValidatedWorkflowOverrides) -> bool {
    let steps = workflow_overrides
        .entry(crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID.to_owned())
        .or_default();
    let plan = steps.get("plan").and_then(|node| node.automation);
    let replan = steps.entry("replan".to_owned()).or_default();
    let missing = replan.automation.is_none();
    replan
        .automation
        .get_or_insert(plan.unwrap_or(StepAutomationMode::Manual));
    missing
}

fn validate_commands(commands: Vec<Vec<String>>) -> Result<Vec<Vec<String>>> {
    for command in &commands {
        if !command.is_empty() && command.iter().any(|part| part.trim().is_empty()) {
            bail!("command arguments cannot be empty");
        }
    }
    Ok(commands)
}

fn validate_workflow_git_delivery(
    raw: BTreeMap<String, RawTaskDeliveryOptions>,
) -> Result<BTreeMap<String, TaskDeliveryOptions>> {
    let mut workflows = BTreeMap::new();
    for (workflow_id, delivery) in raw {
        if workflow_id.is_empty() || workflow_id.trim() != workflow_id {
            bail!("workflow_git_delivery contains an invalid workflow id {workflow_id:?}");
        }
        workflows.insert(
            workflow_id,
            TaskDeliveryOptions {
                branch_mode: delivery.branch_mode,
                push: delivery.push,
                pull_request: delivery.pull_request,
            }
            .normalized(),
        );
    }
    Ok(workflows)
}

fn validate_connectors(config: &ConnectorConfigWire) -> Result<()> {
    validate_connector_map("trackers", &config.trackers, |tracker| {
        if let Some(site_url) = normalized_optional_value(tracker.site_url.as_deref()) {
            validate_jira_site_url(&site_url)?;
        }
        if tracker.provider == TrackerProviderWire::Jira {
            validate_enabled_jira_fields(
                tracker.enabled,
                normalized_optional_value(tracker.site_url.as_deref()).as_deref(),
                normalized_optional_value(tracker.project_key.as_deref()).as_deref(),
            )?;
        }
        Ok(())
    })?;
    validate_connector_map("code_hosts", &config.code_hosts, |_| Ok(()))?;
    validate_default_connector("default_tracker", config.default_tracker.as_deref())?;
    validate_default_connector("default_code_host", config.default_code_host.as_deref())?;
    Ok(())
}

fn validate_connector_map<T>(
    field: &str,
    configs: &BTreeMap<String, T>,
    mut validate: impl FnMut(&T) -> Result<()>,
) -> Result<()> {
    let mut normalized_ids = BTreeMap::new();
    for (raw_id, config) in configs {
        let id = normalize_connector_id(raw_id)
            .ok_or_else(|| anyhow!("invalid connector id '{raw_id}' in connectors.{field}"))?;
        if let Some(previous) = normalized_ids.insert(id.clone(), raw_id) {
            bail!(
                "connector ids '{previous}' and '{raw_id}' in connectors.{field} both normalize to '{id}'"
            );
        }
        validate(config)?;
    }
    Ok(())
}

fn validate_default_connector(field: &str, raw_id: Option<&str>) -> Result<()> {
    if let Some(raw_id) = raw_id
        && !raw_id.trim().is_empty()
        && normalize_connector_id(raw_id).is_none()
    {
        bail!("invalid connector id '{raw_id}' in connectors.{field}");
    }
    Ok(())
}

pub(crate) fn normalize_connector_id(id: &str) -> Option<String> {
    let id = id.trim();
    (!id.is_empty()
        && !id.contains("..")
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')))
    .then(|| id.to_owned())
}

pub(crate) fn validate_enabled_jira_fields(
    enabled: bool,
    site_url: Option<&str>,
    project_key: Option<&str>,
) -> Result<()> {
    if enabled && project_key.is_none() {
        bail!("Jira tracker connector requires project_key when enabled");
    }
    if enabled && site_url.is_none() {
        bail!("Jira tracker connector requires site_url when enabled");
    }
    Ok(())
}

pub(crate) fn validate_jira_site_url(site_url: &str) -> Result<()> {
    let trimmed = site_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        bail!("Jira site_url must not be empty");
    }
    let parsed = Url::parse(trimmed).context("Jira site_url must be an absolute URL")?;
    if parsed.scheme() != "https" {
        bail!("Jira site_url must use https");
    }
    if parsed.host_str().is_none() {
        bail!("Jira site_url must include a host");
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        bail!("Jira site_url must not include userinfo");
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        bail!("Jira site_url must not include a query string or fragment");
    }
    Ok(())
}

fn normalized_optional_value(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

pub(crate) fn tui_config_path(base: &Utf8Path) -> Utf8PathBuf {
    forgra_root(base).join(TUI_CONFIG_FILE)
}

pub(crate) fn read_strict(base: &Utf8Path) -> Result<Option<ValidatedTuiDocument>> {
    let path = tui_config_path(base);
    match fs::read_to_string(&path) {
        Ok(text) => parse_and_validate_strict(&text)
            .map(Some)
            .map_err(|error| anyhow!("parsing {path}: {error:#}")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("reading {path}")),
    }
}

pub(crate) fn read_connectors(base: &Utf8Path) -> Result<ConnectorConfigWire> {
    let path = tui_config_path(base);
    match fs::read_to_string(&path) {
        Ok(text) => parse_and_validate_strict(&text)
            .map(|document| document.connectors)
            .map_err(|error| anyhow!("parsing {path}: {error:#}")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(ConnectorConfigWire::default()),
        Err(error) => Err(error).with_context(|| format!("reading {path}")),
    }
}

#[derive(Debug, Clone, Copy)]
enum UpdateContext {
    Tui,
    Connectors,
}

fn update_document(
    base: &Utf8Path,
    context: UpdateContext,
    update: impl FnOnce(&mut Map<String, Value>),
) -> Result<()> {
    update_document_if(base, context, |root, _| {
        update(root);
        true
    })?;
    Ok(())
}

fn update_document_if(
    base: &Utf8Path,
    context: UpdateContext,
    update: impl FnOnce(&mut Map<String, Value>, Option<ValidatedTuiDocument>) -> bool,
) -> Result<bool> {
    let path = tui_config_path(base);
    let (mut root, existing) = match fs::read_to_string(&path) {
        Ok(text) => {
            let validated = parse_and_validate_strict(&text)
                .map_err(|error| anyhow!("parsing existing TUI config at {path}: {error:#}"))?;
            let root =
                serde_json::from_str::<Map<String, Value>>(&text).with_context(
                    || match context {
                        UpdateContext::Tui => format!("reading existing TUI config at {path}"),
                        UpdateContext::Connectors => {
                            format!("parsing existing TUI config at {path}")
                        }
                    },
                )?;
            (root, Some(validated))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => (Map::new(), None),
        Err(error) => return Err(error).with_context(|| format!("reading {path}")),
    };
    if !update(&mut root, existing) {
        return Ok(false);
    }
    parse_and_validate_strict(&serde_json::to_string(&root)?)
        .map_err(|error| anyhow!("invalid settings for {path}: {error:#}"))?;
    let parent = path
        .parent()
        .ok_or_else(|| anyhow!("TUI file path has no parent: {path}"))?;
    fs::create_dir_all(parent)?;
    write_json(path, &root)?;
    Ok(true)
}

/// Recheck the current document so intervening edits and deletions win.
pub(crate) fn migrate_replan_automation_if_missing(base: &Utf8Path) -> Result<bool> {
    update_document_if(base, UpdateContext::Tui, |root, existing| {
        let Some(document) = existing.filter(|doc| doc.replan_automation_needs_migration) else {
            return false;
        };
        let workflow = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
        let mode = document.workflow_overrides[workflow]["replan"].automation;
        // Mutable JSON indexing creates missing or null object sections.
        root.entry("workflow_overrides").or_insert(Value::Null)[workflow]["replan"]["automation"] =
            json!(mode);
        true
    })
}

pub(crate) fn update_connectors(base: &Utf8Path, connectors: &ConnectorConfigWire) -> Result<()> {
    let value = serde_json::to_value(connectors)?;
    update_document(base, UpdateContext::Connectors, |root| {
        root.insert("connectors".to_owned(), value);
    })
}

pub(crate) fn update_composer(base: &Utf8Path, composer: Value) -> Result<()> {
    update_document(base, UpdateContext::Tui, |root| {
        root.insert("composer".to_owned(), composer);
    })
}

pub(crate) fn update_workflow_overrides(base: &Utf8Path, overrides: Option<Value>) -> Result<()> {
    update_document(base, UpdateContext::Tui, |root| {
        set_optional_value(root, "workflow_overrides", overrides);
    })
}

pub(crate) fn update_workflow_git_delivery(base: &Utf8Path, delivery: Option<Value>) -> Result<()> {
    update_document(base, UpdateContext::Tui, |root| {
        set_optional_value(root, "workflow_git_delivery", delivery);
    })
}

fn set_onboarding_completion_marker(
    root: &mut Map<String, Value>,
    completed_version: u32,
    skipped: bool,
    completed_at: &str,
) {
    let onboarding = section_object(root, "onboarding");
    onboarding.remove("project_tests_pending");
    onboarding.insert("completed_version".to_owned(), completed_version.into());
    onboarding.insert("completed_at".to_owned(), completed_at.into());
    onboarding.insert("skipped".to_owned(), skipped.into());
}

pub(crate) fn update_onboarding_marker(
    base: &Utf8Path,
    completed_version: u32,
    skipped: bool,
    completed_at: &str,
) -> Result<()> {
    update_document(base, UpdateContext::Tui, |root| {
        set_onboarding_completion_marker(root, completed_version, skipped, completed_at);
    })
}

pub(crate) fn update_project_setup_apply(
    base: &Utf8Path,
    completed_version: u32,
    completed_at: &str,
    workflow_overrides: Value,
    git: Value,
    connectors: Option<Value>,
) -> Result<()> {
    update_document(base, UpdateContext::Tui, |root| {
        root.insert("workflow_overrides".to_owned(), workflow_overrides);
        root.insert("git".to_owned(), git);
        if let Some(connectors) = connectors {
            root.insert("connectors".to_owned(), connectors);
        }
        set_onboarding_completion_marker(root, completed_version, false, completed_at);
    })
}

pub(crate) fn update_onboarding_apply(
    base: &Utf8Path,
    onboarding: Value,
    workflow_overrides: Option<Value>,
    git: Value,
    connectors: Option<Value>,
    max_active: Option<usize>,
    chat_default_mode_approval: ApprovalPolicy,
) -> Result<()> {
    update_document(base, UpdateContext::Tui, |root| {
        set_optional_value(
            section_object(root, "tasks"),
            "max_active",
            max_active.map(Value::from),
        );
        root.insert("onboarding".to_owned(), onboarding);
        set_optional_value(root, "workflow_overrides", workflow_overrides);
        root.insert("git".to_owned(), git);
        if let Some(connectors) = connectors {
            root.insert("connectors".to_owned(), connectors);
        }
        section_object(root, "chats").insert(
            "default_mode_approval".to_owned(),
            json!(chat_default_mode_approval.config_value()),
        );
    })
}

pub(crate) fn update_chat_default_mode_approval(
    base: &Utf8Path,
    policy: ApprovalPolicy,
) -> Result<()> {
    update_document(base, UpdateContext::Tui, |root| {
        section_object(root, "chats").insert(
            "default_mode_approval".to_owned(),
            json!(policy.config_value()),
        );
    })
}

pub(crate) fn update_tasks(base: &Utf8Path, tasks: Value) -> Result<()> {
    update_document(base, UpdateContext::Tui, |root| {
        root.insert("tasks".to_owned(), tasks);
    })
}

pub(crate) fn update_model_images(base: &Utf8Path, mode: ModelImages) -> Result<()> {
    update_document(base, UpdateContext::Tui, |root| {
        root.insert("model_images".into(), json!(mode));
    })
}

pub(crate) fn update_theme(base: &Utf8Path, theme: ThemeId) -> Result<()> {
    update_document(base, UpdateContext::Tui, |root| {
        root.insert("theme".to_owned(), json!(theme.id()));
    })
}

pub(crate) fn update_git(base: &Utf8Path, git: Value) -> Result<()> {
    update_document(base, UpdateContext::Tui, |root| {
        root.insert("git".to_owned(), git);
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LabelUpdateResult {
    Updated,
    Unchanged,
    SkippedConcurrentEdit,
}

pub(crate) fn read_raw_labels_snapshot(
    base: &Utf8Path,
) -> Result<(Option<ValidatedTuiDocument>, Option<Value>)> {
    let path = tui_config_path(base);
    match fs::read_to_string(&path) {
        Ok(text) => {
            let validated = parse_and_validate_strict(&text)
                .map_err(|error| anyhow!("parsing {path}: {error:#}"))?;
            let root = serde_json::from_str::<Map<String, Value>>(&text)
                .with_context(|| format!("parsing {path}"))?;
            let raw_labels = root.get("labels").cloned();
            Ok((Some(validated), raw_labels))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok((None, None)),
        Err(error) => Err(error).with_context(|| format!("reading {path}")),
    }
}

pub(crate) fn update_labels(base: &Utf8Path, labels: Value) -> Result<()> {
    update_document(base, UpdateContext::Tui, |root| {
        root.insert("labels".to_owned(), labels);
    })
}

pub(crate) fn update_labels_if_unchanged(
    base: &Utf8Path,
    expected_raw_labels: Option<&Value>,
    new_labels: Value,
) -> Result<LabelUpdateResult> {
    let mut outcome = LabelUpdateResult::Unchanged;
    let wrote = update_document_if(base, UpdateContext::Tui, |root, _| {
        if root.get("labels") != expected_raw_labels {
            outcome = LabelUpdateResult::SkippedConcurrentEdit;
            return false;
        }
        if root.get("labels") == Some(&new_labels) {
            outcome = LabelUpdateResult::Unchanged;
            return false;
        }
        root.insert("labels".to_owned(), new_labels);
        outcome = LabelUpdateResult::Updated;
        true
    })?;
    debug_assert_eq!(wrote, outcome == LabelUpdateResult::Updated);
    Ok(outcome)
}

fn set_optional_value(root: &mut Map<String, Value>, key: &str, value: Option<Value>) {
    if let Some(value) = value {
        root.insert(key.to_owned(), value);
    } else {
        root.remove(key);
    }
}

fn section_object<'a>(
    root: &'a mut Map<String, Value>,
    section: &str,
) -> &'a mut Map<String, Value> {
    let value = root.entry(section.to_owned()).or_insert(Value::Null);
    if value.is_null() {
        *value = Value::Object(Map::new());
    }
    value
        .as_object_mut()
        .expect("strict document section has an object shape")
}

pub(crate) fn read_tui_max_active_tasks(base: &Utf8Path) -> Result<Option<usize>> {
    Ok(read_strict(base)?.and_then(|doc| doc.max_active_tasks))
}

pub(crate) fn read_remote_push_after_task_delivery(base: &Utf8Path) -> Result<bool> {
    Ok(read_git_config(base)?.remote_push_after_task_delivery)
}

#[allow(dead_code)]
pub(crate) fn read_pr_ui_preview(base: &Utf8Path) -> Result<bool> {
    Ok(read_git_config(base)?.pr_ui_preview)
}

pub(crate) fn read_git_config(base: &Utf8Path) -> Result<GitConfig> {
    Ok(read_strict(base)?.map(|doc| doc.git).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifacts::set_before_persist_fault_hook;

    #[test]
    fn checks_override_is_rejected_even_with_current_tests() {
        assert!(
            parse_and_validate_strict(
                r#"{"workflow_overrides":{"plan_implement_review":{"checks":{},"tests":{}}}}"#
            )
            .is_err()
        );
    }

    #[test]
    fn bypass_is_rejected() {
        let parsed = parse_and_validate_strict(
            &json!({
                "workflow_overrides": {
                    "plan_implement_review": {
                        "plan": {
                            "bypass": true,
                            "model": "gpt-6.2-sol"
                        },
                        "review": {
                            "bypass": true
                        }
                    }
                }
            })
            .to_string(),
        );
        assert!(parsed.is_err());
    }

    #[test]
    fn dashboard_tasks_defaults_parses_and_rejects_invalid_values() {
        for text in [
            "{}",
            r#"{"tasks":null}"#,
            r#"{"tasks":{}}"#,
            r#"{"tasks":{"dashboard_tasks":null}}"#,
        ] {
            let parsed = parse_and_validate_strict(text).unwrap();
            assert_eq!(
                parsed.dashboard_tasks.unwrap_or_default(),
                DashboardTasksMode::Compact,
                "{text}"
            );
        }
        for (text, expected) in [
            ("compact", DashboardTasksMode::Compact),
            ("expanded_progress", DashboardTasksMode::ExpandedProgress),
        ] {
            let raw = json!({"tasks": {"dashboard_tasks": text}});
            let parsed = parse_and_validate_strict(&raw.to_string()).unwrap();
            assert_eq!(parsed.dashboard_tasks, Some(expected));
            let serialized = serde_json::to_value(expected).unwrap();
            assert_eq!(serialized, json!(text));
        }
        for invalid in [
            json!({"tasks": {"dashboard_tasks": "expanded"}}),
            json!({"tasks": {"dashboard_tasks": "ExpandedProgress"}}),
            json!({"tasks": {"dashboard_tasks": true}}),
            json!({"tasks": {"dashboard_tasks": 1}}),
            json!({"tasks": {"dashboard_tasks": []}}),
            json!({"tasks": {"dashboard_tasks": "compact", "unknown": true}}),
        ] {
            assert!(
                parse_and_validate_strict(&invalid.to_string()).is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn onboarding_preset_defaults_for_v1_and_rejects_invalid_choices() {
        let legacy =
            parse_and_validate_strict(r#"{"onboarding":{"completed_version":1}}"#).unwrap();
        assert_eq!(legacy.onboarding.completed_version, Some(1));
        assert_eq!(
            legacy.onboarding.model_preset,
            crate::harness_config::ModelPreset::Balance
        );
        for (text, expected) in [
            ("quality", crate::harness_config::ModelPreset::Quality),
            ("balance", crate::harness_config::ModelPreset::Balance),
            ("cheap", crate::harness_config::ModelPreset::Cheap),
        ] {
            let parsed =
                parse_and_validate_strict(&json!({"onboarding":{"model_preset":text}}).to_string())
                    .unwrap();
            assert_eq!(parsed.onboarding.model_preset, expected);
        }
        for invalid in [json!("Balance"), json!("fast"), json!(null), json!(1)] {
            let raw = json!({"onboarding":{"model_preset":invalid}});
            assert!(parse_and_validate_strict(&raw.to_string()).is_err());
        }
    }

    #[test]
    fn onboarding_accepts_null_optional_sections() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = tui_config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for limit in [Some(1), None] {
            fs::write(&path, r#"{"tasks":null,"onboarding":null}"#).unwrap();
            update_onboarding_marker(&root, 1, true, "2026-01-01T00:00:00Z").unwrap();
            update_onboarding_apply(
                &root,
                json!({}),
                None,
                json!({}),
                None,
                limit,
                ApprovalPolicy::FullAccess,
            )
            .unwrap();
            assert_eq!(read_tui_max_active_tasks(&root).unwrap(), limit);
        }
    }

    #[test]
    fn chat_default_mode_approval_resolution_table() {
        for (text, expected) in [
            ("{}", ApprovalPolicy::FullAccess),
            (r#"{"chats":null}"#, ApprovalPolicy::FullAccess),
            (r#"{"chats":{}}"#, ApprovalPolicy::FullAccess),
            (
                r#"{"chats":{"default_mode_approval":null}}"#,
                ApprovalPolicy::FullAccess,
            ),
            (
                r#"{"chats":{"default_mode_approval":"auto"}}"#,
                ApprovalPolicy::Auto,
            ),
            (
                r#"{"chats":{"default_mode_approval":"full_access"}}"#,
                ApprovalPolicy::FullAccess,
            ),
            (
                r#"{"chats":{"default_mode_approval":"ask_user"}}"#,
                ApprovalPolicy::Auto,
            ),
            (
                r#"{"chats":{"default_mode_approval":"provider_auto"}}"#,
                ApprovalPolicy::Auto,
            ),
        ] {
            let parsed = parse_and_validate_strict(text).unwrap();
            assert_eq!(parsed.chat_default_mode_approval, expected, "{text}");
        }
        for text in [
            r#"{"chats":{"default_mode_approval":"fast"}}"#,
            r#"{"chats":{"default_mode_approval":"Auto"}}"#,
            r#"{"chats":{"default_mode_approval":1}}"#,
            r#"{"chats":{"default_mode_approval":true}}"#,
            r#"{"chats":{"unknown":true}}"#,
            r#"{"chats":false}"#,
            r#"{"chats":"auto"}"#,
            r#"{"chats":[]}"#,
        ] {
            assert!(parse_and_validate_strict(text).is_err(), "{text}");
        }
    }

    #[test]
    fn chat_default_mode_approval_update_preserves_siblings_and_validates() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = tui_config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            b"{\n  \"icons\": \"ascii\",\n  \"tasks\": {\"max_active\": 1}\n}\n",
        )
        .unwrap();

        update_chat_default_mode_approval(&root, ApprovalPolicy::Auto).unwrap();
        let value: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(value["icons"], "ascii");
        assert_eq!(value["tasks"]["max_active"], 1);
        assert_eq!(value["chats"]["default_mode_approval"], "auto");
        assert_eq!(
            read_strict(&root)
                .unwrap()
                .unwrap()
                .chat_default_mode_approval,
            ApprovalPolicy::Auto
        );

        update_chat_default_mode_approval(&root, ApprovalPolicy::FullAccess).unwrap();
        let value: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(value["chats"]["default_mode_approval"], "full_access");

        // Onboarding Apply writes the same section atomically.
        update_onboarding_apply(
            &root,
            json!({}),
            None,
            json!({}),
            None,
            Some(1),
            ApprovalPolicy::Auto,
        )
        .unwrap();
        assert_eq!(
            read_strict(&root)
                .unwrap()
                .unwrap()
                .chat_default_mode_approval,
            ApprovalPolicy::Auto
        );

        // An invalid existing document fails without writing.
        let original = b"{\"chats\":{\"default_mode_approval\":\"fast\"}}";
        fs::write(&path, original).unwrap();
        assert!(update_chat_default_mode_approval(&root, ApprovalPolicy::Auto).is_err());
        assert_eq!(fs::read(path).unwrap(), original);
    }

    #[test]
    fn invalid_existing_document_is_preserved_byte_for_byte() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = tui_config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original = b"{\n  \"theme\": \"unknown\"\n}\n";
        fs::write(&path, original).unwrap();

        assert!(update_git(&root, json!({"remote_push_after_task_delivery": true})).is_err());
        assert_eq!(fs::read(path).unwrap(), original);
    }

    #[test]
    fn section_update_preserves_unrelated_valid_values() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = tui_config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            b"{\n  \"icons\": \"ascii\",\n  \"tasks\": {\"max_active\": 1}\n}\n",
        )
        .unwrap();

        update_git(&root, json!({"remote_push_after_task_delivery": true})).unwrap();

        let value: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(value["icons"], "ascii");
        assert_eq!(value["tasks"]["max_active"], 1);
        assert_eq!(value["git"]["remote_push_after_task_delivery"], true);
    }

    #[test]
    fn atomic_persist_failure_preserves_existing_bytes() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = tui_config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original = b"{\"icons\":\"ascii\"}";
        fs::write(&path, original).unwrap();
        let _fault = set_before_persist_fault_hook({
            let path = path.clone();
            move |persist_path| {
                if persist_path == path.as_std_path() {
                    bail!("injected TUI document persist failure");
                }
                Ok(())
            }
        });

        let error = format!(
            "{:#}",
            update_git(&root, json!({"remote_push_after_task_delivery": true})).unwrap_err()
        );

        assert!(error.contains("injected TUI document persist failure"));
        assert_eq!(fs::read(path).unwrap(), original);
    }

    #[test]
    fn max_active_requires_valid_document() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = tui_config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"unknown":true,"tasks":{"unknown":true,"max_active":3}}"#,
        )
        .unwrap();
        assert!(read_tui_max_active_tasks(&root).is_err());

        fs::write(&path, r#"{"tasks":{"max_active":"three"}}"#).unwrap();
        let error = read_tui_max_active_tasks(&root).unwrap_err().to_string();
        assert!(error.contains(&format!("parsing {path}")));

        fs::write(&path, r#"{"tasks":false}"#).unwrap();
        assert!(read_tui_max_active_tasks(&root).is_err());
    }

    #[test]
    fn remote_push_defaults_on_only_for_absent_settings() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = tui_config_path(&root);
        assert!(read_remote_push_after_task_delivery(&root).unwrap());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for text in ["{}", r#"{"git":{}}"#] {
            fs::write(&path, text).unwrap();
            assert!(
                read_remote_push_after_task_delivery(&root).unwrap(),
                "{text}"
            );
            assert!(
                read_strict(&root)
                    .unwrap()
                    .unwrap()
                    .git
                    .remote_push_after_task_delivery
            );
        }
        for git in [
            Value::Null,
            json!({"remote_push_after_task_delivery": null}),
            json!({"remote_push_after_task_delivery": false}),
        ] {
            let config = json!({"git": git, "connectors": {"code_hosts": {
                "github": {"enabled": true, "provider": "github", "pr_mode": "pull_request"}
            }}});
            fs::write(&path, config.to_string()).unwrap();
            assert!(!read_remote_push_after_task_delivery(&root).unwrap());
            let document = read_strict(&root).unwrap().unwrap();
            assert!(!document.git.remote_push_after_task_delivery);
            assert_eq!(
                document.connectors.code_hosts["github"].pr_mode,
                GitHubPrModeWire::PullRequest
            );
        }
        for text in [
            "not json",
            "null",
            "[]",
            r#"{"git":[]}"#,
            r#"{"git":false}"#,
            r#"{"remote_push_after_task_delivery":false}"#,
            r#"{"git.remote_push_after_task_delivery":false}"#,
            r#"{"git.remote_push_after_task_delivery":false,"git":{"remote_push_after_task_delivery":true}}"#,
            r#"{"tasks":{"remote_push_after_task_delivery":false}}"#,
            r#"{"git":{"remote_push_after_task_delivery":"yes"}}"#,
            r#"{"git":{"unknown":true}}"#,
        ] {
            fs::write(&path, text).unwrap();
            assert!(
                read_remote_push_after_task_delivery(&root).is_err(),
                "{text}"
            );
            assert!(read_strict(&root).is_err(), "{text}");
        }
        fs::write(
            &path,
            r#"{"unknown":true,"git":{"remote_push_after_task_delivery":true}}"#,
        )
        .unwrap();
        assert!(read_remote_push_after_task_delivery(&root).is_err());

        fs::write(&path, [0xff]).unwrap();
        assert!(read_remote_push_after_task_delivery(&root).is_err());
        assert!(read_strict(&root).is_err());
    }

    fn automation_spelling(mode: StepAutomationMode) -> &'static str {
        match mode {
            StepAutomationMode::Manual => "manual",
            StepAutomationMode::Automatic => "auto",
        }
    }

    fn automation_document(plan: Option<&str>, replan: Option<&str>) -> String {
        let mut steps = serde_json::Map::new();
        if let Some(plan) = plan {
            steps.insert("plan".to_owned(), json!({"automation": plan}));
        }
        if let Some(replan) = replan {
            steps.insert("replan".to_owned(), json!({"automation": replan}));
        }
        json!({
            "workflow_overrides": {
                crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID: steps
            }
        })
        .to_string()
    }

    fn validated_automation(
        document: &ValidatedTuiDocument,
        step_id: &str,
    ) -> Option<StepAutomationMode> {
        document
            .workflow_overrides
            .get(crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID)
            .and_then(|steps| steps.get(step_id))
            .and_then(|node| node.automation)
    }

    #[test]
    fn replan_automation_migration_table() {
        use StepAutomationMode::{Automatic, Manual};
        let cases = [
            (None, None, Manual, true),
            (Some("manual"), None, Manual, true),
            (Some("auto"), None, Automatic, true),
            (None, Some("manual"), Manual, false),
            (None, Some("auto"), Automatic, false),
            (Some("manual"), Some("manual"), Manual, false),
            (Some("manual"), Some("auto"), Automatic, false),
            (Some("auto"), Some("manual"), Manual, false),
            (Some("auto"), Some("auto"), Automatic, false),
        ];
        for (plan, replan, resolved, migrating) in cases {
            let (_temp, root) = crate::test_support::temp_utf8_dir();
            let path = tui_config_path(&root);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let original = automation_document(plan, replan);
            fs::write(&path, &original).unwrap();

            let document = read_strict(&root).unwrap().unwrap();
            assert_eq!(
                document.replan_automation_needs_migration, migrating,
                "plan={plan:?} replan={replan:?}"
            );
            assert_eq!(validated_automation(&document, "replan"), Some(resolved));
            assert_eq!(
                validated_automation(&document, "plan"),
                plan.map(|value| match value {
                    "manual" => Manual,
                    _ => Automatic,
                })
            );
            assert_eq!(
                serde_json::to_value(resolved).unwrap(),
                json!(automation_spelling(resolved))
            );
            let workflow = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
            let launch = crate::runtime_config::read_launch_config(&root).unwrap();
            assert_eq!(
                launch.diagram[workflow]["replan"].automation,
                Some(resolved)
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), original);

            assert_eq!(
                migrate_replan_automation_if_missing(&root).unwrap(),
                migrating
            );
            let after_text = fs::read_to_string(&path).unwrap();
            if migrating {
                let mut expected: Value = serde_json::from_str(&original).unwrap();
                expected["workflow_overrides"][workflow]["replan"]["automation"] =
                    json!(automation_spelling(resolved));
                assert_eq!(
                    serde_json::from_str::<Value>(&after_text).unwrap(),
                    expected
                );
            } else {
                assert_eq!(after_text, original);
            }
            // A second attempt is a no-op.
            assert!(!migrate_replan_automation_if_missing(&root).unwrap());
            assert_eq!(fs::read_to_string(&path).unwrap(), after_text);
        }
    }

    #[test]
    fn replan_migration_section_shapes_and_unrelated_preservation() {
        use StepAutomationMode::{Automatic, Manual};
        let workflow = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
        let document_with_steps = |steps: Value| {
            let mut inner = serde_json::Map::new();
            inner.insert(workflow.to_owned(), steps);
            json!({"workflow_overrides": inner}).to_string()
        };
        let cases: Vec<(String, StepAutomationMode)> = vec![
            ("{}".to_owned(), Manual),
            (r#"{"workflow_overrides":null}"#.to_owned(), Manual),
            (
                r#"{"tasks":null,"onboarding":null,"workflow_overrides":null}"#.to_owned(),
                Manual,
            ),
            (r#"{"workflow_overrides":{}}"#.to_owned(), Manual),
            (document_with_steps(json!({})), Manual),
            (
                document_with_steps(json!({"plan": {"automation": "auto"}})),
                Automatic,
            ),
            (
                document_with_steps(json!({"replan": {"automation": null}})),
                Manual,
            ),
        ];
        for (text, resolved) in cases {
            let (_temp, root) = crate::test_support::temp_utf8_dir();
            let path = tui_config_path(&root);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, &text).unwrap();
            let document = read_strict(&root).unwrap().unwrap();
            assert!(document.replan_automation_needs_migration, "{text}");
            assert_eq!(validated_automation(&document, "replan"), Some(resolved));
            assert!(migrate_replan_automation_if_missing(&root).unwrap());
            let migrated = read_strict(&root).unwrap().unwrap();
            assert!(!migrated.replan_automation_needs_migration, "{text}");
            let value: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
            assert_eq!(
                value["workflow_overrides"][workflow]["replan"]["automation"],
                automation_spelling(resolved),
                "{text}"
            );
        }

        // A Replan node carrying other settings keeps them; apart from the
        // inserted automation field the parsed document is unchanged.
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = tui_config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let before = json!({
            "icons": "ascii",
            "git": {"remote_push_after_task_delivery": false},
            "onboarding": {"completed_version": 1},
            "labels": [{"name": "bug", "color": "red"}],
            "connectors": {"code_hosts": {"github": {
                "enabled": true, "provider": "github", "pr_mode": "pull_request"
            }}},
            "workflow_overrides": {
                "ask": {"ask": {"automation": "auto"}},
                workflow: {
                    "plan": {"automation": "auto"},
                    "tests": {"commands": [["cargo", "test"]]},
                    "replan": {
                        "model": "gpt-5.4",
                        "effort": "high",
                        "skill": "grill-me",
                        "approval_policy": "auto",
                        "automation": null
                    }
                }
            }
        });
        fs::write(&path, before.to_string()).unwrap();
        assert!(migrate_replan_automation_if_missing(&root).unwrap());
        let after: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let mut expected = before;
        expected["workflow_overrides"][workflow]["replan"]["automation"] = json!("auto");
        assert_eq!(after, expected);
    }

    #[test]
    fn replan_migration_invalid_documents_are_preserved() {
        let workflow = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
        for text in [
            "{".to_owned(),
            r#"{"unknown":true}"#.to_owned(),
            format!(
                r#"{{"workflow_overrides":{{"{workflow}":{{"replan":{{"automation":"fast"}}}}}}}}"#
            ),
            format!(
                r#"{{"workflow_overrides":{{"{workflow}":{{"replan":{{"automation":1}}}}}}}}}}"#
            ),
            format!(r#"{{"workflow_overrides":{{"{workflow}":{{"checks":{{}}}}}}}}}}"#),
            format!(
                r#"{{"workflow_overrides":{{"{workflow}":{{"replan":{{"automation":"auto","unknown":true}}}}}}}}}}"#
            ),
        ] {
            let (_temp, root) = crate::test_support::temp_utf8_dir();
            let path = tui_config_path(&root);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, &text).unwrap();
            assert!(read_strict(&root).is_err(), "{text}");
            assert!(
                migrate_replan_automation_if_missing(&root).is_err(),
                "{text}"
            );
            assert_eq!(fs::read(&path).unwrap(), text.as_bytes(), "{text}");
        }
    }

    #[test]
    fn replan_migration_intervening_edits_and_removal() {
        let workflow = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
        // An explicit choice written after inspection wins and is untouched.
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = tui_config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, automation_document(Some("auto"), None)).unwrap();
        assert!(
            read_strict(&root)
                .unwrap()
                .unwrap()
                .replan_automation_needs_migration
        );
        let intervening = {
            let mut value: Value =
                serde_json::from_str(&automation_document(Some("auto"), Some("manual"))).unwrap();
            value["icons"] = json!("ascii");
            value.to_string()
        };
        fs::write(&path, &intervening).unwrap();
        assert!(!migrate_replan_automation_if_missing(&root).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), intervening);

        // Unrelated edits made after inspection are preserved.
        fs::write(&path, r#"{"icons":"ascii"}"#).unwrap();
        assert!(
            read_strict(&root)
                .unwrap()
                .unwrap()
                .replan_automation_needs_migration
        );
        fs::write(
            &path,
            format!(r#"{{"icons":"ascii","workflow_overrides":{{"{workflow}":{{"plan":{{"automation":"auto"}}}}}}}}"#),
        )
        .unwrap();
        assert!(migrate_replan_automation_if_missing(&root).unwrap());
        let value: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(value["icons"], "ascii");
        assert_eq!(
            value["workflow_overrides"][workflow]["replan"]["automation"],
            "auto"
        );

        // A file removed after inspection is not recreated.
        fs::write(&path, "{}").unwrap();
        assert!(
            read_strict(&root)
                .unwrap()
                .unwrap()
                .replan_automation_needs_migration
        );
        fs::remove_file(&path).unwrap();
        assert!(!migrate_replan_automation_if_missing(&root).unwrap());
        assert!(!path.exists());
    }

    #[test]
    fn replan_migration_noop_and_fault_paths() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = tui_config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, automation_document(Some("auto"), Some("manual"))).unwrap();
        let fault_path = path.clone();
        let _fault = set_before_persist_fault_hook(move |persist_path| {
            if persist_path == fault_path.as_std_path() {
                bail!("injected TUI document persist failure");
            }
            Ok(())
        });
        // Explicit choices perform no write, so the fault never fires.
        assert!(!migrate_replan_automation_if_missing(&root).unwrap());

        fs::write(&path, "{}").unwrap();
        let error = format!(
            "{:#}",
            migrate_replan_automation_if_missing(&root).unwrap_err()
        );
        assert!(
            error.contains("injected TUI document persist failure"),
            "{error}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "{}");
    }

    #[test]
    fn background_color_token_parses_named_hex_and_reset() {
        for (raw, expected) in [
            ("black", ColorValue::Black),
            ("#123456", ColorValue::Rgb(0x12, 0x34, 0x56)),
            ("reset", ColorValue::Reset),
        ] {
            let parsed = parse_and_validate_strict(
                &json!({
                    "colors": {"background": raw}
                })
                .to_string(),
            )
            .unwrap();
            assert_eq!(parsed.colors.get(&ColorToken::Background), Some(&expected));
        }
        for invalid in ["#12345", "#zzzzzz", "not-a-color"] {
            assert!(
                parse_and_validate_strict(
                    &json!({
                        "colors": {"background": invalid}
                    })
                    .to_string()
                )
                .is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn update_theme_writes_theme_atomically_and_preserves_siblings() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = tui_config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r##"{"icons":"ascii","colors":{"background":"#101010","accent":"cyan"}}"##,
        )
        .unwrap();
        update_theme(&root, ThemeId::Light).unwrap();
        let value: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(value["theme"], "light");
        assert_eq!(value["icons"], "ascii");
        assert_eq!(value["colors"]["background"], "#101010");
        assert_eq!(value["colors"]["accent"], "cyan");

        let invalid = r#"{"theme":"solarized"}"#;
        fs::write(&path, invalid).unwrap();
        assert!(update_theme(&root, ThemeId::Dark).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
    }

    #[test]
    fn tracker_claim_fields_default_omit_round_trip_and_reject_unknown_fields() {
        // Default claim_on_start is true and omitted when serialized.
        let parsed = parse_and_validate_strict(
            &json!({
                "connectors": {
                    "trackers": {
                        "github": { "enabled": true, "provider": "github", "repo": "owner/repo" },
                        "linear": {
                            "enabled": true,
                            "provider": "linear",
                            "team": "ENG",
                            "claim_on_start": false,
                            "create_for_local_tasks": false,
                            "backlog_statuses": ["Triage", "Backlog"],
                            "in_progress_status": "Started"
                        },
                        "jira": {
                            "enabled": true,
                            "provider": "jira",
                            "site_url": "https://example.atlassian.net",
                            "project_key": "FGR",
                            "backlog_statuses": ["Open", "Selected for Development"],
                            "in_progress_status": "Working"
                        }
                    }
                }
            })
            .to_string(),
        )
        .unwrap();

        let gh = &parsed.connectors.trackers["github"];
        assert!(gh.claim_on_start);
        assert!(gh.create_for_local_tasks);
        assert!(gh.backlog_statuses.is_empty());
        assert_eq!(gh.in_progress_status, None);
        assert_eq!(gh.backlog_label, None);
        assert_eq!(gh.in_progress_label, None);
        let gh_wire = serde_json::to_value(gh).unwrap();
        assert!(gh_wire.get("claim_on_start").is_none(), "{gh_wire}");
        assert!(gh_wire.get("create_for_local_tasks").is_none(), "{gh_wire}");
        assert!(gh_wire.get("backlog_statuses").is_none(), "{gh_wire}");
        assert!(gh_wire.get("in_progress_status").is_none(), "{gh_wire}");
        assert!(gh_wire.get("backlog_label").is_none(), "{gh_wire}");
        assert!(gh_wire.get("in_progress_label").is_none(), "{gh_wire}");

        let lin = &parsed.connectors.trackers["linear"];
        assert!(!lin.claim_on_start);
        assert!(!lin.create_for_local_tasks);
        assert_eq!(lin.backlog_statuses, vec!["Triage", "Backlog"]);
        assert_eq!(lin.in_progress_status.as_deref(), Some("Started"));
        let lin_wire = serde_json::to_value(lin).unwrap();
        assert_eq!(lin_wire["claim_on_start"], json!(false));
        assert_eq!(lin_wire["create_for_local_tasks"], json!(false));

        let jira = &parsed.connectors.trackers["jira"];
        assert!(jira.claim_on_start);
        assert!(jira.create_for_local_tasks);
        assert_eq!(
            jira.backlog_statuses,
            vec!["Open", "Selected for Development"]
        );
        assert_eq!(jira.in_progress_status.as_deref(), Some("Working"));

        // Unknown fields on tracker config remain strictly rejected.
        assert!(
            parse_and_validate_strict(
                &json!({
                    "connectors": {
                        "trackers": {
                            "github": {
                                "enabled": true,
                                "provider": "github",
                                "unknown_claim_field": true
                            }
                        }
                    }
                })
                .to_string(),
            )
            .is_err()
        );
    }

    #[test]
    fn label_definitions_remote_name_and_description_validate_and_round_trip() {
        let parsed = parse_and_validate_strict(
            &json!({
                "labels": [
                    {
                        "name": "good-first-issue",
                        "color": "#7057ff",
                        "remote_name": "  good first issue  ",
                        "description": "Good\nfor\tnewcomers"
                    },
                    {
                        "name": "bug",
                        "color": "red",
                        "remote_name": "bug",
                        "description": "   \n\t  "
                    },
                    {
                        "name": "docs",
                        "color": "cyan",
                        "remote_name": "   "
                    }
                ]
            })
            .to_string(),
        )
        .unwrap();
        let labels = parsed.labels.as_ref().unwrap();
        assert_eq!(labels.len(), 3);
        assert_eq!(labels[0].name, "good-first-issue");
        assert_eq!(labels[0].color, ColorValue::Rgb(0x70, 0x57, 0xff));
        assert_eq!(labels[0].remote_name.as_deref(), Some("good first issue"));
        assert_eq!(labels[0].description.as_deref(), Some("Good for newcomers"));
        assert_eq!(labels[1].remote_name, None);
        assert_eq!(labels[1].description, None);
        assert_eq!(labels[2].remote_name, None);
        assert_eq!(labels[2].description, None);

        let serialized = label_definitions_to_json(labels);
        assert_eq!(
            serialized,
            json!([
                {
                    "name": "good-first-issue",
                    "color": "#7057ff",
                    "remote_name": "good first issue",
                    "description": "Good for newcomers"
                },
                {
                    "name": "bug",
                    "color": "red"
                },
                {
                    "name": "docs",
                    "color": "cyan"
                }
            ])
        );

        // Control characters in remote_name are strictly rejected.
        for bad_remote in ["bad\nname", "bad\tname", "bad\0name", "bad\rname"] {
            assert!(
                parse_and_validate_strict(
                    &json!({
                        "labels": [{"name": "bug", "color": "red", "remote_name": bad_remote}]
                    })
                    .to_string(),
                )
                .is_err(),
                "{bad_remote:?}"
            );
        }
    }

    #[test]
    fn color_value_to_github_hex_maps_all_variants() {
        assert_eq!(ColorValue::Reset.to_github_hex(), None);
        assert_eq!(
            ColorValue::Rgb(0x0a, 0xbc, 0x05).to_github_hex().as_deref(),
            Some("0abc05")
        );

        let named_cases = [
            (ColorValue::Black, "000000"),
            (ColorValue::Red, "d73a4a"),
            (ColorValue::Green, "2da44e"),
            (ColorValue::Yellow, "d29922"),
            (ColorValue::Blue, "0969da"),
            (ColorValue::Magenta, "8250df"),
            (ColorValue::Cyan, "1b7c83"),
            (ColorValue::Gray, "6e7781"),
            (ColorValue::DarkGray, "57606a"),
            (ColorValue::LightRed, "ff6b6b"),
            (ColorValue::LightGreen, "56d364"),
            (ColorValue::LightYellow, "e3b341"),
            (ColorValue::LightBlue, "58a6ff"),
            (ColorValue::LightMagenta, "bc8cff"),
            (ColorValue::LightCyan, "39c5cf"),
            (ColorValue::White, "ffffff"),
        ];
        for (variant, expected) in named_cases {
            let hex = variant
                .to_github_hex()
                .expect("concrete ANSI color should map to hex");
            assert_eq!(hex, expected, "{variant:?}");
            assert_eq!(hex.len(), 6, "{variant:?}");
            assert!(!hex.starts_with('#'), "{variant:?}");
            assert!(
                hex.bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')),
                "{variant:?} -> {hex}"
            );
        }
    }

    #[test]
    fn update_labels_if_unchanged_handles_updated_unchanged_concurrent_and_corrupt() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = tui_config_path(&root);

        // Missing file -> creates tui.json with labels.
        let (doc, raw) = read_raw_labels_snapshot(&root).unwrap();
        assert!(doc.is_none());
        assert!(raw.is_none());
        let first = label_definitions_to_json(&[ValidatedLabelDefinition {
            name: "bug".to_owned(),
            color: ColorValue::Rgb(0xd7, 0x3a, 0x4a),
            remote_name: None,
            description: Some("Something isn't working".to_owned()),
        }]);
        assert_eq!(
            update_labels_if_unchanged(&root, raw.as_ref(), first.clone()).unwrap(),
            LabelUpdateResult::Updated
        );
        let after_first = fs::read_to_string(&path).unwrap();

        // Identical labels -> Unchanged without touching disk (verified via fault hook).
        let (_doc, raw) = read_raw_labels_snapshot(&root).unwrap();
        {
            let fault_path = path.clone();
            let _fault = set_before_persist_fault_hook(move |persist_path| {
                if persist_path == fault_path.as_std_path() {
                    bail!("unexpected write when labels are unchanged");
                }
                Ok(())
            });
            assert_eq!(
                update_labels_if_unchanged(&root, raw.as_ref(), first.clone()).unwrap(),
                LabelUpdateResult::Unchanged
            );
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), after_first);

        // Concurrent edit to unrelated section preserves it and updates labels.
        let second = label_definitions_to_json(&[ValidatedLabelDefinition {
            name: "feature".to_owned(),
            color: ColorValue::Green,
            remote_name: None,
            description: None,
        }]);
        update_theme(&root, ThemeId::Dark).unwrap();
        assert_eq!(
            update_labels_if_unchanged(&root, raw.as_ref(), second.clone()).unwrap(),
            LabelUpdateResult::Updated
        );
        let doc = read_strict(&root).unwrap().unwrap();
        assert_eq!(doc.theme, Some(ThemeId::Dark));
        assert_eq!(doc.labels.as_ref().unwrap()[0].name, "feature");

        // Concurrent edit to labels -> SkippedConcurrentEdit without modifying file.
        let (_doc, stale_raw) = read_raw_labels_snapshot(&root).unwrap();
        let manual = label_definitions_to_json(&[ValidatedLabelDefinition {
            name: "manual".to_owned(),
            color: ColorValue::Cyan,
            remote_name: None,
            description: None,
        }]);
        update_labels(&root, manual).unwrap();
        let after_manual = fs::read_to_string(&path).unwrap();
        assert_eq!(
            update_labels_if_unchanged(&root, stale_raw.as_ref(), first.clone()).unwrap(),
            LabelUpdateResult::SkippedConcurrentEdit
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), after_manual);

        // Corrupt tui.json -> error without rewriting.
        let corrupt = b"{ invalid json";
        fs::write(&path, corrupt).unwrap();
        assert!(read_raw_labels_snapshot(&root).is_err());
        assert!(update_labels_if_unchanged(&root, None, first).is_err());
        assert_eq!(fs::read(&path).unwrap(), corrupt);
    }

    #[test]
    fn effective_label_definitions_handles_absent_empty_and_custom_lists() {
        let default_expected: Vec<ValidatedLabelDefinition> = DEFAULT_LABEL_DEFINITIONS
            .iter()
            .map(|(name, color)| ValidatedLabelDefinition {
                name: (*name).to_owned(),
                color: *color,
                remote_name: None,
                description: None,
            })
            .collect();
        assert_eq!(effective_label_definitions(None), default_expected);

        let absent_labels = parse_and_validate_strict("{}").unwrap();
        assert_eq!(
            effective_label_definitions(Some(&absent_labels)),
            default_expected
        );

        let empty_labels = parse_and_validate_strict(r#"{"labels":[]}"#).unwrap();
        assert!(effective_label_definitions(Some(&empty_labels)).is_empty());

        let custom = parse_and_validate_strict(
            r##"{"labels":[{"name":"custom","color":"#12AB34"},{"name":"plain","color":"reset"}]}"##,
        )
        .unwrap();
        assert_eq!(
            effective_label_definitions(Some(&custom)),
            vec![
                ValidatedLabelDefinition {
                    name: "custom".to_owned(),
                    color: ColorValue::Rgb(0x12, 0xab, 0x34),
                    remote_name: None,
                    description: None,
                },
                ValidatedLabelDefinition {
                    name: "plain".to_owned(),
                    color: ColorValue::Reset,
                    remote_name: None,
                    description: None,
                },
            ]
        );
    }

    #[test]
    fn onboarding_and_project_setup_apply_persist_git_and_connectors_atomically() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = tui_config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            json!({
                "icons": "ascii",
                "onboarding": { "project_tests_pending": true, "model_preset": "cheap" },
                "workflow_git_delivery": {
                    "plan_implement_review": {
                        "branch_mode": "current_branch",
                        "push": false,
                        "pull_request": false
                    }
                }
            })
            .to_string(),
        )
        .unwrap();

        let connectors = json!({
            "default_tracker": "github",
            "default_code_host": "github",
            "trackers": {
                "github": {
                    "enabled": true,
                    "provider": "github",
                    "create_for_local_tasks": false,
                    "claim_on_start": false
                }
            },
            "code_hosts": {
                "github": {
                    "enabled": true,
                    "provider": "github",
                    "pr_mode": "pull_request"
                }
            }
        });
        update_project_setup_apply(
            &root,
            1,
            "2026-07-01T00:00:00Z",
            json!({"plan_implement_review": {"tests": {"commands": [["cargo", "test"]]}}}),
            json!({"remote_push_after_task_delivery": false, "pr_ui_preview": false}),
            Some(connectors.clone()),
        )
        .unwrap();

        let doc = read_strict(&root).unwrap().unwrap();
        assert!(!doc.onboarding.project_tests_pending);
        assert_eq!(doc.onboarding.completed_version, Some(1));
        assert!(!doc.onboarding.skipped);
        assert!(!doc.git.remote_push_after_task_delivery);
        assert!(!doc.git.pr_ui_preview);
        assert!(doc.connectors.trackers["github"].enabled);
        assert!(!doc.connectors.trackers["github"].create_for_local_tasks);
        assert!(!doc.connectors.trackers["github"].claim_on_start);
        assert_eq!(
            doc.connectors.code_hosts["github"].pr_mode,
            GitHubPrModeWire::PullRequest
        );
        assert!(
            doc.workflow_git_delivery
                .contains_key("plan_implement_review")
        );

        // Passing `connectors: None` in update_onboarding_apply preserves existing connectors.
        update_onboarding_apply(
            &root,
            json!({"completed_version": 1, "model_preset": "balance", "skipped": false}),
            None,
            json!({"remote_push_after_task_delivery": true, "pr_ui_preview": true}),
            None,
            Some(1),
            ApprovalPolicy::Auto,
        )
        .unwrap();
        let doc = read_strict(&root).unwrap().unwrap();
        assert!(doc.git.remote_push_after_task_delivery);
        assert!(doc.git.pr_ui_preview);
        assert!(doc.connectors.trackers["github"].enabled);
        assert_eq!(doc.chat_default_mode_approval, ApprovalPolicy::Auto);
    }
}
