use super::*;

fn cycle_value<T: Copy + Eq>(values: &[T], current: T, delta: isize) -> T {
    let Some(index) = values.iter().position(|value| *value == current) else {
        return current;
    };
    let next = if delta >= 0 {
        (index + 1) % values.len()
    } else {
        (index + values.len() - 1) % values.len()
    };
    values[next]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum SettingsAction {
    DefaultModeApproval,
    ModelQuestions,
    MaxActiveTasks,
    DashboardTaskAge,
    DashboardTasks,
    Theme,
    ModelImages,
    PlanClassification,
    TaskLabeling,
    LabelDefinitions,
    MinimumReplanDifficulty,
    MinimumAutoSubtaskDifficulty,
    MinimumRefactorDifficulty,
    MinimumReviewImpact,
    ReviewEffort,
    AutoReviewReworks,
    SaveGlobalDefaults,
    RerunOnboarding,
    GitRemotePushAfterTaskDelivery,
    GitPrUiPreview,
    GitHubEnabled,
    GitHubSyncNow,
    GitHubRepo,
    GitHubAutoStartLabel,
    GitHubDefaultWorkflow,
    GitHubCreateLabels,
    GitHubClaimOnStart,
    GitHubCreateForLocalTasks,
    GitHubBacklogLabel,
    GitHubInProgressLabel,
    GitHubPrMode,
    GitHubPrBase,
}

impl SettingsAction {
    pub(super) fn requires_review(self) -> bool {
        matches!(self, Self::ReviewEffort | Self::AutoReviewReworks)
    }

    pub(super) fn requires_classification(self) -> bool {
        matches!(self, Self::MinimumAutoSubtaskDifficulty)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum SettingsSelection {
    Role(usize),
    Action(SettingsAction),
}

impl SettingsSelection {
    pub(in crate::tui) fn action(self) -> Option<SettingsAction> {
        match self {
            Self::Role(_) => None,
            Self::Action(action) => Some(action),
        }
    }

    pub(in crate::tui) fn is_role(self) -> bool {
        matches!(self, Self::Role(_))
    }

    pub(in crate::tui) fn selected_role_index(self, role_count: usize) -> usize {
        match self {
            Self::Role(index) => index.min(role_count.saturating_sub(1)),
            Self::Action(_) => role_count.saturating_sub(1),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum SettingsColumn {
    Harness,
    Model,
    Effort,
    Speed,
    Approval,
}

impl SettingsColumn {
    const ORDER: [Self; 5] = [
        Self::Harness,
        Self::Model,
        Self::Effort,
        Self::Speed,
        Self::Approval,
    ];

    pub(in crate::tui) fn next(self) -> Self {
        cycle_value(&Self::ORDER, self, 1)
    }

    pub(in crate::tui) fn previous(self) -> Self {
        cycle_value(&Self::ORDER, self, -1)
    }

    pub(in crate::tui) const fn index(self) -> usize {
        match self {
            Self::Harness => 0,
            Self::Model => 1,
            Self::Effort => 2,
            Self::Speed => 3,
            Self::Approval => 4,
        }
    }

    pub(in crate::tui) const fn from_index(index: usize) -> Self {
        Self::ORDER[index % 5]
    }

    pub(in crate::tui) const fn label(self) -> &'static str {
        match self {
            Self::Harness => "Harness",
            Self::Model => "Model",
            Self::Effort => "Effort",
            Self::Speed => "Speed",
            Self::Approval => "Approval",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum PlanDifficultySide {
    Implement,
    Review,
}

impl PlanDifficultySide {
    pub(in crate::tui) const fn index(self) -> usize {
        match self {
            Self::Implement => 0,
            Self::Review => 1,
        }
    }

    pub(in crate::tui) const fn label(self) -> &'static str {
        match self {
            Self::Implement => "Implement",
            Self::Review => "Review",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum SettingsLayoutMode {
    Paired,
    Stacked,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct SettingsState {
    pub(in crate::tui) page: SettingsPage,
    pub(in crate::tui) github_index: usize,
    pub(in crate::tui) github_scroll: usize,
    pub(in crate::tui) github_help_scroll: usize,
    pub(in crate::tui) selection: SettingsSelection,
    pub(in crate::tui) selected_column: SettingsColumn,
    pub(in crate::tui) selected_side: PlanDifficultySide,
    pub(in crate::tui) layout_mode: SettingsLayoutMode,
    pub(in crate::tui) popover: Option<SettingsPopover>,
    pub(super) selection_removed: bool,
    pub(in crate::tui) prompts: PromptSettingsState,
}

impl Default for SettingsState {
    fn default() -> Self {
        Self {
            page: SettingsPage::General,
            github_index: 0,
            github_scroll: 0,
            github_help_scroll: 0,
            selection: SettingsSelection::Role(settings_first_general_role_index()),
            selected_column: SettingsColumn::Harness,
            // Preserve the historical Up-from-Preferences target until a
            // difficulty role in a paired row establishes a side.
            selected_side: PlanDifficultySide::Review,
            layout_mode: SettingsLayoutMode::Paired,
            popover: None,
            selection_removed: false,
            prompts: PromptSettingsState::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum SettingsPage {
    General,
    GitHub,
    Prompts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum PromptSettingsRegion {
    List,
    Editor,
    Reference,
}

impl PromptSettingsRegion {
    pub(in crate::tui) fn next(self) -> Self {
        match self {
            Self::List => Self::Editor,
            Self::Editor => Self::Reference,
            Self::Reference => Self::List,
        }
    }

    pub(in crate::tui) fn previous(self) -> Self {
        match self {
            Self::List => Self::Reference,
            Self::Editor => Self::List,
            Self::Reference => Self::Editor,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui) enum PromptLayoutMode {
    Narrow,
    #[default]
    Medium,
    Wide,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui) enum PromptFilterMode {
    #[default]
    All,
    Customized,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui) enum PromptWorkspaceTab {
    #[default]
    Template,
    Variables,
    Preview,
    Diff,
    Details,
    Uses,
}

impl PromptWorkspaceTab {
    pub(in crate::tui) fn to_reference_tab(self) -> Option<PromptReferenceTab> {
        match self {
            Self::Template => None,
            Self::Variables => Some(PromptReferenceTab::Variables),
            Self::Preview => Some(PromptReferenceTab::Preview),
            Self::Diff => Some(PromptReferenceTab::Diff),
            Self::Details => Some(PromptReferenceTab::Details),
            Self::Uses => Some(PromptReferenceTab::Uses),
        }
    }

    pub(in crate::tui) fn from_reference_tab(tab: PromptReferenceTab) -> Self {
        match tab {
            PromptReferenceTab::Variables => Self::Variables,
            PromptReferenceTab::Preview => Self::Preview,
            PromptReferenceTab::Diff => Self::Diff,
            PromptReferenceTab::Details => Self::Details,
            PromptReferenceTab::Uses => Self::Uses,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui) enum PromptReferenceTab {
    #[default]
    Variables,
    Preview,
    Diff,
    Details,
    Uses,
}

impl PromptReferenceTab {
    const ALL: [Self; 5] = [
        Self::Variables,
        Self::Preview,
        Self::Diff,
        Self::Details,
        Self::Uses,
    ];
    const SINGLE_MEMBER: [Self; 4] = [Self::Variables, Self::Preview, Self::Diff, Self::Details];

    pub(in crate::tui) fn available(has_multiple_members: bool) -> &'static [Self] {
        if has_multiple_members {
            &Self::ALL
        } else {
            &Self::SINGLE_MEMBER
        }
    }

    pub(in crate::tui) fn next(self, has_multiple_members: bool) -> Self {
        cycle_value(Self::available(has_multiple_members), self, 1)
    }

    pub(in crate::tui) fn previous(self, has_multiple_members: bool) -> Self {
        cycle_value(Self::available(has_multiple_members), self, -1)
    }

    pub(in crate::tui) fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|tab| *tab == self)
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum PromptHeaderAction {
    Save,
    Discard,
    Reset,
    KeepDrift,
    CompareDiff,
    InspectUses,
    ReloadExternal,
    OverwriteExternal,
    ToggleSelectedGroup,
    ResetSelectedGroup,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum PromptListItem {
    Group(String),
    Entry(PromptFamilyRowId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum PromptUnsavedAction {
    Continue(PromptSettingsContinuation),
    SelectItem(PromptListItem),
    ToggleGroup(String),
    SelectMember(usize),
    StartSearch,
    ClearSearch,
    ChangeFilter(PromptFilterMode),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum PromptUnsavedSaveState {
    Clean,
    WithWarnings,
    BlockedError,
    BlockedMixed,
    BlockedExternalConflict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum PromptConfirmationKind {
    ApplyWarnings {
        warnings: Vec<String>,
        mixed_members: Vec<String>,
    },
    ResetCurrent {
        title: String,
        member_count: usize,
    },
    ResetGroup {
        category: String,
        customized_count: usize,
    },
    ResetAll {
        customized_count: usize,
    },
    UnsavedChanges {
        title: String,
        save_state: PromptUnsavedSaveState,
        action: PromptUnsavedAction,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct PromptConfirmationModal {
    pub(in crate::tui) kind: PromptConfirmationKind,
    pub(in crate::tui) focused_button: usize,
    pub(in crate::tui) scroll: usize,
}

impl PromptConfirmationModal {
    pub(in crate::tui) fn new(kind: PromptConfirmationKind) -> Self {
        Self {
            kind,
            focused_button: 0,
            scroll: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum PromptSettingsContinuation {
    OpenFile(Utf8PathBuf, TabOpenMode),
    OpenDiff(Box<GitDiffTarget>, TabOpenMode),
    Page(SettingsPage),
    ActivateTab(u64),
    OpenCore(MainView),
    CloseTab(u64),
    ClosePane(u64),
}

pub(in crate::tui) const DEFAULT_COLLAPSED_PROMPT_GROUPS: &[&str] =
    &["Rework & Recovery", "System & Transport"];

#[derive(Debug, Clone)]
pub(in crate::tui) struct PromptSettingsState {
    pub(in crate::tui) catalog: Option<PromptCatalog>,
    pub(in crate::tui) selected_item: Option<PromptListItem>,
    pub(in crate::tui) list_scroll: usize,
    pub(in crate::tui) filter: String,
    pub(in crate::tui) filter_mode: PromptFilterMode,
    pub(in crate::tui) search_editing: bool,
    pub(in crate::tui) collapsed_groups: BTreeSet<String>,
    pub(in crate::tui) region: PromptSettingsRegion,
    pub(in crate::tui) layout_mode: PromptLayoutMode,
    pub(in crate::tui) workspace_tab: PromptWorkspaceTab,
    pub(in crate::tui) reference_tab: PromptReferenceTab,
    pub(in crate::tui) variable_selected: usize,
    pub(in crate::tui) member_selected: usize,
    pub(in crate::tui) draft: String,
    pub(in crate::tui) cursor: usize,
    pub(in crate::tui) editor_scroll: usize,
    pub(in crate::tui) reference_scrolls: [usize; 5],
    pub(in crate::tui) group_overview_scroll: usize,
    pub(in crate::tui) undo: Vec<(String, usize)>,
    pub(in crate::tui) redo: Vec<(String, usize)>,
    pub(in crate::tui) source_template_hash: String,
    pub(in crate::tui) acknowledged_warnings: Vec<String>,
    pub(in crate::tui) validation_error: Option<String>,
    pub(in crate::tui) draft_warnings: Vec<String>,
    pub(in crate::tui) confirmation: Option<PromptConfirmationModal>,
    pub(in crate::tui) external_signature: Option<(u64, u64)>,
    pub(in crate::tui) external_conflict: bool,
    pub(in crate::tui) source_mixed: bool,
    pub(in crate::tui) next_external_poll: Option<Instant>,
    pub(in crate::tui) external_poll_in_flight: bool,
    pub(in crate::tui) generation: u64,
}

impl Default for PromptSettingsState {
    fn default() -> Self {
        Self {
            catalog: None,
            selected_item: None,
            list_scroll: 0,
            filter: String::new(),
            filter_mode: PromptFilterMode::All,
            search_editing: false,
            collapsed_groups: DEFAULT_COLLAPSED_PROMPT_GROUPS
                .iter()
                .map(|group| (*group).to_owned())
                .collect(),
            region: PromptSettingsRegion::List,
            layout_mode: PromptLayoutMode::Medium,
            workspace_tab: PromptWorkspaceTab::Template,
            reference_tab: PromptReferenceTab::Variables,
            variable_selected: 0,
            member_selected: 0,
            draft: String::new(),
            cursor: 0,
            editor_scroll: 0,
            reference_scrolls: [0; 5],
            group_overview_scroll: 0,
            undo: Vec::new(),
            redo: Vec::new(),
            source_template_hash: String::new(),
            acknowledged_warnings: Vec::new(),
            validation_error: None,
            draft_warnings: Vec::new(),
            confirmation: None,
            external_signature: None,
            external_conflict: false,
            source_mixed: false,
            next_external_poll: None,
            external_poll_in_flight: false,
            generation: 0,
        }
    }
}

impl PromptSettingsState {
    pub(in crate::tui) fn selected_entry_row_id(&self) -> Option<&PromptFamilyRowId> {
        match self.selected_item.as_ref() {
            Some(PromptListItem::Entry(row_id)) => Some(row_id),
            _ => None,
        }
    }

    pub(in crate::tui) fn selected_group_name(&self) -> Option<&str> {
        match self.selected_item.as_ref() {
            Some(PromptListItem::Group(category)) => Some(category.as_str()),
            _ => None,
        }
    }

    pub(in crate::tui) fn auto_expand_groups(&self) -> bool {
        !self.filter.trim().is_empty() || self.filter_mode == PromptFilterMode::Customized
    }

    pub(in crate::tui) fn dirty(&self) -> bool {
        self.selected_entry_row_id().is_some()
            && prompt_content_hash(&self.draft) != self.source_template_hash
    }

    pub(in crate::tui) fn pending_family_draft(&self) -> bool {
        self.selected_entry_row_id().is_some() && (self.dirty() || self.source_mixed)
    }
}

#[derive(Debug, Clone)]
pub(in crate::tui) enum SettingsPopover {
    Harness {
        selected: usize,
    },
    Model {
        value: String,
        selected_entry: Option<usize>,
    },
    Effort {
        value: String,
        selected_entry: Option<usize>,
    },
    Speed {
        selected: usize,
    },
    Approval {
        selected: usize,
    },
    ChatDefaultApproval {
        selected: usize,
    },
    ModelQuestions {
        selected: usize,
    },
    DashboardTasks {
        selected: usize,
    },
    Theme {
        selected: usize,
    },
    LabelDefinitions {
        edit: DialogTextEditState,
    },
    AutoReviewReworks {
        selected: usize,
    },
    ReviewEffort {
        selected: usize,
    },
    ReviewImpact {
        selected: usize,
    },
    PlanClassification {
        selected: usize,
    },
    TaskLabeling {
        selected: usize,
    },
    MinimumDifficulty {
        action: SettingsAction,
        selected: usize,
    },
    GitHubPicker {
        action: SettingsAction,
        selected: usize,
    },
    GitHubText {
        field: GitHubSettingsField,
        edit: DialogTextEditState,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum GitHubSettingsField {
    Repo,
    AutoStartLabel,
    CreateLabels,
    BacklogLabel,
    InProgressLabel,
    PrBase,
}

impl GitHubSettingsField {
    pub(in crate::tui) const fn action(self) -> SettingsAction {
        match self {
            Self::Repo => SettingsAction::GitHubRepo,
            Self::AutoStartLabel => SettingsAction::GitHubAutoStartLabel,
            Self::CreateLabels => SettingsAction::GitHubCreateLabels,
            Self::BacklogLabel => SettingsAction::GitHubBacklogLabel,
            Self::InProgressLabel => SettingsAction::GitHubInProgressLabel,
            Self::PrBase => SettingsAction::GitHubPrBase,
        }
    }
}
