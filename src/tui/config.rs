use super::*;
use crate::artifacts::write_json;
use crate::connectors::ConnectorConfig;
use crate::github::github_settings_from_connector_config;

pub(super) use crate::runtime_config::{default_max_active_tasks, effective_max_active_tasks};

pub(super) const DEFAULT_SIDE_PANEL_WIDTH: u16 = 32;
pub(super) const MIN_SIDE_PANEL_WIDTH: u16 = 20;
pub(super) const MAX_SIDE_PANEL_WIDTH: u16 = 56;
pub(super) const DEFAULT_MAX_AUTO_OPEN_PANES: usize = 6;
pub(super) const MIN_MAX_AUTO_OPEN_PANES: usize = 1;
pub(super) const MAX_MAX_AUTO_OPEN_PANES: usize = 12;
pub(super) const DEFAULT_REMOTE_PUSH_AFTER_TASK_APPLY: bool = false;
pub(super) const MIN_MAX_ACTIVE_TASKS: usize = 1;
pub(super) const DEFAULT_DASHBOARD_MAX_AGE_HOURS: usize = 1;
pub(super) const MIN_DASHBOARD_MAX_AGE_HOURS: usize = 0;
pub(super) const MAX_DASHBOARD_MAX_AGE_HOURS: usize = 168;
pub(super) const ONBOARDING_VERSION: u32 = 1;
const TUI_CONFIG_FILE: &str = "tui.json";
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
    pub(super) fn from_id(id: &str) -> Option<Self> {
        ICON_MODE_INFOS
            .iter()
            .find_map(|info| (info.id == id).then_some(info.mode))
    }

    pub(super) fn id(self) -> &'static str {
        self.info().id
    }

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
    [
        ("bug", Color::Red),
        ("feature", Color::Green),
        ("refactor", Color::Blue),
        ("docs", Color::Cyan),
        ("tests", Color::Yellow),
        ("chore", Color::Gray),
        ("research", Color::Magenta),
        ("review", Color::LightYellow),
    ]
    .into_iter()
    .map(|(name, color)| ConfiguredLabel {
        name: name.to_owned(),
        color,
    })
    .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TuiConfig {
    pub(super) footer: FooterConfig,
    pub(super) icon_mode: IconMode,
    pub(super) theme_id: String,
    pub(super) theme: ThemePalette,
    pub(super) composer: ComposerConfig,
    pub(super) panes: PaneConfig,
    pub(super) tasks: TaskConfig,
    pub(super) git: GitConfig,
    pub(super) labels: Vec<ConfiguredLabel<Color>>,
    pub(super) github: GitHubSettings,
    pub(super) workflow_overrides: WorkflowOverrides,
    pub(super) workflow_git_delivery: WorkflowGitDelivery,
    pub(super) onboarding: OnboardingConfig,
}

impl Default for TuiConfig {
    fn default() -> Self {
        Self {
            footer: FooterConfig::default(),
            icon_mode: IconMode::default(),
            theme_id: default_theme_id().to_owned(),
            theme: default_theme_palette(),
            composer: ComposerConfig::default(),
            panes: PaneConfig::default(),
            tasks: TaskConfig::default(),
            git: GitConfig::default(),
            labels: default_label_definitions(),
            github: GitHubSettings::default(),
            workflow_overrides: WorkflowOverrides::default(),
            workflow_git_delivery: WorkflowGitDelivery::default(),
            onboarding: OnboardingConfig::default(),
        }
    }
}

pub(super) type WorkflowOverrides = BTreeMap<String, BTreeMap<String, WorkflowNodeOverride>>;
pub(super) type WorkflowGitDelivery = BTreeMap<String, TaskDeliveryOptions>;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct WorkflowNodeOverride {
    pub(super) harness: Option<HarnessKind>,
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
    pub(super) approval_policy: Option<ApprovalPolicy>,
    pub(super) skill: Option<StepSkillOverride>,
    pub(super) commands: Option<Vec<Vec<String>>>,
    pub(super) automation: Option<StepAutomationMode>,
    pub(super) bypass: bool,
}

impl WorkflowNodeOverride {
    pub(super) fn has_harness_override(&self) -> bool {
        self.harness.is_some()
            || self.model.is_some()
            || self.effort.is_some()
            || self.approval_policy.is_some()
            || self.skill.is_some()
    }

