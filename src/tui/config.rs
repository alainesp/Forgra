use std::collections::{BTreeMap, BTreeSet};
#[cfg(not(test))]
use std::fs;
use std::io;

use anyhow::{Result, anyhow};
use camino::{Utf8Path, Utf8PathBuf};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::artifacts::{TaskDeliveryOptions, forgra_root, write_json};
use crate::connectors::ConnectorConfig;
use crate::github::{GitHubSettings, github_settings_from_connector_config};
use crate::harness_adapters::{ApprovalPolicy, CodexServiceTierOverride};
use crate::labels::ConfiguredLabel;
use crate::runtime_config::tui_document::{
    self, ComposerModeId, FooterFieldId, IconModeId, InteractiveHarnessId, InteractivePresetId,
    ValidatedTuiDocument,
};
use crate::task_options::StepSkillOverride;
use crate::ui_model::{
    ReviewFocusColorsSpec, SemanticTone, StyledLine, StyledSpan, StyledText, TextModifiers,
    TextStyle, ThemeSpec,
};
use crate::workflows::types::{HarnessKind, StepAutomationMode};

use super::charts::ChartsFilterState;
use super::composer::{ComposerConfig, ComposerMode, ComposerTargetConfig};
use super::diff_view::GitDiffAnchor;
use super::git_panel::HistorySelection;
#[cfg(test)]
use super::guarded_fs as fs;
use super::interactive::{InteractiveHarness, InteractivePreset};
use super::workspace_state::validate_tui_state_shape;

pub(super) use crate::runtime_config::tui_document::{ColorToken, ColorValue, ThemeId};
pub(super) use crate::runtime_config::{default_max_active_tasks, effective_max_active_tasks};
pub(super) use crate::ui_model::DiffTint;
pub(super) use tui_document::{DashboardTasksMode, GitConfig, ModelImages};

pub(super) const DEFAULT_SIDE_PANEL_WIDTH: u16 = 32;
pub(super) const MIN_SIDE_PANEL_WIDTH: u16 = 20;
pub(super) const MAX_SIDE_PANEL_WIDTH: u16 = 56;
pub(super) const DEFAULT_MAX_AUTO_OPEN_PANES: usize = 6;
pub(super) const MIN_MAX_ACTIVE_TASKS: usize = 1;
pub(super) const DEFAULT_DASHBOARD_MAX_AGE_HOURS: usize = 1;
pub(super) const MIN_DASHBOARD_MAX_AGE_HOURS: usize = 0;
pub(super) const MAX_DASHBOARD_MAX_AGE_HOURS: usize = 168;
pub(super) const ONBOARDING_VERSION: u32 = 1;
const TUI_STATE_FILE: &str = "tui-state.json";
pub(super) const ICON_MODE_INFOS: &[IconModeInfo] = &[
    IconModeInfo {
        mode: IconMode::Nerd,
        id: "nerd",
        default: false,
    },
    IconModeInfo {
        mode: IconMode::Unicode,
        id: "unicode",
        default: true,
    },
    IconModeInfo {
        mode: IconMode::Ascii,
        id: "ascii",
        default: false,
    },
];
pub(super) const THEME_INFOS: &[ThemeInfo] = &[
    ThemeInfo {
        id: "default",
        palette: ThemePalette::default_theme,
        default: true,
    },
    ThemeInfo {
        id: "dark",
        palette: ThemePalette::dark,
        default: false,
    },
    ThemeInfo {
        id: "light",
        palette: ThemePalette::light,
        default: false,
    },
    ThemeInfo {
        id: "high-contrast",
        palette: ThemePalette::high_contrast,
        default: false,
    },
];
pub(super) const FOOTER_FIELD_INFOS: &[FooterFieldInfo] = &[
    FooterFieldInfo {
        field: FooterField::Workspace,
        id: "workspace",
        default: true,
    },
    FooterFieldInfo {
        field: FooterField::WorkspacePath,
        id: "workspace_path",
        default: false,
    },
    FooterFieldInfo {
        field: FooterField::GitBranch,
        id: "git_branch",
        default: true,
    },
    FooterFieldInfo {
        field: FooterField::GitStatus,
        id: "git_status",
        default: true,
    },
    FooterFieldInfo {
        field: FooterField::DoctorStatus,
        id: "doctor_status",
        default: false,
    },
    FooterFieldInfo {
        field: FooterField::Worktrees,
        id: "worktrees",
        default: true,
    },
    FooterFieldInfo {
        field: FooterField::HarnessLimits,
        id: "harness_limits",
        default: true,
    },
    FooterFieldInfo {
        field: FooterField::View,
        id: "view",
        default: false,
    },
    FooterFieldInfo {
        field: FooterField::Workflow,
        id: "workflow",
        default: false,
    },
    FooterFieldInfo {
        field: FooterField::TaskStatus,
        id: "task_status",
        default: true,
    },
    FooterFieldInfo {
        field: FooterField::Harness,
        id: "harness",
        default: false,
    },
    FooterFieldInfo {
        field: FooterField::Model,
        id: "model",
        default: true,
    },
    FooterFieldInfo {
        field: FooterField::Message,
        id: "message",
        default: true,
    },
];

pub(super) fn effective_dashboard_max_age_hours(configured: Option<usize>) -> usize {
    configured.unwrap_or(DEFAULT_DASHBOARD_MAX_AGE_HOURS)
}

pub(super) fn effective_dashboard_tasks_mode(
    configured: Option<DashboardTasksMode>,
) -> DashboardTasksMode {
    configured.unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum IconMode {
    Nerd,
    Unicode,
    Ascii,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct IconModeInfo {
    pub(super) mode: IconMode,
    pub(super) id: &'static str,
    pub(super) default: bool,
}

impl Default for IconMode {
    fn default() -> Self {
        default_icon_mode()
    }
}

impl IconMode {
    #[cfg(test)]
    pub(super) fn from_id(id: &str) -> Option<Self> {
        ICON_MODE_INFOS
            .iter()
            .find_map(|info| (info.id == id).then_some(info.mode))
    }

    #[cfg(test)]
    pub(super) fn id(self) -> &'static str {
        self.info().id
    }

    #[cfg(test)]
    fn info(self) -> &'static IconModeInfo {
        ICON_MODE_INFOS
            .iter()
            .find(|info| info.mode == self)
            .expect("all icon modes have ids")
    }
}

pub(super) fn default_icon_mode() -> IconMode {
    default_icon_info().mode
}

fn default_icon_info() -> &'static IconModeInfo {
    ICON_MODE_INFOS
        .iter()
        .find(|info| info.default)
        .expect("one icon mode is marked default")
}

pub(super) fn default_label_definitions() -> Vec<ConfiguredLabel<Color>> {
    tui_document::DEFAULT_LABEL_DEFINITIONS
        .into_iter()
        .map(|(name, color)| ConfiguredLabel::new(name, color_from_value(color)))
        .collect()
}