    pub(super) fn is_empty(&self) -> bool {
        !self.has_harness_override()
            && self.commands.is_none()
            && self.automation.is_none()
            && !self.bypass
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct GitConfig {
    pub(super) remote_push_after_task_delivery: bool,
}

impl Default for GitConfig {
    fn default() -> Self {
        Self {
            remote_push_after_task_delivery: DEFAULT_REMOTE_PUSH_AFTER_TASK_APPLY,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct OnboardingConfig {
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
pub(super) struct ThemePalette {
    pub(super) text: Color,
    pub(super) muted: Color,
    pub(super) border: Color,
    pub(super) separator: Color,
    pub(super) accent: Color,
    pub(super) composer_bg: Color,
    pub(super) composer_hint: Color,
    pub(super) footer_bg: Color,
    pub(super) selection_fg: Color,
    pub(super) selection_bg: Color,
    pub(super) success: Color,
    pub(super) warning: Color,
    pub(super) error: Color,
    pub(super) renamed: Color,
    pub(super) skipped: Color,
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

impl ThemePalette {
    pub(super) fn from_id(id: &str) -> Option<Self> {
        THEME_INFOS
            .iter()
            .find_map(|info| (info.id == id).then_some((info.palette)()))
    }

    pub(super) fn default_theme() -> Self {
        Self {
            text: Color::Reset,
            muted: Color::Gray,
            border: Color::DarkGray,
            separator: Color::DarkGray,
            accent: Color::Cyan,
            composer_bg: Color::Rgb(22, 22, 22),
            composer_hint: Color::DarkGray,
            footer_bg: Color::Rgb(16, 16, 16),
            selection_fg: Color::Black,
            selection_bg: Color::Cyan,
            success: Color::Green,
            warning: Color::Yellow,
            error: Color::Red,
            renamed: Color::Magenta,
            skipped: Color::Gray,
            diff_add_bg: Color::Rgb(18, 75, 35),
            diff_modify_bg: Color::Rgb(84, 70, 22),
            diff_delete_bg: Color::Rgb(88, 35, 35),
        }
    }

    pub(super) fn dark() -> Self {
        Self {
            text: Color::Gray,
            muted: Color::DarkGray,
            accent: Color::LightCyan,
            composer_bg: Color::Rgb(18, 18, 18),
            composer_hint: Color::DarkGray,
            footer_bg: Color::Rgb(12, 12, 12),
            selection_bg: Color::LightCyan,
            success: Color::LightGreen,
            warning: Color::LightYellow,
            error: Color::LightRed,
            renamed: Color::LightMagenta,
            skipped: Color::DarkGray,
            diff_add_bg: Color::Rgb(21, 68, 39),
            diff_modify_bg: Color::Rgb(77, 64, 28),
            diff_delete_bg: Color::Rgb(76, 37, 37),
            ..Self::default_theme()
        }
    }

    pub(super) fn light() -> Self {
        Self {
            text: Color::Black,
            muted: Color::DarkGray,
            border: Color::Gray,
            separator: Color::Gray,
            accent: Color::Blue,
            composer_bg: Color::Rgb(238, 238, 238),
            composer_hint: Color::Gray,
            footer_bg: Color::Rgb(230, 230, 230),
            selection_fg: Color::White,
            selection_bg: Color::Blue,
            diff_add_bg: Color::Rgb(211, 242, 218),
            diff_modify_bg: Color::Rgb(250, 236, 190),
            diff_delete_bg: Color::Rgb(255, 218, 218),
            ..Self::default_theme()
        }
    }

    pub(super) fn high_contrast() -> Self {
        Self {
            text: Color::White,
            muted: Color::White,
            border: Color::White,
            separator: Color::White,
            accent: Color::LightCyan,
            composer_bg: Color::Black,
            composer_hint: Color::White,
            footer_bg: Color::Black,
            selection_bg: Color::LightYellow,
            success: Color::LightGreen,
            warning: Color::LightYellow,
            error: Color::LightRed,
            renamed: Color::LightMagenta,
            diff_add_bg: Color::Green,
            diff_modify_bg: Color::Yellow,
            diff_delete_bg: Color::Red,
            ..Self::default_theme()
        }
    }

    pub(super) fn apply_override(&mut self, token: &str, color: Color) -> Result<()> {
        match token {
            "text" => self.text = color,
            "muted" => self.muted = color,
            "border" => self.border = color,
            "separator" => self.separator = color,
            "accent" => self.accent = color,
            "composer_bg" => self.composer_bg = color,
            "composer_hint" => self.composer_hint = color,
            "footer_bg" => self.footer_bg = color,
            "selection_fg" => self.selection_fg = color,
            "selection_bg" => self.selection_bg = color,
            "success" => self.success = color,
            "warning" => self.warning = color,
            "error" => self.error = color,
            "renamed" => self.renamed = color,
            "skipped" => self.skipped = color,
            "diff_add_bg" => self.diff_add_bg = color,
            "diff_modify_bg" => self.diff_modify_bg = color,
            "diff_delete_bg" => self.diff_delete_bg = color,
            _ => bail!("unknown color token '{token}'"),
        }
        Ok(())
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
    pub(super) fn from_id(id: &str) -> Option<Self> {
        if id == "run_status" {
            return Some(Self::TaskStatus);
        }
        FOOTER_FIELD_INFOS
            .iter()
            .find_map(|info| (info.id == id).then_some(info.field))
    }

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

impl ThemePalette {
    pub(super) fn footer_style(self, tone: FooterTone) -> Style {
        let color = match tone {
            FooterTone::Muted => self.muted,
            FooterTone::Accent => self.accent,
            FooterTone::Success => self.success,
            FooterTone::Warning => self.warning,
            FooterTone::Error => self.error,
        };
        Style::default().fg(color).bg(self.footer_bg)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawTuiConfig {
    #[serde(default)]
    pub(super) footer: Option<RawFooterConfig>,
    pub(super) icons: Option<String>,
    pub(super) theme: Option<String>,
    pub(super) colors: Option<BTreeMap<String, String>>,
    pub(super) composer: Option<RawComposerConfig>,
    pub(super) panes: Option<RawPaneConfig>,
    pub(super) tasks: Option<RawTaskConfig>,
    pub(super) git: Option<RawGitConfig>,
    pub(super) labels: Option<Vec<RawLabelDefinition>>,
    pub(super) connectors: Option<ConnectorConfig>,
    pub(super) workflow_overrides:
        Option<BTreeMap<String, BTreeMap<String, RawWorkflowNodeOverride>>>,
    pub(super) workflow_git_delivery: Option<BTreeMap<String, RawTaskDeliveryOptions>>,
    pub(super) onboarding: Option<RawOnboardingConfig>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawFooterConfig {
    pub(super) fields: Option<Vec<String>>,
    pub(super) right_fields: Option<Vec<String>>,
    pub(super) model_label: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawComposerConfig {
    pub(super) mode: Option<String>,
    pub(super) workflow: Option<String>,
    pub(super) interactive_harness: Option<String>,
    pub(super) interactive_preset: Option<String>,
    pub(super) targets: Option<BTreeMap<String, RawComposerTargetConfig>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawComposerTargetConfig {
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
    #[serde(default)]
    pub(super) model_presets: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawWorkflowNodeOverride {
    pub(super) harness: Option<String>,
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
    pub(super) approval_policy: Option<ApprovalPolicy>,
    #[serde(default, deserialize_with = "deserialize_raw_skill_override")]
    pub(super) skill: RawSkillOverride,
    pub(super) commands: Option<Vec<Vec<String>>>,
    pub(super) automation: Option<String>,
    pub(super) bypass: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) enum RawSkillOverride {
    #[default]
    Inherit,
    None,
    Skill(String),
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawPaneConfig {
    pub(super) max_auto_open: Option<usize>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawTaskConfig {
    pub(super) max_active: Option<usize>,
    pub(super) dashboard_max_age_hours: Option<usize>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawGitConfig {
    pub(super) remote_push_after_task_delivery: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawLabelDefinition {
    pub(super) name: String,
    pub(super) color: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawOnboardingConfig {
    pub(super) completed_version: Option<u32>,
    pub(super) completed_at: Option<String>,
    pub(super) skipped: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawTaskDeliveryOptions {
    pub(super) branch_mode: crate::artifacts::TaskDeliveryBranchMode,
    pub(super) push: bool,
    pub(super) pull_request: bool,
}

impl From<RawTaskDeliveryOptions> for TaskDeliveryOptions {
    fn from(raw: RawTaskDeliveryOptions) -> Self {
        Self {
            branch_mode: raw.branch_mode,
            push: raw.push,
            pull_request: raw.pull_request,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TuiState {
    #[serde(default)]
    pub(super) side_panel_visible: Option<bool>,
    #[serde(default)]
    pub(super) side_panel_auto_hidden: Option<bool>,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum WorkspaceTabKindState {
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

pub(super) fn load_tui_config(base: &Utf8Path) -> (TuiConfig, Option<String>) {
    let path = tui_config_path(base);
    let text = match read_optional_tui_file(&path, "TUI config") {
        Ok(Some(text)) => text,
        Ok(None) => return (TuiConfig::default(), None),
        Err(warning) => return (TuiConfig::default(), Some(warning)),
    };

    match parse_tui_config(&text) {
        Ok(config) => (config, None),
        Err(error) => (
            TuiConfig::default(),
            Some(format!("TUI config ignored at {path}: {error}")),
        ),
    }
}

pub(super) fn parse_tui_config(text: &str) -> Result<TuiConfig> {
    let raw: RawTuiConfig = serde_json::from_str(text)?;
    let footer = match raw.footer {
        Some(footer) => FooterConfig {
            fields: footer
                .fields
                .map(parse_footer_fields)
                .transpose()?
                .unwrap_or_else(default_footer_fields),
            right_fields: footer
                .right_fields
                .map(parse_footer_fields)
                .transpose()?
                .unwrap_or_default(),
            model_label: footer.model_label,
        },
        None => FooterConfig::default(),
    };
    let icon_mode = raw
        .icons
        .map(|icons| {
            IconMode::from_id(&icons).ok_or_else(|| anyhow!("unknown icon mode '{icons}'"))
        })
        .transpose()?
        .unwrap_or_default();
    let theme_id = raw.theme.unwrap_or_else(|| default_theme_id().to_owned());
    let mut theme =
        ThemePalette::from_id(&theme_id).ok_or_else(|| anyhow!("unknown theme '{theme_id}'"))?;
    if let Some(colors) = raw.colors {
        for (token, value) in colors {
            let color = parse_config_color(&value)
                .with_context(|| format!("invalid color value for '{token}'"))?;
            theme.apply_override(&token, color)?;
        }
    }
    let composer = raw
        .composer
        .map(parse_raw_composer_config)
        .transpose()?
        .unwrap_or_default();
    let panes = raw
        .panes
        .map(parse_raw_pane_config)
        .transpose()?
        .unwrap_or_default();
    let tasks = raw
        .tasks
        .map(parse_raw_task_config)
        .transpose()?
        .unwrap_or_default();
    let git = raw.git.map(parse_raw_git_config).unwrap_or_default();
    let labels = raw
        .labels
        .map(parse_raw_label_definitions)
        .transpose()?
        .unwrap_or_else(default_label_definitions);
    let connectors = raw.connectors.unwrap_or_default();
    let github = github_settings_from_connector_config(connectors)?;
    let workflow_overrides = raw
        .workflow_overrides
        .map(parse_workflow_overrides)
        .transpose()?
        .unwrap_or_default();
    let workflow_git_delivery = raw
        .workflow_git_delivery
        .map(parse_workflow_git_delivery)
        .transpose()?
        .unwrap_or_default();
    let onboarding = raw
        .onboarding
        .map(parse_raw_onboarding_config)
        .unwrap_or_default();
    Ok(TuiConfig {
        footer,
        icon_mode,
        theme_id,
        theme,
        composer,
        panes,
        tasks,
        git,
        labels,
        github,
        workflow_overrides,
        workflow_git_delivery,
        onboarding,
    })
}

pub(crate) fn validate_tui_config(text: &str) -> Result<()> {
    parse_tui_config(text).map(|_| ())
}
fn parse_raw_onboarding_config(raw: RawOnboardingConfig) -> OnboardingConfig {
    OnboardingConfig {
        completed_version: raw.completed_version,
        completed_at: normalized_optional_value(raw.completed_at.as_deref()),
        skipped: raw.skipped.unwrap_or(false),
    }
}

fn parse_raw_git_config(raw: RawGitConfig) -> GitConfig {
    GitConfig {
        remote_push_after_task_delivery: raw
            .remote_push_after_task_delivery
            .unwrap_or(DEFAULT_REMOTE_PUSH_AFTER_TASK_APPLY),
    }
}

fn parse_workflow_overrides(
    raw: BTreeMap<String, BTreeMap<String, RawWorkflowNodeOverride>>,
) -> Result<WorkflowOverrides> {
    let mut workflows = BTreeMap::new();
    for (workflow_id, steps) in raw {
        let workflow_id = workflow_id.trim();
        if workflow_id.is_empty() {
            bail!("workflow_overrides contains an empty workflow id");
        }
        let mut parsed_steps = BTreeMap::new();
        for (step_id, raw_override) in steps {
            let step_id = step_id.trim();
            if step_id.is_empty() {
                bail!("workflow_overrides.{workflow_id} contains an empty step id");
            }
            let harness = raw_override
                .harness
                .map(|harness| {
                    HarnessKind::from_harness_id(&harness)
                        .ok_or_else(|| anyhow!("unknown harness '{harness}'"))
                })
                .transpose()
                .with_context(|| {
                    format!("invalid workflow override for '{workflow_id}.{step_id}'")
                })?;
            let commands = raw_override
                .commands
                .map(validate_workflow_override_commands)
                .transpose()
                .with_context(|| {
                    format!("invalid run_checks commands for '{workflow_id}.{step_id}'")
                })?;
            let automation = raw_override
                .automation
                .as_deref()
                .map(parse_step_automation_mode)
                .transpose()
                .with_context(|| {
                    format!("invalid automation override for '{workflow_id}.{step_id}'")
                })?;
            let skill = parse_workflow_skill_override(raw_override.skill)
                .with_context(|| format!("invalid skill override for '{workflow_id}.{step_id}'"))?;
            let node = WorkflowNodeOverride {
                harness,
                model: normalized_optional_value(raw_override.model.as_deref()),
                effort: normalized_optional_value(raw_override.effort.as_deref()),
                approval_policy: raw_override.approval_policy,
                skill,
                commands,
                automation,
                bypass: raw_override.bypass.unwrap_or(false),
            };
            if !node.is_empty() {
                parsed_steps.insert(step_id.to_owned(), node);
            }
        }
        if !parsed_steps.is_empty() {
            workflows.insert(workflow_id.to_owned(), parsed_steps);
        }
    }
    Ok(workflows)
}

fn parse_workflow_git_delivery(
    raw: BTreeMap<String, RawTaskDeliveryOptions>,
) -> Result<WorkflowGitDelivery> {
    let mut workflows = BTreeMap::new();
    for (workflow_id, delivery) in raw {
        let workflow_id = workflow_id.trim();
        if workflow_id.is_empty() {
            bail!("workflow_git_delivery contains an empty workflow id");
        }
        workflows.insert(
            workflow_id.to_owned(),
            TaskDeliveryOptions::from(delivery).normalized(),
        );
    }
    Ok(workflows)
}

fn deserialize_raw_skill_override<'de, D>(
    deserializer: D,
) -> std::result::Result<RawSkillOverride, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    match value {
        serde_json::Value::Null => Ok(RawSkillOverride::None),
        serde_json::Value::String(skill) => Ok(RawSkillOverride::Skill(skill)),
        other => Err(serde::de::Error::custom(format!(
            "skill override must be null or string, got {other}"
        ))),
    }
}

fn parse_workflow_skill_override(raw: RawSkillOverride) -> Result<Option<StepSkillOverride>> {
    match raw {
        RawSkillOverride::Inherit => Ok(None),
        RawSkillOverride::None => Ok(Some(StepSkillOverride::None)),
        RawSkillOverride::Skill(skill) => {
            let skill = skill.trim().to_owned();
            validate_skill_name(&skill)?;
            Ok(Some(StepSkillOverride::Skill(skill)))
        }
    }
}

fn parse_step_automation_mode(value: &str) -> Result<StepAutomationMode> {
    match value.trim() {
        "manual" => Ok(StepAutomationMode::Manual),
        "auto" => Ok(StepAutomationMode::Automatic),
        other => bail!("unknown step automation mode '{other}'"),
    }
}

fn validate_workflow_override_commands(commands: Vec<Vec<String>>) -> Result<Vec<Vec<String>>> {
    for command in &commands {
        if command.is_empty() {
            continue;
        }
        if command.iter().any(|part| part.trim().is_empty()) {
            bail!("command arguments cannot be empty");
        }
    }
    Ok(commands)
}

fn parse_raw_pane_config(raw: RawPaneConfig) -> Result<PaneConfig> {
    let max_auto_open = raw.max_auto_open.unwrap_or(DEFAULT_MAX_AUTO_OPEN_PANES);
    if !(MIN_MAX_AUTO_OPEN_PANES..=MAX_MAX_AUTO_OPEN_PANES).contains(&max_auto_open) {
        bail!(
            "panes.max_auto_open must be between {MIN_MAX_AUTO_OPEN_PANES} and {MAX_MAX_AUTO_OPEN_PANES}"
        );
    }
    Ok(PaneConfig { max_auto_open })
}

fn parse_raw_task_config(raw: RawTaskConfig) -> Result<TaskConfig> {
    let max_active = raw.max_active;
    if let Some(max_active) = max_active {
        let cpu_default = default_max_active_tasks();
        if !(MIN_MAX_ACTIVE_TASKS..=cpu_default).contains(&max_active) {
            bail!("tasks.max_active must be between {MIN_MAX_ACTIVE_TASKS} and {cpu_default}");
        }
    }
    let dashboard_max_age_hours = raw.dashboard_max_age_hours;
    if let Some(dashboard_max_age_hours) = dashboard_max_age_hours
        && !(MIN_DASHBOARD_MAX_AGE_HOURS..=MAX_DASHBOARD_MAX_AGE_HOURS)
            .contains(&dashboard_max_age_hours)
    {
        bail!(
            "tasks.dashboard_max_age_hours must be between {MIN_DASHBOARD_MAX_AGE_HOURS} and {MAX_DASHBOARD_MAX_AGE_HOURS}"
        );
    }
    Ok(TaskConfig {
        max_active,
        dashboard_max_age_hours,
    })
}

pub(super) fn parse_raw_label_definitions(
    raw: Vec<RawLabelDefinition>,
) -> Result<Vec<ConfiguredLabel<Color>>> {
    let mut definitions = Vec::new();
    for definition in raw {
        let name = normalize_label(&definition.name)
            .with_context(|| format!("invalid label definition '{}'", definition.name))?;
        if configured_label_color(&definitions, &name).is_some() {
            continue;
        }
        let color = parse_config_color(&definition.color)
            .with_context(|| format!("invalid color for label '{name}'"))?;
        definitions.push(ConfiguredLabel { name, color });
    }
    Ok(definitions)
}

fn parse_raw_composer_config(raw: RawComposerConfig) -> Result<ComposerConfig> {
    let mut targets = BTreeMap::new();
    if let Some(raw_targets) = raw.targets {
        for (target, config) in raw_targets {
            let harness = InteractiveHarness::from_id(&target)
                .ok_or_else(|| anyhow!("unknown composer target '{target}'"))?;
            targets.insert(
                harness,
                parse_composer_target_config(config.model, config.effort, config.model_presets),
            );
        }
    }
    Ok(ComposerConfig {
        mode: parse_composer_mode(raw.mode)?,
        workflow_id: raw
            .workflow
            .unwrap_or_else(|| DEFAULT_COMPOSER_WORKFLOW.to_owned()),
        interactive_harness: parse_composer_harness(raw.interactive_harness)?,
        interactive_preset: parse_interactive_preset(raw.interactive_preset)?,
        targets,
        role_overrides: BTreeMap::new(),
    })
}

fn parse_footer_fields(fields: Vec<String>) -> Result<Vec<FooterField>> {
    fields
        .into_iter()
        .map(|field| {
            FooterField::from_id(&field).ok_or_else(|| anyhow!("unknown footer field '{field}'"))
        })
        .collect()
}

pub(super) fn parse_config_color(value: &str) -> Result<Color> {
    let trimmed = value.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        if hex.len() != 6 || !hex.is_ascii() {
            bail!("hex colors must use #RRGGBB");
        }
        let red = u8::from_str_radix(&hex[0..2], 16)?;
        let green = u8::from_str_radix(&hex[2..4], 16)?;
        let blue = u8::from_str_radix(&hex[4..6], 16)?;
        return Ok(Color::Rgb(red, green, blue));
    }

    let normalized = trimmed.to_ascii_lowercase().replace([' ', '-'], "_");
    match normalized.as_str() {
        "reset" => Ok(Color::Reset),
        "black" => Ok(Color::Black),
        "red" => Ok(Color::Red),
        "green" => Ok(Color::Green),
        "yellow" => Ok(Color::Yellow),
        "blue" => Ok(Color::Blue),
        "magenta" => Ok(Color::Magenta),
        "cyan" => Ok(Color::Cyan),
        "gray" | "grey" => Ok(Color::Gray),
        "dark_gray" | "dark_grey" => Ok(Color::DarkGray),
        "light_red" => Ok(Color::LightRed),
        "light_green" => Ok(Color::LightGreen),
        "light_yellow" => Ok(Color::LightYellow),
        "light_blue" => Ok(Color::LightBlue),
        "light_magenta" => Ok(Color::LightMagenta),
        "light_cyan" => Ok(Color::LightCyan),
        "white" => Ok(Color::White),
        _ => bail!("unknown color '{value}'"),
    }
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
    let path = ensure_tui_file_path(tui_state_path(base))?;
    write_json(path, &state)
}

pub(super) fn save_tui_composer_config(base: &Utf8Path, composer: &ComposerConfig) -> Result<()> {
    update_tui_config_file(base, |object| {
        object.insert("composer".to_owned(), composer_config_value(composer));
    })
}

pub(super) fn save_tui_workflow_overrides_config(
    base: &Utf8Path,
    overrides: &WorkflowOverrides,
) -> Result<()> {
    update_tui_config_file(base, |object| {
        if overrides.is_empty() {
            object.remove("workflow_overrides");
        } else {
            object.insert(
                "workflow_overrides".to_owned(),
                workflow_overrides_config_value(overrides),
            );
        }
    })
}

pub(super) fn save_tui_workflow_git_delivery_config(
    base: &Utf8Path,
    delivery: &WorkflowGitDelivery,
) -> Result<()> {
    update_tui_config_file(base, |object| {
        if delivery.is_empty() {
            object.remove("workflow_git_delivery");
        } else {
            object.insert(
                "workflow_git_delivery".to_owned(),
                workflow_git_delivery_config_value(delivery),
            );
        }
    })
}

pub(super) fn save_tui_onboarding_marker_config(
    base: &Utf8Path,
    skipped: bool,
    completed_at: &str,
) -> Result<()> {
    update_tui_config_file(base, |object| {
        let onboarding_object = config_section_object(object, "onboarding");
        onboarding_object.insert(
            "completed_version".to_owned(),
            serde_json::Value::Number(ONBOARDING_VERSION.into()),
        );
        onboarding_object.insert(
            "completed_at".to_owned(),
            serde_json::Value::String(completed_at.to_owned()),
        );
        onboarding_object.insert("skipped".to_owned(), serde_json::Value::Bool(skipped));
    })
}

pub(super) fn save_tui_onboarding_apply_config(
    base: &Utf8Path,
    onboarding: OnboardingConfig,
    overrides: &WorkflowOverrides,
    git: GitConfig,
) -> Result<()> {
    update_tui_config_file(base, |object| {
        let onboarding_object = config_section_object(object, "onboarding");
        set_optional_config_value(
            onboarding_object,
            "completed_version",
            onboarding.completed_version.map(serde_json::Value::from),
        );
        set_optional_config_value(
            onboarding_object,
            "completed_at",
            onboarding.completed_at.map(serde_json::Value::from),
        );
        onboarding_object.insert(
            "skipped".to_owned(),
            serde_json::Value::Bool(onboarding.skipped),
        );
        if overrides.is_empty() {
            object.remove("workflow_overrides");
        } else {
            object.insert(
                "workflow_overrides".to_owned(),
                workflow_overrides_config_value(overrides),
            );
        }
        write_git_config_object(object, git);
    })
}

pub(super) fn save_tui_task_config(base: &Utf8Path, tasks: TaskConfig) -> Result<()> {
    update_tui_config_file(base, |object| {
        let tasks_object = config_section_object(object, "tasks");
        set_optional_config_value(
            tasks_object,
            "max_active",
            tasks.max_active.map(serde_json::Value::from),
        );
        set_optional_config_value(
            tasks_object,
            "dashboard_max_age_hours",
            tasks.dashboard_max_age_hours.map(serde_json::Value::from),
        );
    })
}

pub(super) fn save_tui_git_config(base: &Utf8Path, git: GitConfig) -> Result<()> {
    update_tui_config_file(base, |object| {
        write_git_config_object(object, git);
    })
}

pub(super) fn save_tui_label_definitions_config(
    base: &Utf8Path,
    labels: &[ConfiguredLabel<Color>],
) -> Result<()> {
    update_tui_config_file(base, |object| {
        object.insert(
            "labels".to_owned(),
            serde_json::Value::Array(
                labels
                    .iter()
                    .map(|definition| {
                        serde_json::json!({
                            "name": definition.name,
                            "color": config_color_value(definition.color),
                        })
                    })
                    .collect(),
            ),
        );
    })
}

fn write_git_config_object(
    object: &mut serde_json::Map<String, serde_json::Value>,
    git: GitConfig,
) {
    let git_object = config_section_object(object, "git");
    git_object.insert(
        "remote_push_after_task_delivery".to_owned(),
        serde_json::Value::Bool(git.remote_push_after_task_delivery),
    );
}

fn config_section_object<'a>(
    object: &'a mut serde_json::Map<String, serde_json::Value>,
    section: &str,
) -> &'a mut serde_json::Map<String, serde_json::Value> {
    let entry = object
        .entry(section.to_owned())
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    if !entry.is_object() {
        *entry = serde_json::Value::Object(serde_json::Map::new());
    }
    entry
        .as_object_mut()
        .expect("config section was normalized to an object")
}

fn set_optional_config_value(
    object: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: Option<serde_json::Value>,
) {
    if let Some(value) = value {
        object.insert(key.to_owned(), value);
    } else {
        object.remove(key);
    }
}

pub(super) fn config_color_value(color: Color) -> String {
    match color {
        Color::Reset => "reset".to_owned(),
        Color::Black => "black".to_owned(),
        Color::Red => "red".to_owned(),
        Color::Green => "green".to_owned(),
        Color::Yellow => "yellow".to_owned(),
        Color::Blue => "blue".to_owned(),
        Color::Magenta => "magenta".to_owned(),
        Color::Cyan => "cyan".to_owned(),
        Color::Gray => "gray".to_owned(),
        Color::DarkGray => "dark_gray".to_owned(),
        Color::LightRed => "light_red".to_owned(),
        Color::LightGreen => "light_green".to_owned(),
        Color::LightYellow => "light_yellow".to_owned(),
        Color::LightBlue => "light_blue".to_owned(),
        Color::LightMagenta => "light_magenta".to_owned(),
        Color::LightCyan => "light_cyan".to_owned(),
        Color::White => "white".to_owned(),
        Color::Rgb(red, green, blue) => format!("#{red:02x}{green:02x}{blue:02x}"),
        Color::Indexed(_) => "reset".to_owned(),
    }
}

fn update_tui_config_file(
    base: &Utf8Path,
    update: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>),
) -> Result<()> {
    let path = ensure_tui_file_path(tui_config_path(base))?;
    let mut root = read_tui_config_root(&path)?;
    validate_tui_config_value(&root)?;
    update(
        root.as_object_mut()
            .expect("TUI config root was normalized to an object"),
    );
    write_json(path, &root)
}

fn validate_tui_config_value(value: &serde_json::Value) -> Result<()> {
    let text = serde_json::to_string(value)?;
    validate_tui_config(&text)
}

fn read_tui_config_root(path: &Utf8Path) -> Result<serde_json::Value> {
    let root = match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str::<serde_json::Value>(&text)
            .with_context(|| format!("reading existing TUI config at {path}"))?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => serde_json::json!({}),
        Err(error) => return Err(error).with_context(|| format!("reading {path}")),
    };
    Ok(root)
}

fn tui_file_path(base: &Utf8Path, file_name: &str) -> Utf8PathBuf {
    forgra_root(base).join(file_name)
}

pub fn tui_config_path(base: &Utf8Path) -> Utf8PathBuf {
    tui_file_path(base, TUI_CONFIG_FILE)
}

pub fn tui_state_path(base: &Utf8Path) -> Utf8PathBuf {
    tui_file_path(base, TUI_STATE_FILE)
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
        "interactive_preset": composer.interactive_preset.id(),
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
            if override_config.bypass {
                value.insert("bypass".to_owned(), serde_json::Value::Bool(true));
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