pub(super) fn configured_label_from_validated(
    label: tui_document::ValidatedLabelDefinition,
) -> ConfiguredLabel<Color> {
    ConfiguredLabel {
        name: label.name,
        color: color_from_value(label.color),
        remote_name: label.remote_name,
        description: label.description,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TuiConfig {
    pub(super) project_tests_pending: bool,
    pub(super) footer: FooterConfig,
    pub(super) model_images: ModelImages,
    pub(super) icon_mode: IconMode,
    pub(super) theme_id: String,
    pub(super) theme_id_enum: ThemeId,
    pub(super) color_overrides: BTreeMap<ColorToken, ColorValue>,
    pub(super) theme: ThemePalette,
    pub(super) composer: ComposerConfig,
    pub(super) panes: PaneConfig,
    pub(super) tasks: TaskConfig,
    pub(super) git: GitConfig,
    pub(super) labels: Vec<ConfiguredLabel<Color>>,
    pub(super) github: GitHubSettings,
    pub(super) workflow_overrides: WorkflowOverrides,
    pub(super) workflow_git_delivery: WorkflowGitDelivery,
    pub(super) chat_default_mode_approval: ApprovalPolicy,
    pub(super) onboarding: OnboardingConfig,
}

impl Default for TuiConfig {
    fn default() -> Self {
        Self {
            footer: FooterConfig::default(),
            model_images: ModelImages::default(),
            icon_mode: IconMode::default(),
            theme_id: default_theme_id().to_owned(),
            theme_id_enum: ThemeId::Default,
            color_overrides: BTreeMap::new(),
            theme: default_theme_palette(),
            composer: ComposerConfig::default(),
            panes: PaneConfig::default(),
            tasks: TaskConfig::default(),
            git: GitConfig::default(),
            labels: default_label_definitions(),
            github: GitHubSettings::default(),
            workflow_overrides: WorkflowOverrides::default(),
            workflow_git_delivery: WorkflowGitDelivery::default(),
            chat_default_mode_approval: ApprovalPolicy::FullAccess,
            project_tests_pending: false,
            onboarding: OnboardingConfig::default(),
        }
    }
}

impl TuiConfig {
    pub(super) fn invalid_config_fallback() -> Self {
        Self {
            git: GitConfig {
                remote_push_after_task_delivery: false,
                pr_ui_preview: true,
            },
            ..Self::default()
        }
    }
}

pub(super) type WorkflowOverrides = BTreeMap<String, BTreeMap<String, WorkflowNodeOverride>>;
pub(super) type WorkflowGitDelivery = BTreeMap<String, TaskDeliveryOptions>;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct WorkflowNodeOverride {
    pub(super) role_selection: Option<crate::task_options::RoleSelection>,
    pub(super) follow_opencode_role: bool,
    pub(super) remembered_opencode: Option<crate::harness_config::OpenCodeSelection>,
    pub(super) harness: Option<HarnessKind>,
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
    pub(super) codex_service_tier: Option<CodexServiceTierOverride>,
    pub(super) approval_policy: Option<ApprovalPolicy>,
    pub(super) skill: Option<StepSkillOverride>,
    pub(super) commands: Option<Vec<Vec<String>>>,
    pub(super) automation: Option<StepAutomationMode>,
}

impl WorkflowNodeOverride {
    pub(super) fn select_opencode(
        &mut self,
        selection: Option<crate::harness_config::OpenCodeSelection>,
    ) {
        self.harness = Some(HarnessKind::OpenCode);
        self.codex_service_tier = None;
        self.follow_opencode_role = selection.is_none();
        self.model = selection.as_ref().map(|s| s.model.clone());
        self.effort = selection.as_ref().and_then(|s| s.effort.clone());
        self.remembered_opencode = selection;
    }

    pub(super) fn has_harness_override(&self) -> bool {
        self.role_selection.is_some()
            || self.harness.is_some()
            || self.model.is_some()
            || self.effort.is_some()
            || self.codex_service_tier.is_some()
            || self.approval_policy.is_some()
            || self.skill.is_some()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.remembered_opencode.is_none()
            && !self.has_harness_override()
            && self.commands.is_none()
            && self.automation.is_none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PaneConfig {
    pub(super) max_auto_open: usize,
}

impl Default for PaneConfig {
    fn default() -> Self {
        Self {
            max_auto_open: DEFAULT_MAX_AUTO_OPEN_PANES,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct TaskConfig {
    pub(super) max_active: Option<usize>,
    pub(super) dashboard_max_age_hours: Option<usize>,
    pub(super) dashboard_tasks: Option<DashboardTasksMode>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct OnboardingConfig {
    pub(super) model_preset: crate::harness_config::ModelPreset,
    pub(super) completed_version: Option<u32>,
    pub(super) completed_at: Option<String>,
    pub(super) skipped: bool,
}

impl OnboardingConfig {
    pub(super) fn completed_v1(&self) -> bool {
        self.completed_version == Some(ONBOARDING_VERSION)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ReviewFocusColors {
    pub(super) background: Color,
    pub(super) text: Color,
    pub(super) high: Color,
    pub(super) medium: Color,
    pub(super) low: Color,
}

impl From<ReviewFocusColorsSpec> for ReviewFocusColors {
    fn from(spec: ReviewFocusColorsSpec) -> Self {
        Self {
            background: color_from_value(spec.background),
            text: color_from_value(spec.text),
            high: color_from_value(spec.high),
            medium: color_from_value(spec.medium),
            low: color_from_value(spec.low),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ThemePalette {
    pub(super) background: Color,
    pub(super) markdown_accent: Color,
    pub(super) markdown_renamed: Color,
    pub(super) markdown_warning: Color,
    pub(super) markdown_link: Color,
    pub(super) markdown_light_syntax: bool,
    pub(super) diff_add_tint: DiffTint,
    pub(super) diff_delete_tint: DiffTint,
    pub(super) text: Color,
    pub(super) muted: Color,
    pub(super) activity_summary: Color,
    pub(super) border: Color,
    pub(super) separator: Color,
    pub(super) accent: Color,
    pub(super) composer_bg: Color,
    pub(super) composer_hint: Color,
    pub(super) footer_bg: Color,
    pub(super) selection_fg: Color,
    pub(super) selection_bg: Color,
    pub(super) review_focus: ReviewFocusColors,
    pub(super) success: Color,
    pub(super) warning: Color,
    pub(super) error: Color,
    pub(super) renamed: Color,
    pub(super) skipped: Color,
    pub(super) diff_row_tint_percent: u16,
    pub(super) diff_add_bg: Color,
    pub(super) diff_modify_bg: Color,
    pub(super) diff_delete_bg: Color,
}

impl Default for ThemePalette {
    fn default() -> Self {
        default_theme_palette()
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ThemeInfo {
    pub(super) id: &'static str,
    pub(super) palette: fn() -> ThemePalette,
    pub(super) default: bool,
}

impl From<ThemeSpec> for ThemePalette {
    fn from(spec: ThemeSpec) -> Self {
        Self::from_spec(spec)
    }
}

impl ThemePalette {
    pub(super) fn from_spec(spec: ThemeSpec) -> Self {
        Self {
            background: color_from_value(spec.background),
            markdown_accent: color_from_value(spec.markdown_accent),
            markdown_renamed: color_from_value(spec.markdown_renamed),
            markdown_warning: color_from_value(spec.markdown_warning),
            markdown_link: color_from_value(spec.markdown_link),
            markdown_light_syntax: spec.markdown_light_syntax,
            diff_add_tint: spec.diff_add_tint,
            diff_delete_tint: spec.diff_delete_tint,
            text: color_from_value(spec.text),
            muted: color_from_value(spec.muted),
            activity_summary: color_from_value(spec.activity_summary),
            border: color_from_value(spec.border),
            separator: color_from_value(spec.separator),
            accent: color_from_value(spec.accent),
            composer_bg: color_from_value(spec.composer_bg),
            composer_hint: color_from_value(spec.composer_hint),
            footer_bg: color_from_value(spec.footer_bg),
            selection_fg: color_from_value(spec.selection_fg),
            selection_bg: color_from_value(spec.selection_bg),
            review_focus: spec.review_focus.into(),
            success: color_from_value(spec.success),
            warning: color_from_value(spec.warning),
            error: color_from_value(spec.error),
            renamed: color_from_value(spec.renamed),
            skipped: color_from_value(spec.skipped),
            diff_row_tint_percent: spec.diff_row_tint_percent,
            diff_add_bg: color_from_value(spec.diff_add_bg),
            diff_modify_bg: color_from_value(spec.diff_modify_bg),
            diff_delete_bg: color_from_value(spec.diff_delete_bg),
        }
    }

    #[cfg(test)]
    pub(super) fn from_id(id: &str) -> Option<Self> {
        THEME_INFOS
            .iter()
            .find_map(|info| (info.id == id).then_some((info.palette)()))
    }

    #[allow(dead_code)] // Used by tests and retained for Wave 1/2 ThemeId -> ThemePalette callers.
    pub(super) fn from_theme_id(theme: ThemeId) -> Self {
        Self::from_spec(ThemeSpec::from_theme_id(theme))
    }

    pub(super) fn surface_style(self) -> Style {
        Style::default().fg(self.text).bg(self.background)
    }

    pub(super) fn default_theme() -> Self {
        Self::from_spec(ThemeSpec::default_theme())
    }

    pub(super) fn dark() -> Self {
        Self::from_spec(ThemeSpec::dark())
    }

    pub(super) fn light() -> Self {
        Self::from_spec(ThemeSpec::light())
    }

    pub(super) fn high_contrast() -> Self {
        Self::from_spec(ThemeSpec::high_contrast())
    }

    pub(super) fn text_style(self) -> Style {
        Style::default().fg(self.text)
    }

    pub(super) fn muted_style(self) -> Style {
        Style::default().fg(self.muted)
    }

    pub(super) fn border_style(self) -> Style {
        Style::default().fg(self.border)
    }

    pub(super) fn focus_border_style(self) -> Style {
        Style::default().fg(self.accent)
    }

    pub(super) fn selection_style(self) -> Style {
        Style::default()
            .fg(self.selection_fg)
            .bg(self.selection_bg)
            .add_modifier(Modifier::BOLD)
    }

    pub(super) fn composer_style(self) -> Style {
        Style::default().fg(self.text).bg(self.composer_bg)
    }

    pub(super) fn composer_hint_style(self) -> Style {
        Style::default().fg(self.composer_hint).bg(self.composer_bg)
    }

    pub(super) fn composer_accent_style(self) -> Style {
        Style::default().fg(self.accent).bg(self.composer_bg)
    }
}

pub(super) fn default_theme_id() -> &'static str {
    default_theme_info().id
}

pub(super) fn default_theme_palette() -> ThemePalette {
    (default_theme_info().palette)()
}

fn default_theme_info() -> &'static ThemeInfo {
    THEME_INFOS
        .iter()
        .find(|info| info.default)
        .expect("one theme is marked default")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FooterConfig {
    pub(super) fields: Vec<FooterField>,
    pub(super) right_fields: Vec<FooterField>,
    pub(super) model_label: Option<String>,
}

impl Default for FooterConfig {
    fn default() -> Self {
        Self {
            fields: default_footer_fields(),
            right_fields: default_footer_right_fields(),
            model_label: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FooterFieldInfo {
    pub(super) field: FooterField,
    pub(super) id: &'static str,
    pub(super) default: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FooterField {
    Workspace,
    WorkspacePath,
    GitBranch,
    GitStatus,
    DoctorStatus,
    View,
    Workflow,
    Worktrees,
    HarnessLimits,
    TaskStatus,
    Harness,
    Model,
    Message,
}

impl FooterField {
    #[cfg(test)]
    pub(super) fn from_id(id: &str) -> Option<Self> {
        if id == "run_status" {
            return Some(Self::TaskStatus);
        }
        FOOTER_FIELD_INFOS
            .iter()
            .find_map(|info| (info.id == id).then_some(info.field))
    }

    #[cfg(test)]
    pub(super) fn id(self) -> &'static str {
        FOOTER_FIELD_INFOS
            .iter()
            .find_map(|info| (info.field == self).then_some(info.id))
            .expect("all footer fields have ids")
    }
}

pub(super) fn default_footer_fields() -> Vec<FooterField> {
    FOOTER_FIELD_INFOS
        .iter()
        .filter_map(|info| {
            (info.default
                && !matches!(
                    info.field,
                    FooterField::Worktrees | FooterField::HarnessLimits
                ))
            .then_some(info.field)
        })
        .collect()
}

pub(super) fn default_footer_right_fields() -> Vec<FooterField> {
    vec![FooterField::Worktrees, FooterField::HarnessLimits]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FooterTone {
    Muted,
    Accent,
    Success,
    Warning,
    Error,
}

impl From<FooterTone> for SemanticTone {
    fn from(tone: FooterTone) -> Self {
        match tone {
            FooterTone::Muted => Self::Muted,
            FooterTone::Accent => Self::Accent,
            FooterTone::Success => Self::Success,
            FooterTone::Warning => Self::Warning,
            FooterTone::Error => Self::Error,
        }
    }
}

impl ThemePalette {
    pub(super) fn tone_color(self, tone: FooterTone) -> Color {
        match tone {
            FooterTone::Muted => self.muted,
            FooterTone::Accent => self.accent,
            FooterTone::Success => self.success,
            FooterTone::Warning => self.warning,
            FooterTone::Error => self.error,
        }
    }

    pub(super) fn footer_style(self, tone: FooterTone) -> Style {
        Style::default()
            .fg(self.tone_color(tone))
            .bg(self.footer_bg)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TuiState {
    #[serde(default)]
    pub(super) side_panel_visible: Option<bool>,
    #[serde(default)]
    pub(super) side_panel_auto_hidden: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) side_panel_override: Option<bool>,
    #[serde(default)]
    pub(super) active_side_panel: Option<String>,
    #[serde(default)]
    pub(super) side_panel_width: Option<u16>,
    #[serde(default)]
    pub(super) focus_pane: Option<String>,
    #[serde(default)]
    pub(super) active_pane_id: Option<u64>,
    #[serde(default)]
    pub(super) active_tab_id: Option<u64>,
    #[serde(default)]
    pub(super) next_tab_id: Option<u64>,
    #[serde(default)]
    pub(super) next_pane_id: Option<u64>,
    #[serde(default)]
    pub(super) explorer_expanded_paths: Vec<String>,
    #[serde(default)]
    pub(super) explorer_selected_path: Option<String>,
    #[serde(default)]
    pub(super) explorer_selected_row: Option<usize>,
    #[serde(default)]
    pub(super) git_panel_focus: Option<String>,
    #[serde(default)]
    pub(super) git_selected_line: Option<usize>,
    #[serde(default)]
    pub(super) git_history_selected_line: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) history_selection: Option<HistorySelection>,
    #[serde(default)]
    pub(super) git_history_scroll: Option<usize>,
    #[serde(default)]
    pub(super) git_history_expanded_commit: Option<String>,
    #[serde(default)]
    pub(super) git_history_height_percent: Option<u16>,
    #[serde(default)]
    pub(super) charts: ChartsFilterState,
    #[serde(default)]
    pub(super) backlog_selected_line: Option<usize>,
    #[serde(default)]
    pub(super) backlog_scroll: Option<usize>,
    #[serde(default)]
    pub(super) tabs: Vec<WorkspaceTabState>,
    #[serde(default)]
    pub(super) pane_tree: Option<WorkspacePaneNode>,
    #[serde(default)]
    pub(super) prompt_history: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct WorkspaceTabState {
    pub(super) id: u64,
    #[serde(flatten)]
    pub(super) kind: WorkspaceTabKindState,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum WorkspaceTabKindState {
    Chat {
        session_id: Uuid,
        #[serde(default)]
        scroll: usize,
        #[serde(default = "default_true")]
        follow_tail: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        section: Option<usize>,
    },
    Ask {
        task_id: Uuid,
        sequence: u32,
        #[serde(default)]
        scroll: usize,
        #[serde(default = "default_true")]
        follow_tail: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        section: Option<usize>,
    },
    Core {
        view: String,
    },
    File {
        path: String,
        #[serde(default)]
        view_mode: Option<String>,
        #[serde(default)]
        scroll: usize,
        #[serde(default)]
        horizontal_scroll: usize,
    },
    BacklogDetail {
        item_id: Uuid,
        #[serde(default)]
        scroll: usize,
    },
    UiPreview {
        preview_id: Uuid,
        #[serde(default)]
        selected_change: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        zoom: Option<String>,
    },
    GitDiff {
        target: WorkspaceGitDiffTargetState,
        layout_mode: String,
        collapse_unchanged: bool,
        cursor_anchor: Option<GitDiffAnchor>,
        viewport_anchor: Option<GitDiffAnchor>,
    },
    Task {
        task_id: Uuid,
        #[serde(default)]
        scroll: usize,
        #[serde(default)]
        output_scroll: usize,
        #[serde(default)]
        output_focus: Option<String>,
        #[serde(default)]
        selected_output: usize,
        #[serde(default)]
        selected_output_key: Option<WorkspaceTaskOutputSelectionKey>,
        #[serde(default)]
        expanded_output_steps: BTreeSet<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        history: Option<HistoryPosition>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "target", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum WorkspaceGitDiffTargetState {
    Worktree {
        path: String,
        #[serde(default)]
        old_path: Option<String>,
        status: String,
    },
    CommitFile {
        commit: String,
        short_commit: String,
        #[serde(default)]
        parent: Option<String>,
        #[serde(default)]
        parent_short: Option<String>,
        path: String,
        #[serde(default)]
        old_path: Option<String>,
        status: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct HistoryPosition {
    pub(super) selected: u32,
    pub(super) top: u32,
    pub(super) line: usize,
    pub(super) column: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum WorkspaceTaskOutputSelectionKey {
    Folder { key: String },
    File { path: String },
    LiveTranscript { step_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum WorkspacePaneNode {
    Leaf {
        id: u64,
        #[serde(default)]
        tab_ids: Vec<u64>,
        #[serde(default)]
        active: usize,
        #[serde(default)]
        tab_scroll: usize,
    },
    Split {
        axis: String,
        first: Box<WorkspacePaneNode>,
        second: Box<WorkspacePaneNode>,
    },
}

/// Give Replan its independent Manual default before a workflow save when it
/// has no saved choice yet (for example a fresh workspace whose first edit
/// sets Plan to Auto).
pub(super) fn ensure_replan_manual_automation(overrides: &mut WorkflowOverrides) {
    let steps = overrides
        .entry(crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID.to_owned())
        .or_default();
    let node = steps.entry("replan".to_owned()).or_default();
    node.automation.get_or_insert(StepAutomationMode::Manual);
}

pub(super) fn load_tui_config(base: &Utf8Path) -> (TuiConfig, Option<String>) {
    let (config, warning, _) = load_startup_tui_config(base, false);
    (config, warning)
}

/// Keep migration failures separate from invalid configuration so live
/// automation can still use a valid document after a failed write.
pub(super) fn load_startup_tui_config(
    base: &Utf8Path,
    migrate: bool,
) -> (TuiConfig, Option<String>, Option<String>) {
    let path = tui_config_path(base);
    let mut document = tui_document::read_strict(base);
    let mut migration_warning = None;
    if migrate && matches!(&document, Ok(Some(doc)) if doc.replan_automation_needs_migration) {
        if let Err(error) = tui_document::migrate_replan_automation_if_missing(base) {
            migration_warning = Some(format!(
                "Replan automation migration failed for {path}: {error:#}"
            ));
        }
        // The migration rechecks the file and may have found an intervening edit.
        document = tui_document::read_strict(base);
    }
    let (config, warning) = match document {
        Ok(Some(document)) => (tui_config_from_document(document), None),
        Ok(None) => (TuiConfig::default(), None),
        Err(error) => (
            TuiConfig::invalid_config_fallback(),
            Some(format!("TUI config ignored at {path}: {error}")),
        ),
    };
    (config, warning, migration_warning)
}

#[cfg(test)]
pub(super) fn parse_tui_config(text: &str) -> Result<TuiConfig> {
    Ok(tui_config_from_document(
        tui_document::parse_and_validate_strict(text)?,
    ))
}

fn tui_config_from_document(document: ValidatedTuiDocument) -> TuiConfig {
    let footer = document
        .footer
        .map_or_else(FooterConfig::default, |footer| FooterConfig {
            fields: footer
                .fields
                .map(|fields| fields.into_iter().map(footer_field_from_id).collect())
                .unwrap_or_else(default_footer_fields),
            right_fields: footer
                .right_fields
                .map(|fields| fields.into_iter().map(footer_field_from_id).collect())
                .unwrap_or_default(),
            model_label: footer.model_label,
        });
    let icon_mode = document
        .icons
        .map_or_else(IconMode::default, |mode| match mode {
            IconModeId::Nerd => IconMode::Nerd,
            IconModeId::Unicode => IconMode::Unicode,
            IconModeId::Ascii => IconMode::Ascii,
        });
    let theme_id_enum = document.theme.unwrap_or(ThemeId::Default);
    let theme_id = theme_id_enum.id().to_owned();
    let color_overrides = document.colors;
    let theme = resolve_theme_palette(theme_id_enum, &color_overrides);
    let composer = document
        .composer
        .map_or_else(ComposerConfig::default, |composer| ComposerConfig {
            mode: match composer.mode {
                ComposerModeId::Workflow => ComposerMode::Workflow,
                ComposerModeId::Interactive => ComposerMode::Interactive,
            },
            workflow_id: composer.workflow,
            interactive_harness: interactive_harness_from_id(composer.interactive_harness),
            interactive_preset: match composer.interactive_preset {
                InteractivePresetId::Default => InteractivePreset::Default,
                InteractivePresetId::Plan => InteractivePreset::Plan,
                InteractivePresetId::Review => InteractivePreset::Default,
            },
            targets: composer
                .targets
                .into_iter()
                .map(|(harness, target)| {
                    (
                        interactive_harness_from_id(harness),
                        ComposerTargetConfig {
                            agent_selection: Default::default(),
                            model: target.model,
                            effort: target.effort,
                            codex_service_tier: target.codex_service_tier,
                            model_presets: target.model_presets,
                        },
                    )
                })
                .collect(),
            role_overrides: BTreeMap::new(),
        });
    let labels = document
        .labels
        .map_or_else(default_label_definitions, |labels| {
            labels
                .into_iter()
                .map(configured_label_from_validated)
                .collect()
        });
    let connectors = ConnectorConfig::from(document.connectors)
        .normalized()
        .expect("strictly validated connectors normalize");
    let github = github_settings_from_connector_config(connectors)
        .expect("strictly validated connectors project to GitHub settings");
    let workflow_overrides = document
        .workflow_overrides
        .into_iter()
        .map(|(workflow_id, steps)| {
            (
                workflow_id,
                steps
                    .into_iter()
                    .map(|(step_id, node)| {
                        (
                            step_id,
                            WorkflowNodeOverride {
                                role_selection: node.role_selection,
                                follow_opencode_role: node.follow_opencode_role,
                                remembered_opencode: node.remembered_opencode,
                                harness: node.harness,
                                model: node.model,
                                effort: node.effort,
                                codex_service_tier: node.codex_service_tier,
                                approval_policy: node.approval_policy,
                                skill: node.skill,
                                commands: node.commands,
                                automation: node.automation,
                            },
                        )
                    })
                    .collect(),
            )
        })
        .collect();
    TuiConfig {
        footer,
        icon_mode,
        model_images: document.model_images,
        theme_id,
        theme_id_enum,
        color_overrides,
        theme,
        composer,
        panes: PaneConfig {
            max_auto_open: document.max_auto_open_panes,
        },
        tasks: TaskConfig {
            max_active: document.max_active_tasks,
            dashboard_max_age_hours: document.dashboard_max_age_hours,
            dashboard_tasks: document.dashboard_tasks,
        },
        git: document.git,
        labels,
        github,
        workflow_overrides,
        workflow_git_delivery: document.workflow_git_delivery,
        chat_default_mode_approval: document.chat_default_mode_approval,
        project_tests_pending: document.onboarding.project_tests_pending,
        onboarding: OnboardingConfig {
            model_preset: document.onboarding.model_preset,
            completed_version: document.onboarding.completed_version,
            completed_at: document.onboarding.completed_at,
            skipped: document.onboarding.skipped,
        },
    }
}

fn footer_field_from_id(field: FooterFieldId) -> FooterField {
    match field {
        FooterFieldId::Workspace => FooterField::Workspace,
        FooterFieldId::WorkspacePath => FooterField::WorkspacePath,
        FooterFieldId::GitBranch => FooterField::GitBranch,
        FooterFieldId::GitStatus => FooterField::GitStatus,
        FooterFieldId::DoctorStatus => FooterField::DoctorStatus,
        FooterFieldId::Worktrees => FooterField::Worktrees,
        FooterFieldId::HarnessLimits => FooterField::HarnessLimits,
        FooterFieldId::View => FooterField::View,
        FooterFieldId::Workflow => FooterField::Workflow,
        FooterFieldId::TaskStatus => FooterField::TaskStatus,
        FooterFieldId::Harness => FooterField::Harness,
        FooterFieldId::Model => FooterField::Model,
        FooterFieldId::Message => FooterField::Message,
    }
}

fn interactive_harness_from_id(harness: InteractiveHarnessId) -> InteractiveHarness {
    match harness {
        InteractiveHarnessId::Codex => InteractiveHarness::Codex,
        InteractiveHarnessId::Antigravity => InteractiveHarness::Antigravity,
        InteractiveHarnessId::OpenCode => InteractiveHarness::OpenCode,
        InteractiveHarnessId::Claude => InteractiveHarness::Claude,
        InteractiveHarnessId::Copilot => InteractiveHarness::Copilot,
        InteractiveHarnessId::Muse => InteractiveHarness::Muse,
    }
}

pub(super) fn color_from_value(value: ColorValue) -> Color {
    match value {
        ColorValue::Reset => Color::Reset,
        ColorValue::Black => Color::Black,
        ColorValue::Red => Color::Red,
        ColorValue::Green => Color::Green,
        ColorValue::Yellow => Color::Yellow,
        ColorValue::Blue => Color::Blue,
        ColorValue::Magenta => Color::Magenta,
        ColorValue::Cyan => Color::Cyan,
        ColorValue::Gray => Color::Gray,
        ColorValue::DarkGray => Color::DarkGray,
        ColorValue::LightRed => Color::LightRed,
        ColorValue::LightGreen => Color::LightGreen,
        ColorValue::LightYellow => Color::LightYellow,
        ColorValue::LightBlue => Color::LightBlue,
        ColorValue::LightMagenta => Color::LightMagenta,
        ColorValue::LightCyan => Color::LightCyan,
        ColorValue::White => Color::White,
        ColorValue::Rgb(red, green, blue) => Color::Rgb(red, green, blue),
    }
}

#[allow(dead_code)] // Wave 1/2 TUI rendering bridges ui_model::TextStyle via this helper.
pub(super) fn style_to_ratatui(style: TextStyle) -> Style {
    let mut out = Style::default();
    if let Some(fg) = style.fg {
        out = out.fg(color_from_value(fg));
    }
    if let Some(bg) = style.bg {
        out = out.bg(color_from_value(bg));
    }
    let mut modifiers = Modifier::empty();
    if style.modifiers.contains(TextModifiers::BOLD) {
        modifiers |= Modifier::BOLD;
    }
    if style.modifiers.contains(TextModifiers::DIM) {
        modifiers |= Modifier::DIM;
    }
    if style.modifiers.contains(TextModifiers::ITALIC) {
        modifiers |= Modifier::ITALIC;
    }
    if style.modifiers.contains(TextModifiers::UNDERLINED) {
        modifiers |= Modifier::UNDERLINED;
    }
    if style.modifiers.contains(TextModifiers::REVERSED) {
        modifiers |= Modifier::REVERSED;
    }
    if style.modifiers.contains(TextModifiers::CROSSED_OUT) {
        modifiers |= Modifier::CROSSED_OUT;
    }
    if !modifiers.is_empty() {
        out = out.add_modifier(modifiers);
    }
    out
}

#[allow(dead_code)] // Wave 1/2 TUI rendering bridges ui_model::StyledSpan via this helper.
pub(super) fn span_to_ratatui(span: StyledSpan) -> Span<'static> {
    Span::styled(span.content, style_to_ratatui(span.style))
}

#[allow(dead_code)] // Wave 1/2 TUI rendering bridges ui_model::StyledLine via this helper.
pub(super) fn line_to_ratatui(line: StyledLine) -> Line<'static> {
    Line::from(
        line.spans
            .into_iter()
            .map(span_to_ratatui)
            .collect::<Vec<_>>(),
    )
    .style(style_to_ratatui(line.style))
}

#[allow(dead_code)] // Wave 1/2 TUI rendering bridges ui_model::StyledText via this helper.
pub(super) fn text_to_ratatui(text: StyledText) -> Text<'static> {
    Text::from(
        text.lines
            .into_iter()
            .map(line_to_ratatui)
            .collect::<Vec<_>>(),
    )
    .style(style_to_ratatui(text.style))
}

fn color_value_from_color(color: Color) -> ColorValue {
    match color {
        Color::Reset | Color::Indexed(_) => ColorValue::Reset,
        Color::Black => ColorValue::Black,
        Color::Red => ColorValue::Red,
        Color::Green => ColorValue::Green,
        Color::Yellow => ColorValue::Yellow,
        Color::Blue => ColorValue::Blue,
        Color::Magenta => ColorValue::Magenta,
        Color::Cyan => ColorValue::Cyan,
        Color::Gray => ColorValue::Gray,
        Color::DarkGray => ColorValue::DarkGray,
        Color::LightRed => ColorValue::LightRed,
        Color::LightGreen => ColorValue::LightGreen,
        Color::LightYellow => ColorValue::LightYellow,
        Color::LightBlue => ColorValue::LightBlue,
        Color::LightMagenta => ColorValue::LightMagenta,
        Color::LightCyan => ColorValue::LightCyan,
        Color::White => ColorValue::White,
        Color::Rgb(red, green, blue) => ColorValue::Rgb(red, green, blue),
    }
}

pub(super) fn resolve_theme_palette(
    theme: ThemeId,
    overrides: &BTreeMap<ColorToken, ColorValue>,
) -> ThemePalette {
    ThemePalette::from_spec(ThemeSpec::resolve(theme, overrides))
}

pub(super) fn parse_config_color(value: &str) -> Result<Color> {
    tui_document::ColorValue::parse(value).map(color_from_value)
}

pub(super) fn load_tui_state(base: &Utf8Path) -> (TuiState, Option<String>) {
    let path = tui_state_path(base);
    let text = match read_optional_tui_file(&path, "TUI state") {
        Ok(Some(text)) => text,
        Ok(None) => return (TuiState::default(), None),
        Err(warning) => return (TuiState::default(), Some(warning)),
    };
    match serde_json::from_str(&text).and_then(|state| {
        validate_tui_state_shape(&state).map_err(serde::de::Error::custom)?;
        Ok(state)
    }) {
        Ok(state) => (state, None),
        Err(error) => (
            TuiState::default(),
            Some(format!("TUI state ignored at {path}: {error}")),
        ),
    }
}

fn read_optional_tui_file(
    path: &Utf8Path,
    label: &str,
) -> std::result::Result<Option<String>, String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{label} ignored at {path}: {error}")),
    }
}

pub(super) fn save_tui_state(base: &Utf8Path, state: TuiState) -> Result<()> {
    crate::tui::projections::record_projection_load();
    let path = ensure_tui_file_path(tui_state_path(base))?;
    write_json(path, &state)
}

pub(super) fn save_tui_composer_config(base: &Utf8Path, composer: &ComposerConfig) -> Result<()> {
    tui_document::update_composer(base, composer_config_value(composer))
}

pub(super) fn save_tui_workflow_overrides_config(
    base: &Utf8Path,
    overrides: &WorkflowOverrides,
) -> Result<()> {
    tui_document::update_workflow_overrides(
        base,
        (!overrides.is_empty()).then(|| workflow_overrides_config_value(overrides)),
    )
}

pub(super) fn save_tui_workflow_git_delivery_config(
    base: &Utf8Path,
    delivery: &WorkflowGitDelivery,
) -> Result<()> {
    tui_document::update_workflow_git_delivery(
        base,
        (!delivery.is_empty()).then(|| workflow_git_delivery_config_value(delivery)),
    )
}

pub(super) fn save_tui_onboarding_marker_config(
    base: &Utf8Path,
    skipped: bool,
    completed_at: &str,
) -> Result<()> {
    tui_document::update_onboarding_marker(base, ONBOARDING_VERSION, skipped, completed_at)
}

pub(super) fn save_tui_project_setup_config(
    base: &Utf8Path,
    completed_at: &str,
    overrides: &WorkflowOverrides,
    git: GitConfig,
    connectors: Option<serde_json::Value>,
) -> Result<()> {
    tui_document::update_project_setup_apply(
        base,
        ONBOARDING_VERSION,
        completed_at,
        workflow_overrides_config_value(overrides),
        git_config_value(git),
        connectors,
    )
}

pub(super) fn save_tui_onboarding_apply_config(
    base: &Utf8Path,
    onboarding: OnboardingConfig,
    overrides: &WorkflowOverrides,
    git: GitConfig,
    connectors: Option<serde_json::Value>,
    max_active: Option<usize>,
    chat_default_mode_approval: ApprovalPolicy,
) -> Result<()> {
    tui_document::update_onboarding_apply(
        base,
        onboarding_config_value(onboarding),
        (!overrides.is_empty()).then(|| workflow_overrides_config_value(overrides)),
        git_config_value(git),
        connectors,
        max_active,
        chat_default_mode_approval,
    )
}

pub(super) fn save_tui_chat_default_mode_approval_config(
    base: &Utf8Path,
    policy: ApprovalPolicy,
) -> Result<()> {
    tui_document::update_chat_default_mode_approval(base, policy)
}

pub(super) fn save_tui_task_config(base: &Utf8Path, tasks: TaskConfig) -> Result<()> {
    tui_document::update_tasks(base, task_config_value(tasks))
}

pub(super) fn save_tui_git_config(base: &Utf8Path, git: GitConfig) -> Result<()> {
    tui_document::update_git(base, git_config_value(git))
}

pub(super) fn save_tui_theme_config(base: &Utf8Path, theme: ThemeId) -> Result<()> {
    tui_document::update_theme(base, theme)
}

pub(super) fn save_tui_label_definitions_config(
    base: &Utf8Path,
    labels: &[ConfiguredLabel<Color>],
) -> Result<()> {
    let validated: Vec<_> = labels
        .iter()
        .map(|definition| tui_document::ValidatedLabelDefinition {
            name: definition.name.clone(),
            color: color_value_from_color(definition.color),
            remote_name: definition.remote_name.clone(),
            description: definition.description.clone(),
        })
        .collect();
    tui_document::update_labels(base, tui_document::label_definitions_to_json(&validated))
}

fn git_config_value(git: GitConfig) -> serde_json::Value {
    serde_json::json!({
        "remote_push_after_task_delivery": git.remote_push_after_task_delivery,
        "pr_ui_preview": git.pr_ui_preview,
    })
}

fn onboarding_config_value(onboarding: OnboardingConfig) -> serde_json::Value {
    let mut value = serde_json::Map::new();
    if let Some(completed_version) = onboarding.completed_version {
        value.insert("completed_version".to_owned(), completed_version.into());
    }
    if let Some(completed_at) = onboarding.completed_at {
        value.insert("completed_at".to_owned(), completed_at.into());
    }
    value.insert(
        "model_preset".into(),
        serde_json::json!(onboarding.model_preset),
    );
    value.insert("skipped".to_owned(), onboarding.skipped.into());
    serde_json::Value::Object(value)
}

fn task_config_value(tasks: TaskConfig) -> serde_json::Value {
    let mut value = serde_json::Map::new();
    if let Some(max_active) = tasks.max_active {
        value.insert("max_active".to_owned(), max_active.into());
    }
    if let Some(max_age) = tasks.dashboard_max_age_hours {
        value.insert("dashboard_max_age_hours".to_owned(), max_age.into());
    }
    if let Some(mode) = tasks.dashboard_tasks {
        value.insert("dashboard_tasks".to_owned(), serde_json::json!(mode));
    }
    serde_json::Value::Object(value)
}

pub(super) fn config_color_value(color: Color) -> String {
    color_value_from_color(color).config_value()
}

pub fn tui_config_path(base: &Utf8Path) -> Utf8PathBuf {
    tui_document::tui_config_path(base)
}

pub fn tui_state_path(base: &Utf8Path) -> Utf8PathBuf {
    forgra_root(base).join(TUI_STATE_FILE)
}

fn ensure_tui_file_path(path: Utf8PathBuf) -> Result<Utf8PathBuf> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow!("TUI file path has no parent: {path}"))?;
    fs::create_dir_all(parent)?;
    Ok(path)
}

fn composer_config_value(composer: &ComposerConfig) -> serde_json::Value {
    let mut targets = serde_json::Map::new();
    for (harness, config) in &composer.targets {
        let mut target = serde_json::Map::new();
        if let Some(model) = &config.model {
            target.insert("model".to_owned(), serde_json::Value::String(model.clone()));
        }
        if let Some(effort) = &config.effort {
            target.insert(
                "effort".to_owned(),
                serde_json::Value::String(effort.clone()),
            );
        }
        if let Some(service_tier) = config.codex_service_tier {
            target.insert(
                "codex_service_tier".to_owned(),
                serde_json::to_value(service_tier).expect("Codex service-tier overrides serialize"),
            );
        }
        if !config.model_presets.is_empty() {
            target.insert(
                "model_presets".to_owned(),
                serde_json::Value::Array(
                    config
                        .model_presets
                        .iter()
                        .cloned()
                        .map(serde_json::Value::String)
                        .collect(),
                ),
            );
        }
        if !target.is_empty() {
            targets.insert(harness.id().to_owned(), serde_json::Value::Object(target));
        }
    }
    serde_json::json!({
        "mode": composer.mode.id(),
        "workflow": composer.workflow_id,
        "interactive_harness": composer.interactive_harness.id(),
        "interactive_preset": composer.interactive_preset.persistent().id(),
        "targets": targets,
    })
}

fn workflow_overrides_config_value(overrides: &WorkflowOverrides) -> serde_json::Value {
    let mut workflows = serde_json::Map::new();
    for (workflow_id, steps) in overrides {
        let mut step_values = serde_json::Map::new();
        for (step_id, override_config) in steps {
            if override_config.is_empty() {
                continue;
            }
            let mut value = serde_json::Map::new();
            if override_config.follow_opencode_role {
                value.insert("follow_opencode_role".into(), serde_json::json!(true));
            }
            if let Some(saved) = &override_config.remembered_opencode {
                value.insert("remembered_opencode".into(), serde_json::json!(saved));
            }
            if let Some(mode) = override_config.role_selection {
                value.insert("role_selection".into(), serde_json::json!(mode));
            }
            if let Some(harness) = override_config.harness {
                value.insert(
                    "harness".to_owned(),
                    serde_json::Value::String(harness.harness_id().to_owned()),
                );
            }
            if let Some(model) = &override_config.model {
                value.insert("model".to_owned(), serde_json::Value::String(model.clone()));
            }
            if let Some(effort) = &override_config.effort {
                value.insert(
                    "effort".to_owned(),
                    serde_json::Value::String(effort.clone()),
                );
            }
            if let Some(service_tier) = override_config.codex_service_tier {
                value.insert(
                    "codex_service_tier".to_owned(),
                    serde_json::to_value(service_tier)
                        .expect("Codex service-tier overrides serialize"),
                );
            }
            if let Some(approval_policy) = override_config.approval_policy {
                value.insert(
                    "approval_policy".to_owned(),
                    serde_json::Value::String(approval_policy.config_value().to_owned()),
                );
            }
            if let Some(skill) = &override_config.skill {
                value.insert(
                    "skill".to_owned(),
                    match skill {
                        StepSkillOverride::None => serde_json::Value::Null,
                        StepSkillOverride::Skill(skill) => serde_json::Value::String(skill.clone()),
                    },
                );
            }
            if let Some(commands) = &override_config.commands {
                value.insert("commands".to_owned(), serde_json::json!(commands));
            }
            if let Some(automation) = override_config.automation {
                value.insert("automation".to_owned(), serde_json::json!(automation));
            }
            if !value.is_empty() {
                step_values.insert(step_id.clone(), serde_json::Value::Object(value));
            }
        }
        if !step_values.is_empty() {
            workflows.insert(workflow_id.clone(), serde_json::Value::Object(step_values));
        }
    }
    serde_json::Value::Object(workflows)
}

fn workflow_git_delivery_config_value(delivery: &WorkflowGitDelivery) -> serde_json::Value {
    let mut workflows = serde_json::Map::new();
    for (workflow_id, options) in delivery {
        let options = options.normalized();
        workflows.insert(
            workflow_id.clone(),
            serde_json::json!({
                "branch_mode": options.branch_mode,
                "push": options.push,
                "pull_request": options.pull_request,
            }),
        );
    }
    serde_json::Value::Object(workflows)
}

pub(super) fn sanitize_side_panel_width(width: Option<u16>) -> u16 {
    width
        .unwrap_or(DEFAULT_SIDE_PANEL_WIDTH)
        .clamp(MIN_SIDE_PANEL_WIDTH, MAX_SIDE_PANEL_WIDTH)
}

pub(super) fn sanitize_git_history_height_percent(percent: Option<u16>) -> u16 {
    percent.unwrap_or(50).clamp(20, 80)
}

#[cfg(test)]
mod strict_config_tests {
    use super::*;

    #[test]
    fn retired_auto_triage_keys_are_rejected_without_rewrite() {
        assert!(
            parse_tui_config(r#"{"tasks":{"auto_triage":true,"backlog_auto_triage":true}}"#)
                .is_err()
        );

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = tui_config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{"tasks":{"auto_triage":true}}"#).unwrap();
        let before = fs::read_to_string(&path).unwrap();
        assert!(save_tui_onboarding_marker_config(&root, true, "2026-01-01T00:00:00Z").is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), before);
    }

    #[test]
    fn markdown_light_syntax_survives_diff_background_override() {
        let syntax = |theme| {
            crate::tui::syntax::highlight_code_lines(Some("rust"), &["fn main() {}".into()], theme)
        };
        let mut light_spec = ThemeSpec::light();
        let expected = syntax(ThemePalette::from_spec(light_spec));
        assert_ne!(expected, syntax(ThemePalette::dark()));
        light_spec.apply_color_override(ColorToken::DiffAddBg, ColorValue::Green);
        assert_eq!(syntax(ThemePalette::from_spec(light_spec)), expected);
    }

    #[test]
    fn markdown_theme_overrides_preserve_explicit_named_colors() {
        let mut high_spec = ThemeSpec::high_contrast();
        high_spec.apply_color_override(ColorToken::Border, ColorValue::Red);
        let high = ThemePalette::from_spec(high_spec);
        assert_eq!(high.document().accent, Color::LightCyan);
        for (value, color) in [
            (ColorValue::Cyan, Color::Cyan),
            (ColorValue::LightCyan, Color::LightCyan),
        ] {
            let mut spec = ThemeSpec::dark();
            spec.apply_color_override(ColorToken::Accent, value);
            spec.apply_color_override(ColorToken::Renamed, ColorValue::Magenta);
            spec.apply_color_override(ColorToken::Warning, ColorValue::Yellow);
            let p = ThemePalette::from_spec(spec).document();
            assert_eq!(
                (p.accent, p.renamed, p.warning),
                (color, Color::Magenta, Color::Yellow)
            );
        }
    }

    #[test]
    fn color_from_value_maps_all_named_and_rgb_colors() {
        let pairs = [
            (ColorValue::Reset, Color::Reset),
            (ColorValue::Black, Color::Black),
            (ColorValue::Red, Color::Red),
            (ColorValue::Green, Color::Green),
            (ColorValue::Yellow, Color::Yellow),
            (ColorValue::Blue, Color::Blue),
            (ColorValue::Magenta, Color::Magenta),
            (ColorValue::Cyan, Color::Cyan),
            (ColorValue::Gray, Color::Gray),
            (ColorValue::DarkGray, Color::DarkGray),
            (ColorValue::LightRed, Color::LightRed),
            (ColorValue::LightGreen, Color::LightGreen),
            (ColorValue::LightYellow, Color::LightYellow),
            (ColorValue::LightBlue, Color::LightBlue),
            (ColorValue::LightMagenta, Color::LightMagenta),
            (ColorValue::LightCyan, Color::LightCyan),
            (ColorValue::White, Color::White),
            (ColorValue::Rgb(12, 34, 56), Color::Rgb(12, 34, 56)),
        ];
        for (value, expected) in pairs {
            assert_eq!(color_from_value(value), expected);
            assert_eq!(color_value_from_color(expected), value);
        }
    }

    #[test]
    fn style_to_ratatui_maps_colors_and_all_modifiers() {
        assert_eq!(style_to_ratatui(TextStyle::new()), Style::default());

        assert_eq!(
            style_to_ratatui(TextStyle::new().fg(ColorValue::Cyan)),
            Style::default().fg(Color::Cyan)
        );
        assert_eq!(
            style_to_ratatui(TextStyle::new().bg(ColorValue::Rgb(10, 20, 30))),
            Style::default().bg(Color::Rgb(10, 20, 30))
        );

        let modifiers = [
            (TextModifiers::BOLD, Modifier::BOLD),
            (TextModifiers::DIM, Modifier::DIM),
            (TextModifiers::ITALIC, Modifier::ITALIC),
            (TextModifiers::UNDERLINED, Modifier::UNDERLINED),
            (TextModifiers::REVERSED, Modifier::REVERSED),
            (TextModifiers::CROSSED_OUT, Modifier::CROSSED_OUT),
        ];
        for (ui_mod, ratatui_mod) in modifiers {
            assert_eq!(
                style_to_ratatui(TextStyle::new().add_modifier(ui_mod)),
                Style::default().add_modifier(ratatui_mod)
            );
        }

        let all = TextStyle::new()
            .fg(ColorValue::White)
            .bg(ColorValue::Black)
            .bold()
            .dim()
            .italic()
            .underlined()
            .reversed()
            .crossed_out();
        assert_eq!(
            style_to_ratatui(all),
            Style::default()
                .fg(Color::White)
                .bg(Color::Black)
                .add_modifier(
                    Modifier::BOLD
                        | Modifier::DIM
                        | Modifier::ITALIC
                        | Modifier::UNDERLINED
                        | Modifier::REVERSED
                        | Modifier::CROSSED_OUT
                )
        );
    }

    #[test]
    fn span_line_and_text_conversions_preserve_styles_and_multiline_splits() {
        let span_style = TextStyle::new().fg(ColorValue::Green).bold();
        assert_eq!(
            span_to_ratatui(StyledSpan::styled("ok", span_style)),
            Span::styled(
                "ok",
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD)
            )
        );

        let line_style = TextStyle::new().dim();
        let line = StyledLine::from_spans(vec![
            StyledSpan::raw("a"),
            StyledSpan::styled("b", TextStyle::new().fg(ColorValue::Yellow)),
        ])
        .style(line_style);
        assert_eq!(
            line_to_ratatui(line),
            Line::from(vec![
                Span::raw("a"),
                Span::styled("b", Style::default().fg(Color::Yellow)),
            ])
            .style(Style::default().add_modifier(Modifier::DIM))
        );

        for sample in ["", "single", "first\nsecond", "a\r\nb\n\nc", "\n"] {
            assert_eq!(
                text_to_ratatui(StyledText::raw(sample)),
                Text::raw(sample),
                "borrowed mismatch for {sample:?}"
            );
            assert_eq!(
                text_to_ratatui(StyledText::raw(sample.to_owned())),
                Text::raw(sample.to_owned()),
                "owned mismatch for {sample:?}"
            );
        }

        let text_style = TextStyle::new().fg(ColorValue::Blue).italic();
        assert_eq!(
            text_to_ratatui(StyledText::styled("one\ntwo", text_style)),
            Text::styled(
                "one\ntwo",
                Style::default()
                    .fg(Color::Blue)
                    .add_modifier(Modifier::ITALIC)
            )
        );
    }

    #[test]
    fn theme_spec_and_theme_palette_helpers_have_exact_parity_for_all_themes() {
        let footer_tones = [
            FooterTone::Muted,
            FooterTone::Accent,
            FooterTone::Success,
            FooterTone::Warning,
            FooterTone::Error,
        ];

        for theme_id in ThemeId::ALL {
            let spec = ThemeSpec::from_theme_id(theme_id);
            let palette = ThemePalette::from_theme_id(theme_id);
            assert_eq!(ThemePalette::from(spec), palette);

            assert_eq!(
                style_to_ratatui(spec.surface_style()),
                palette.surface_style()
            );
            assert_eq!(style_to_ratatui(spec.text_style()), palette.text_style());
            assert_eq!(style_to_ratatui(spec.muted_style()), palette.muted_style());
            assert_eq!(
                style_to_ratatui(spec.border_style()),
                palette.border_style()
            );
            assert_eq!(
                style_to_ratatui(spec.focus_border_style()),
                palette.focus_border_style()
            );
            assert_eq!(
                style_to_ratatui(spec.selection_style()),
                palette.selection_style()
            );
            assert_eq!(
                style_to_ratatui(spec.composer_style()),
                palette.composer_style()
            );
            assert_eq!(
                style_to_ratatui(spec.composer_hint_style()),
                palette.composer_hint_style()
            );
            assert_eq!(
                style_to_ratatui(spec.composer_accent_style()),
                palette.composer_accent_style()
            );
            assert_eq!(ThemePalette::from_spec(spec.document()), palette.document());

            for tone in footer_tones {
                assert_eq!(
                    color_from_value(spec.tone_color(tone.into())),
                    palette.tone_color(tone)
                );
                assert_eq!(
                    style_to_ratatui(spec.footer_style(tone.into())),
                    palette.footer_style(tone)
                );
            }
        }
    }

    #[test]
    fn unknown_tui_config_keys_are_rejected_at_each_nesting_level() {
        let base = serde_json::json!({
            "footer": {"fields": ["workspace"]},
            "composer": {"targets": {"codex": {"model": "gpt-5"}}},
            "panes": {"max_auto_open": 2},
            "tasks": {"max_active": 1},
            "git": {"remote_push_after_task_delivery": false},
            "labels": [{"name": "bug", "color": "red"}],
            "connectors": {
                "trackers": {"github": {"provider": "github", "repo": {"owner": "o", "name": "r"}}},
                "code_hosts": {"github": {"provider": "github"}}
            },
            "workflow_overrides": {"ask": {"ask": {"model": "gpt-5"}}},
            "workflow_git_delivery": {"ask": {"branch_mode": "current_branch", "push": false, "pull_request": false}},
            "onboarding": {"completed_version": 1}
        });
        parse_tui_config(&serde_json::to_string(&base).unwrap()).unwrap();

        for pointer in [
            "",
            "/footer",
            "/composer",
            "/composer/targets/codex",
            "/panes",
            "/tasks",
            "/git",
            "/labels/0",
            "/connectors",
            "/connectors/trackers/github",
            "/connectors/trackers/github/repo",
            "/connectors/code_hosts/github",
            "/workflow_overrides/ask/ask",
            "/workflow_git_delivery/ask",
            "/onboarding",
        ] {
            let mut value = base.clone();
            let object = if pointer.is_empty() {
                value.as_object_mut().unwrap()
            } else {
                value.pointer_mut(pointer).unwrap().as_object_mut().unwrap()
            };
            object.insert("unknown_key".to_owned(), serde_json::Value::Bool(true));
            assert!(
                parse_tui_config(&serde_json::to_string(&value).unwrap()).is_err(),
                "unknown field at {pointer} was accepted"
            );
        }
    }

    #[test]
    fn chat_connector_config_is_rejected_recursively() {
        for config in [
            serde_json::json!({"connectors": {"chat": {}}}),
            serde_json::json!({
                "connectors": {
                    "chat": {
                        "team-updates": {
                            "provider": "slack",
                            "unknown_key": true
                        }
                    }
                }
            }),
        ] {
            let error = parse_tui_config(&serde_json::to_string(&config).unwrap()).unwrap_err();
            assert!(
                error.to_string().contains("unknown field `chat`"),
                "{error:#}"
            );
        }
    }

    #[test]
    fn workspace_state_is_current_shape_only_and_resets_whole_file() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = tui_state_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let current = serde_json::json!({
            "tabs": [{
                "id": 1,
                "kind": "git_diff",
                "target": {"target": "worktree", "path": "src/lib.rs", "status": "unstaged"},
                "layout_mode": "unified",
                "collapse_unchanged": true,
                "cursor_anchor": {"old_line": 1, "new_line": 1, "side": "both"},
                "viewport_anchor": null
            }]
        });
        write_json(&path, &current).unwrap();
        let (state, warning) = load_tui_state(&root);
        assert!(warning.is_none());
        assert_eq!(state.tabs.len(), 1);
        let saved = serde_json::to_value(&state).unwrap();
        assert!(saved["tabs"][0].get("scroll").is_none());
        assert!(saved["tabs"][0].get("hunk_index").is_none());

        let incompatible = serde_json::json!({
            "tabs": [
                {"id": 1, "kind": "core", "view": "dashboard"},
                {
                    "id": 2,
                    "kind": "git_diff",
                    "target": {"target": "worktree", "path": "src/lib.rs", "status": "unstaged"},
                    "scroll": 12,
                    "hunk_index": 1
                }
            ]
        });
        write_json(&path, &incompatible).unwrap();
        let (state, warning) = load_tui_state(&root);
        assert_eq!(state, TuiState::default());
        assert!(warning.is_some());
    }
}
