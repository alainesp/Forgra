use super::*;

pub(in crate::tui) const ACTIVITY_RAIL_WIDTH: u16 = 3;
pub(in crate::tui) const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(500);
const ACTIVITY_RAIL_TOP_ITEMS: [(u16, ActivityRailItem); 5] = [
    (0, ActivityRailItem::Explorer),
    (1, ActivityRailItem::Git),
    (2, ActivityRailItem::Backlog),
    (3, ActivityRailItem::ArchivedTasks),
    (4, ActivityRailItem::Charts),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum ActivityRailItem {
    Explorer,
    Git,
    Backlog,
    ArchivedTasks,
    Charts,
    Settings,
}

impl ActivityRailItem {
    pub(in crate::tui) fn side_panel(self) -> Option<SidePanel> {
        match self {
            Self::Explorer => Some(SidePanel::Explorer),
            Self::Git => Some(SidePanel::Git),
            Self::Backlog => Some(SidePanel::Backlog),
            Self::ArchivedTasks | Self::Charts | Self::Settings => None,
        }
    }

    pub(in crate::tui) fn main_view(self) -> Option<MainView> {
        match self {
            Self::ArchivedTasks => Some(MainView::ArchivedTasks),
            Self::Charts => Some(MainView::Charts),
            Self::Settings => Some(MainView::Settings),
            Self::Explorer | Self::Git | Self::Backlog => None,
        }
    }

    pub(in crate::tui) fn icons(self) -> ActivityRailIcons {
        match self {
            Self::Explorer => ActivityRailIcons {
                ascii: "E",
                unicode: "◫",
                nerd: "",
            },
            Self::Git => ActivityRailIcons {
                ascii: "G",
                unicode: "⑂",
                nerd: "",
            },
            Self::Backlog => ActivityRailIcons {
                ascii: "B",
                unicode: "≡",
                nerd: "",
            },
            Self::ArchivedTasks => ActivityRailIcons {
                ascii: "A",
                unicode: "▤",
                nerd: "",
            },
            Self::Charts => ActivityRailIcons {
                ascii: "C",
                unicode: "◔",
                nerd: "",
            },
            Self::Settings => ActivityRailIcons {
                ascii: "S",
                unicode: "⚙︎",
                nerd: "",
            },
        }
    }

    pub(in crate::tui) fn uses_left_column(self, mode: IconMode) -> bool {
        matches!((self, mode), (Self::Settings, IconMode::Unicode))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct ActivityRailIcons {
    ascii: &'static str,
    unicode: &'static str,
    nerd: &'static str,
}

impl ActivityRailIcons {
    pub(in crate::tui) fn for_mode(self, mode: IconMode) -> &'static str {
        match mode {
            IconMode::Ascii => self.ascii,
            IconMode::Unicode => self.unicode,
            IconMode::Nerd => self.nerd,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum ClickTarget {
    ExplorerRow(Utf8PathBuf),
    GitFile(GitChangeEntry),
    TabTitle(u64),
    GitRow(usize),
    History(HistorySelection, Option<u16>),
    ComposerPrompt {
        start: usize,
        end: usize,
    },
    MainContent {
        pane_id: u64,
        tab_id: u64,
        kind: MainContentHitKind,
    },
    Prompt {
        pane_id: u64,
        tab_id: u64,
        kind: PromptHitKind,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct GitActionHit {
    pub(in crate::tui) row_index: usize,
    pub(in crate::tui) action: GitPanelAction,
    pub(in crate::tui) x_start: u16,
    pub(in crate::tui) x_end: u16,
    pub(in crate::tui) y: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct BacklogActionHit {
    pub(in crate::tui) index: usize,
    pub(in crate::tui) x_start: u16,
    pub(in crate::tui) x_end: u16,
    pub(in crate::tui) y: u16,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct TabHit {
    pub(in crate::tui) pane_id: u64,
    pub(in crate::tui) id: u64,
    pub(in crate::tui) index: usize,
    pub(in crate::tui) x_start: u16,
    pub(in crate::tui) x_end: u16,
    pub(in crate::tui) close_x: u16,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct ActivityRailHit {
    pub(in crate::tui) item: ActivityRailItem,
    pub(in crate::tui) y: u16,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct RowHit {
    pub(in crate::tui) index: usize,
    pub(in crate::tui) y: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in crate::tui) enum WarningSource {
    Queue,
    QueueNotice,
    Git,
    Config,
    UiState,
    Notifications,
    WorkspaceOwner,
    ModelCatalog,
    HarnessLimits,
    TaskRecovery,
    Projection,
    Project,
    ProjectRegistry,
    Backlog,
    InteractiveSession,
    Crash,
    Worktree,
    ProviderHealth,
    TrackerSync,
    TrackerClaim,
    TrackerCreate,
    TrackerPlanSync,
    TrackerLabelSync,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct WarningIdentity {
    pub(in crate::tui) source: WarningSource,
    pub(in crate::tui) message: String,
    pub(in crate::tui) provider_check: Option<ProviderCheckKey>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct WarningCloseHit {
    pub(in crate::tui) pane_id: u64,
    pub(in crate::tui) tab_id: u64,
    pub(in crate::tui) area: Rect,
    pub(in crate::tui) warnings: Vec<WarningIdentity>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum MainContentHitKind {
    WarningOpenQueue,
    WarningOpenDoctor,
    WarningClose,
    QueueItem(usize),
    QueueAction(QueueAction),
    DashboardCard(TaskCardSelection),
    DashboardSubtaskBadge {
        selection: TaskCardSelection,
        child_id: Option<Uuid>,
    },
    Difficulty(TaskCardSelection, Uuid),
    DashboardAction {
        selection: TaskCardSelection,
        action: DashboardCardAction,
    },
    DashboardStepOutput {
        selection: TaskCardSelection,
        step_index: usize,
    },
    ChartsFilter(ChartsFilterKind),
    ChartView(ChartView),
    ChartRow(usize),
    DoctorCrashDelete(usize),
    TaskOutputArtifact(usize),
    HistoryHeading(u32),
    TaskOutputContent,
    TranscriptFold(FoldId),
    SettingsCell {
        role_index: usize,
        column: SettingsColumn,
    },
    SettingsAction(SettingsAction),
    GitHubLabel(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum TaskDetailHitScope {
    Dashboard,
    ArchivedTasks,
    Tab,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct ContentHitContext {
    pub(in crate::tui) pane_id: u64,
    pub(in crate::tui) tab_id: u64,
    pub(in crate::tui) scope: TaskDetailHitScope,
}

pub(in crate::tui) struct ListPopoverRender<'b> {
    pub(in crate::tui) title: &'static str,
    pub(in crate::tui) entries: &'b [String],
    pub(in crate::tui) selected: usize,
    pub(in crate::tui) hit_kind: fn(usize) -> PopoverHitKind,
    pub(in crate::tui) hint: Option<&'b str>,
}

pub(in crate::tui) struct EditorPopoverRender<'b> {
    pub(in crate::tui) title: &'static str,
    pub(in crate::tui) value: &'b str,
    pub(in crate::tui) selected_entry: Option<usize>,
    pub(in crate::tui) entries: &'b [PickerEntry],
    pub(in crate::tui) hit_kind: fn(usize) -> PopoverHitKind,
    pub(in crate::tui) model_picker: Option<ModelPickerKind>,
    pub(in crate::tui) hint: Option<&'b str>,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct MainContentHit {
    pub(in crate::tui) pane_id: u64,
    pub(in crate::tui) tab_id: u64,
    pub(in crate::tui) scope: TaskDetailHitScope,
    pub(in crate::tui) area: Rect,
    pub(in crate::tui) kind: MainContentHitKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum PromptHitKind {
    Page(SettingsPage),
    NarrowRegion(bool),
    Search,
    SearchClear,
    FilterChip(PromptFilterMode),
    ListViewport,
    GroupHeader(usize),
    PromptRow(usize),
    WorkspaceTab(PromptWorkspaceTab),
    ReferenceTab(PromptReferenceTab),
    HeaderAction(PromptHeaderAction),
    EditorBody,
    VariableChip(usize),
    VariableInsert(usize),
    ReferenceViewport,
    VariableRow(usize),
    PreviewMemberCycle,
    MemberRow(usize),
    ConfirmButton(usize),
    ConfirmBackdrop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct PromptHit {
    pub(in crate::tui) pane_id: u64,
    pub(in crate::tui) tab_id: u64,
    pub(in crate::tui) area: Rect,
    pub(in crate::tui) kind: PromptHitKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct DashboardCardTextSelectionTarget {
    pub(in crate::tui) pane_id: u64,
    pub(in crate::tui) tab_id: u64,
    pub(in crate::tui) scope: TaskDetailHitScope,
    pub(in crate::tui) selection: TaskCardSelection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum DashboardProgressReading {
    Checklist,
    Agents,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct DashboardProgressHit {
    pub(in crate::tui) pane_id: u64,
    pub(in crate::tui) tab_id: u64,
    pub(in crate::tui) selection: TaskCardSelection,
    pub(in crate::tui) task_id: Option<Uuid>,
    pub(in crate::tui) source: crate::tui::dashboard::DashboardProgressSource,
    pub(in crate::tui) reading: DashboardProgressReading,
    pub(in crate::tui) area: Rect,
    pub(in crate::tui) card_area: Rect,
}

// Shared per-dialog view state for Agent Progress (centered and
// Dashboard-anchored). Owns scroll bookkeeping, the set of expanded
// subagent task IDs, the latest visible task-toggle rectangles, and the
// latest rendered dialog area. Entirely in memory; never persisted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::tui) struct ProgressViewState {
    pub(in crate::tui) offset: usize,
    pub(in crate::tui) rows: ReadingRows,
    pub(in crate::tui) expanded: std::collections::BTreeSet<String>,
    pub(in crate::tui) toggles: Vec<(String, Rect)>,
    pub(in crate::tui) rendered: Option<Rect>,
    pub(in crate::tui) generation: u64,
}

// In-memory state for one inline Agent Progress panel in Expanded progress
// mode. Expansion and manual scroll are independent per source and never
// persisted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::tui) struct InlineProgressViewState {
    pub(in crate::tui) view: ProgressViewState,
    pub(in crate::tui) manual_scroll: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct DashboardInlineProgressHit {
    pub(in crate::tui) pane_id: u64,
    pub(in crate::tui) tab_id: u64,
    pub(in crate::tui) selection: TaskCardSelection,
    pub(in crate::tui) task_id: Option<Uuid>,
    pub(in crate::tui) source: crate::tui::dashboard::DashboardProgressSource,
    pub(in crate::tui) area: Rect,
    pub(in crate::tui) overflows: bool,
}

// Transient Dashboard progress dialog: the original progress target plus
// its own view state. The target is matched against freshly generated
// progress hits on every frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct DashboardProgressDialog {
    pub(in crate::tui) target: DashboardProgressHit,
    pub(in crate::tui) view: ProgressViewState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct DashboardCardTextBodyHit {
    pub(in crate::tui) pane_id: u64,
    pub(in crate::tui) tab_id: u64,
    pub(in crate::tui) target: DashboardCardTextSelectionTarget,
    pub(in crate::tui) area: Rect,
    pub(in crate::tui) row_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum PopoverHitKind {
    CommandPaletteEntry(usize),
    SettingsPopoverBody,
    SettingsHarnessEntry(usize),
    SettingsModelEntry(usize),
    SettingsEffortEntry(usize),
    SettingsSpeedEntry(usize),
    SettingsApprovalEntry(usize),
    ThemeOption(usize),
    ChatDefaultApprovalOption(usize),
    ModelQuestionsOption(usize),
    DashboardTasksOption(usize),
    ReviewImpactOption(usize),
    PlanClassificationOption(usize),
    TaskLabelingOption(usize),
    ReviewEffortOption(usize),
    AutoReviewReworksOption(usize),
    MinimumDifficultyOption(usize),
    GitHubOption(usize),
    ChartsPickerEntry(usize),
    ChartPickerAction(ChartPickerAction),
    ComposerModeEntry(usize),
    ComposerTargetEntry(usize),
    ComposerModelPreset(usize),
    ComposerEffortEntry(usize),
    ComposerSpeedEntry(usize),
    ComposerWorkflowHarnessEntry(usize),
    ComposerWorkflowModelEntry(usize),
    ComposerWorkflowEffortEntry(usize),
    ComposerWorkflowSpeedEntry(usize),
    ComposerWorkflowApprovalEntry(usize),
    ComposerWorkflowTitleMenuEntry(usize),
    ComposerWorkflowTitleMenuTrailingAction(usize),
    ComposerWorkflowSkillEntry(usize),
    ComposerWorkflowDifficulty(usize),
    ComposerWorkflowDifficultyBody,
    ComposerWorkflowPlanAuxiliaryBody,
    ComposerWorkflowPlanAuxiliaryToggle,
    ComposerWorkflowProfilesBody,
    ComposerSlashCommand(usize),
    ComposerFileMention(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum ConfirmationButton {
    Confirm,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct ConfirmationButtonHit {
    pub(in crate::tui) button: ConfirmationButton,
    pub(in crate::tui) area: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum StepFailureDialogButton {
    OpenRun,
    Dismiss,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct StepFailureDialogButtonHit {
    pub(in crate::tui) button: StepFailureDialogButton,
    pub(in crate::tui) area: Rect,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct DialogBodyHit {
    pub(in crate::tui) dialog_area: Rect,
    pub(in crate::tui) content_area: Rect,
    pub(in crate::tui) text_area: Rect,
    pub(in crate::tui) viewport_height: u16,
    pub(in crate::tui) scroll: usize,
    pub(in crate::tui) row_count: usize,
    pub(in crate::tui) max_scroll: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::tui) struct StepFailureDialogHits {
    pub(in crate::tui) buttons: Vec<StepFailureDialogButtonHit>,
    pub(in crate::tui) body: Option<DialogBodyHit>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum CompletionResultDialogButton {
    ApproveFix,
    TryAgain,
    OpenQueue,
    OpenRun,
    PreviewUi,
    VisualSummary,
    Continue,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct CompletionResultDialogButtonHit {
    pub(in crate::tui) button: CompletionResultDialogButton,
    pub(in crate::tui) area: Rect,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::tui) struct CompletionResultDialogHits {
    pub(in crate::tui) buttons: Vec<CompletionResultDialogButtonHit>,
    pub(in crate::tui) body: Option<DialogBodyHit>,
}

#[derive(Debug, Clone)]
pub(in crate::tui) enum CompletionResult {
    Plan(PlanDocument),
    Difficulty(String, crate::tui::model_execution::Forecast),
    Markdown(String),
    Implementation(ImplementationResult, ImplementationPresentation),
    Tests(TestsDialogResult),
    Review(ReviewResultV3, crate::workflows::types::ReviewMinimum),
    Git(crate::workflows::types::CommitMessage),
    Json(String),
    Unavailable(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum ImplementationBaseline {
    Implement,
    Rework(u32),
    Unknown,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui) enum ImplementationPresentation {
    #[default]
    Cumulative,
    Refactor(ImplementationBaseline),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct TaskCardDialogOwner {
    pub(in crate::tui) scope: TaskDetailHitScope,
    pub(in crate::tui) selection: TaskCardSelection,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct ImplementReturn {
    pub(in crate::tui) opened: Instant,
    pub(in crate::tui) pane: u64,
    pub(in crate::tui) tab: u64,
    pub(in crate::tui) owner: Option<TaskCardDialogOwner>,
    pub(in crate::tui) owner_task: Option<Uuid>,
    pub(in crate::tui) reading: Option<(DialogBodySelectionTarget, DialogReading)>,
    pub(in crate::tui) dialog: ImplementDialog,
}

#[derive(Debug, Clone)]
pub(in crate::tui) enum ImplementDialog {
    Approval(Box<UserQuestionDialog>, u32, Box<UserQuestionDraftState>),
    Preview(Box<CompletionResultDialog>),
}

/// In-memory UI-preview summary for a completed `git` step, populated
/// from task metadata when a dialog is built so rendering stays disk-free.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct GitStepUiPreviewSummary {
    pub(in crate::tui) preview_id: Uuid,
    pub(in crate::tui) snapshot_dir: Option<Utf8PathBuf>,
    pub(in crate::tui) change_count: usize,
    pub(in crate::tui) warning: Option<String>,
}

impl GitStepUiPreviewSummary {
    pub(in crate::tui) fn from_ref(
        task_dir: &Utf8Path,
        preview_ref: &crate::artifacts::TaskUiPreviewRef,
    ) -> Self {
        Self {
            preview_id: preview_ref.preview_id,
            snapshot_dir: (!preview_ref.snapshot_dir.is_empty())
                .then(|| task_dir.join(&preview_ref.snapshot_dir)),
            change_count: preview_ref.change_count,
            warning: preview_ref.warning.clone(),
        }
    }

    pub(in crate::tui) fn status_line(&self) -> String {
        if let Some(warning) = &self.warning {
            format!("UI Preview warning: {warning}")
        } else if self.change_count == 0 {
            "UI Preview: No visual UI changes detected".to_owned()
        } else {
            format!(
                "UI Preview: {} visual change(s) captured",
                self.change_count
            )
        }
    }
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct CompletionResultDialog {
    pub(in crate::tui) fix_approval: Option<mpsc::Sender<()>>,
    pub(in crate::tui) fix_origin: Option<crate::diagnostic::Origin>,
    pub(in crate::tui) history: Option<std::sync::Arc<crate::tui::model_execution::StepHistory>>,
    pub(in crate::tui) task_id: Uuid,
    pub(in crate::tui) step_id: String,
    pub(in crate::tui) title: String,
    pub(in crate::tui) difficulty: Option<(crate::artifacts::Difficulty, Option<u8>)>,
    pub(in crate::tui) execution: Option<u32>,
    pub(in crate::tui) origin: Option<TaskCardDialogOwner>,
    /// A retained worktree or saved patch exists for this step (computed from
    /// in-memory metadata at construction so rendering stays disk-free).
    pub(in crate::tui) preview_available: bool,
    pub(in crate::tui) ui_preview_summary: Option<GitStepUiPreviewSummary>,
    pub(in crate::tui) result: CompletionResult,
    pub(in crate::tui) plan_reading: PlanReading,
    pub(in crate::tui) body_scroll: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct FeatureSuggestionDialogItem {
    pub(in crate::tui) suggestion: FeatureSuggestion,
    pub(in crate::tui) added: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui) enum FeatureSuggestionFilter {
    #[default]
    All,
    Sourced,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct FeatureSuggestionsDialog {
    pub(in crate::tui) task_id: Uuid,
    pub(in crate::tui) features: Vec<FeatureSuggestionDialogItem>,
    pub(in crate::tui) filter: FeatureSuggestionFilter,
    pub(in crate::tui) selected: usize,
    /// Combined (inline) scroll offset in rows.
    pub(in crate::tui) scroll: usize,
    /// Split-view list pane scroll offset in rows.
    pub(in crate::tui) list_scroll: usize,
    /// Split-view detail pane scroll offset in rows.
    pub(in crate::tui) detail_scroll: usize,
    /// Suggestion the detail scroll belongs to; a change resets detail reading.
    pub(in crate::tui) detail_selected: Option<usize>,
    /// Set when a handler changes selection so the next frame keeps the row visible.
    pub(in crate::tui) reveal_selection: bool,
    /// Inner size seen at the previous render, used to reflow on resize only.
    pub(in crate::tui) last_inner_width: u16,
    pub(in crate::tui) last_inner_height: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct FeatureSuggestionsLayoutInfo {
    pub(in crate::tui) split: bool,
    pub(in crate::tui) detail_pinned: bool,
    pub(in crate::tui) inner_width: u16,
    pub(in crate::tui) list_width: u16,
    pub(in crate::tui) detail_width: u16,
    pub(in crate::tui) list_row_count: usize,
    pub(in crate::tui) list_viewport: usize,
    pub(in crate::tui) detail_row_count: usize,
    pub(in crate::tui) detail_viewport: usize,
    pub(in crate::tui) combined_row_count: usize,
    pub(in crate::tui) combined_viewport: usize,
    /// Inline only: row where the selected detail sections start.
    pub(in crate::tui) detail_start: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct FeatureSuggestionAddHit {
    pub(in crate::tui) index: usize,
    pub(in crate::tui) area: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct FeatureSuggestionRowHit {
    pub(in crate::tui) index: usize,
    pub(in crate::tui) area: Rect,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::tui) struct FeatureSuggestionsDialogHits {
    pub(in crate::tui) rows: Vec<FeatureSuggestionRowHit>,
    pub(in crate::tui) adds: Vec<FeatureSuggestionAddHit>,
    pub(in crate::tui) body: Option<DialogBodyHit>,
    pub(in crate::tui) filter_all: Option<Rect>,
    pub(in crate::tui) filter_sourced: Option<Rect>,
    pub(in crate::tui) add_all: Option<Rect>,
    pub(in crate::tui) list_area: Option<Rect>,
    pub(in crate::tui) detail_area: Option<Rect>,
    pub(in crate::tui) info: Option<FeatureSuggestionsLayoutInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum AuditFindingCreatedTask {
    Backlog(Uuid),
    Queued(Uuid),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct AuditFindingDialogItem {
    pub(in crate::tui) finding: AuditCodebaseFinding,
    pub(in crate::tui) created: Option<AuditFindingCreatedTask>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum AuditFindingAction {
    Backlog,
    Enqueue,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui) enum AuditCardFilter {
    #[default]
    Actionable,
    All,
}

impl AuditCardFilter {
    pub(in crate::tui) fn label(self) -> &'static str {
        match self {
            Self::Actionable => "actionable",
            Self::All => "all",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct AuditFindingsDialog {
    pub(in crate::tui) summary_task_id: Uuid,
    pub(in crate::tui) target: Utf8PathBuf,
    pub(in crate::tui) workflow_id: String,
    pub(in crate::tui) options: TaskOptions,
    pub(in crate::tui) summary: String,
    pub(in crate::tui) empty_message: Option<String>,
    pub(in crate::tui) min_severity: Option<AuditSeverity>,
    pub(in crate::tui) findings: Vec<AuditFindingDialogItem>,
    pub(in crate::tui) gaps: Vec<AuditCodebaseGap>,
    pub(in crate::tui) filter: AuditCardFilter,
    pub(in crate::tui) selected: usize,
    pub(in crate::tui) selected_action: AuditFindingAction,
    pub(in crate::tui) scroll: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct AuditFindingActionHit {
    pub(in crate::tui) index: usize,
    pub(in crate::tui) action: AuditFindingAction,
    pub(in crate::tui) area: Rect,
    pub(in crate::tui) enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct AuditFindingRowHit {
    pub(in crate::tui) index: usize,
    pub(in crate::tui) area: Rect,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::tui) struct AuditFindingsDialogHits {
    pub(in crate::tui) rows: Vec<AuditFindingRowHit>,
    pub(in crate::tui) actions: Vec<AuditFindingActionHit>,
    pub(in crate::tui) body: Option<DialogBodyHit>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct DialogSubtaskIndicator {
    pub(in crate::tui) index: usize,
    pub(in crate::tui) total: usize,
}

#[derive(Debug, Clone, Copy)]
pub(in crate::tui) struct DialogAnchor {
    pub(in crate::tui) task_card: bool,
    pub(in crate::tui) card_area: Rect,
    pub(in crate::tui) connector_style: Style,
    pub(in crate::tui) ownership_arrow: bool,
    pub(in crate::tui) subtask_indicator: Option<DialogSubtaskIndicator>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum DashboardCardAction {
    MoveToFront(queue_order::Launch),
    Favorite(bool),
    Abort,
    Resume,
    Apply,
    Queue,
    Cleanup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum QueueAction {
    Fix(crate::diagnostic::Origin),
    Retry,
    Confirm,
    Cancel,
    Refresh,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum TaskOutputAction {
    Steering(composer::steering::Action),
    Continue,
    OpenArtifactsFolder,
    CopySelectedArtifactFile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct TaskOutputActionHit {
    pub(in crate::tui) tab_id: u64,
    pub(in crate::tui) action: TaskOutputAction,
    pub(in crate::tui) area: Rect,
    pub(in crate::tui) enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum ApprovalButton {
    RunSubtasks,
    Continue,
    ViewDiffs,
    PreviewUi,
    VisualSummary,
    Retry,
    Block,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct ApprovalButtonHit {
    pub(in crate::tui) button: ApprovalButton,
    pub(in crate::tui) area: Rect,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct ApprovalBodyHit {
    pub(in crate::tui) provider_button: Option<Rect>,
    pub(in crate::tui) model_button: Option<Rect>,
    pub(in crate::tui) effort_button: Option<Rect>,
    pub(in crate::tui) effort_rows: Vec<(Rect, usize)>,
    pub(in crate::tui) key: UserQuestionKey,
    pub(in crate::tui) task_id: Uuid,
    pub(in crate::tui) step_id: String,
    pub(in crate::tui) dialog_area: Rect,
    pub(in crate::tui) body_area: Rect,
    pub(in crate::tui) text_area: Rect,
    pub(in crate::tui) viewport_height: u16,
    pub(in crate::tui) scroll: usize,
    pub(in crate::tui) wrapped_row_count: usize,
    pub(in crate::tui) max_scroll: usize,
    pub(in crate::tui) review_checkbox_rows: Vec<usize>,
    pub(in crate::tui) conflict_links: Vec<ConflictLink>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct UserQuestionOptionHit {
    pub(in crate::tui) key: UserQuestionKey,
    pub(in crate::tui) task_id: Uuid,
    pub(in crate::tui) step_id: String,
    pub(in crate::tui) option_index: usize,
    pub(in crate::tui) area: Rect,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct UserQuestionDetailsToggleHit {
    pub(in crate::tui) key: UserQuestionKey,
    pub(in crate::tui) task_id: Uuid,
    pub(in crate::tui) step_id: String,
    pub(in crate::tui) area: Rect,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct ExplanationHit {
    pub(in crate::tui) key: UserQuestionKey,
    pub(in crate::tui) task_id: Uuid,
    pub(in crate::tui) step_id: String,
    pub(in crate::tui) area: Rect,
    pub(in crate::tui) text_area: Rect,
    pub(in crate::tui) viewport_height: usize,
    pub(in crate::tui) total_rows: usize,
    pub(in crate::tui) overflows: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct QuestionRegionHit {
    pub(in crate::tui) key: UserQuestionKey,
    pub(in crate::tui) task_id: Uuid,
    pub(in crate::tui) step_id: String,
    pub(in crate::tui) area: Rect,
    pub(in crate::tui) overflows: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::tui) struct UserQuestionDialogHits {
    pub(in crate::tui) approval_buttons: Vec<ApprovalButtonHit>,
    pub(in crate::tui) approval_body: Option<ApprovalBodyHit>,
    pub(in crate::tui) details_toggle: Option<UserQuestionDetailsToggleHit>,
    pub(in crate::tui) option_hits: Vec<UserQuestionOptionHit>,
    pub(in crate::tui) cursor_target: Option<Position>,
    pub(in crate::tui) model_picker: Option<ModelPickerHit>,
    pub(in crate::tui) explanation: Option<ExplanationHit>,
    pub(in crate::tui) question_region: Option<QuestionRegionHit>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum ModalDialogNoticeKind {
    Approval,
    Question,
    Confirmation,
    StepFailure,
    CompletionResult,
    FeatureSuggestions,
    AuditFindings,
}

impl ModalDialogNoticeKind {
    pub(in crate::tui) fn label(self) -> &'static str {
        match self {
            Self::Approval => "Approval",
            Self::Question => "Question",
            Self::Confirmation => "Confirmation",
            Self::StepFailure => "Step failure",
            Self::CompletionResult => "Completion",
            Self::FeatureSuggestions => "Suggestions",
            Self::AuditFindings => "Audit findings",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct ModalDialogNotice {
    pub(in crate::tui) kind: ModalDialogNoticeKind,
    pub(in crate::tui) count: usize,
}

impl ModalDialogNotice {
    pub(in crate::tui) fn label(&self) -> String {
        if self.count == 1 {
            format!("{} waiting", self.kind.label())
        } else {
            format!("{} dialogs waiting", self.count)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum VisibleNonQuestionModal {
    Confirmation { message: String },
    StepFailure { task_id: Uuid, step_id: String },
    CompletionResult { task_id: Uuid, step_id: String },
    FeatureSuggestions { task_id: Uuid },
    AuditFindings { summary_task_id: Uuid },
}

impl VisibleNonQuestionModal {
    pub(in crate::tui) fn dialog(&self) -> VisibleModalDialog {
        match self {
            Self::Confirmation { .. } => VisibleModalDialog::Confirmation,
            Self::StepFailure { .. } => VisibleModalDialog::StepFailure,
            Self::CompletionResult { .. } => VisibleModalDialog::CompletionResult,
            Self::FeatureSuggestions { .. } => VisibleModalDialog::FeatureSuggestions,
            Self::AuditFindings { .. } => VisibleModalDialog::AuditFindings,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum VisibleModalDialog {
    ProtectedUserQuestion,
    Confirmation,
    UserQuestion,
    StepFailure,
    CompletionResult,
    FeatureSuggestions,
    AuditFindings,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct UserQuestionDialog {
    pub(in crate::tui) failed_git: bool,
    pub(in crate::tui) failed_plan: bool,
    pub(in crate::tui) finish_without_patch: bool,
    pub(crate) explain: Option<Box<crate::user_questions::ExplainIdentity>>,
    pub(in crate::tui) key: UserQuestionKey,
    pub(in crate::tui) question_path: Option<String>,
    pub(in crate::tui) task_id: Uuid,
    pub(in crate::tui) step_id: String,
    pub(in crate::tui) question: String,
    pub(in crate::tui) presentation: UserQuestionPresentation,
    pub(in crate::tui) options: Vec<UserQuestionOption>,
    pub(in crate::tui) checkpoint_body: Option<CheckpointBody>,
    pub(in crate::tui) ui_preview_summary: Option<GitStepUiPreviewSummary>,
    pub(in crate::tui) live_task_key: Option<TaskKey>,
    pub(in crate::tui) question_kind: Option<HarnessQuestionKind>,
    pub(in crate::tui) restored_indices: Vec<usize>,
}

impl UserQuestionDialog {
    pub(in crate::tui) fn conflict_review(&self) -> Option<DisplayedConflictReview> {
        match &self.checkpoint_body {
            Some(CheckpointBody::ConflictScope(body, review)) => Some(DisplayedConflictReview {
                review: *review,
                verified: body.is_ok(),
            }),
            _ => None,
        }
    }

    pub(in crate::tui) fn acp_request_token(&self) -> Option<&str> {
        self.question_kind
            .filter(|kind| kind.correlated())
            .and_then(|_| crate::acp::question_request_token(&self.question))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum TestsDialogResult {
    Available(RunTestsResult),
    Unavailable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum CheckpointBody {
    Plan {
        execution: Option<u32>,
        document: Option<PlanDocument>,
    },
    ConflictScope(
        Result<Arc<ConflictPresentation>, String>,
        crate::artifacts::ConflictReview,
    ),
    Markdown(String),
    Text(String),
    Implementation(ImplementationResult, ImplementationPresentation),
    Tests {
        result: TestsDialogResult,
        retry_required: bool,
    },
    CommitMessage(crate::workflows::types::CommitMessage),
    Review(crate::task_runner::ReviewCheckpoint),
    GitConflictResolution(Arc<ConflictPresentation>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::enum_variant_names)]
pub(in crate::tui) enum ModelPickerKind {
    ComposerModel,
    ComposerWorkflowModel,
    SettingsModel,
    PlanReviewModel,
    ReworkModel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct ModelPickerHit {
    pub(in crate::tui) kind: ModelPickerKind,
    pub(in crate::tui) area: Rect,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct PopoverHit {
    pub(in crate::tui) area: Rect,
    pub(in crate::tui) kind: PopoverHitKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct FooterFieldHit {
    pub(in crate::tui) view: LimitsView,
    pub(in crate::tui) field: FooterField,
    pub(in crate::tui) area: Rect,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui) enum LimitsView {
    #[default]
    Overview,
    Codex,
    Claude,
    Muse,
    Antigravity,
    OpenCode,
    Copilot,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::tui) struct HarnessLimitsOverlay {
    pub(in crate::tui) codex_read_due: bool,
    pub(in crate::tui) positions: ReadingRows,
    pub(in crate::tui) view: LimitsView,
    pub(in crate::tui) confirmation: Option<BankedResetConfirmation>,
    pub(in crate::tui) anchor: Rect,
    pub(in crate::tui) area: Option<Rect>,
    pub(in crate::tui) scroll: usize,
    pub(in crate::tui) viewport_rows: usize,
    pub(in crate::tui) max_scroll: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct BranchPickerRowHit {
    pub(in crate::tui) index: usize,
    pub(in crate::tui) area: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct ProjectPickerRowHit {
    pub(in crate::tui) index: usize,
    pub(in crate::tui) area: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum PopoverMouseResult {
    None,
    Dismissed,
    Consumed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum GitDiffControlAction {
    LayoutAuto,
    LayoutSplit,
    LayoutUnified,
    ToggleCollapse,
    PreviousHunk,
    NextHunk,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct GitDiffControlHit {
    pub(in crate::tui) tab_id: u64,
    pub(in crate::tui) action: GitDiffControlAction,
    pub(in crate::tui) x_start: u16,
    pub(in crate::tui) x_end: u16,
    pub(in crate::tui) y: u16,
    pub(in crate::tui) enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct GitDiffRowHit {
    pub(in crate::tui) tab_id: u64,
    pub(in crate::tui) display_index: usize,
    pub(in crate::tui) area: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct GitDiffFoldHit {
    pub(in crate::tui) tab_id: u64,
    pub(in crate::tui) display_index: usize,
    pub(in crate::tui) direction: FoldRevealDirection,
    pub(in crate::tui) area: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct CodexComposerControlHit {
    pub(in crate::tui) tab_id: u64,
    pub(in crate::tui) area: Rect,
    pub(in crate::tui) enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct CodexSessionTranscriptBodyHit {
    pub(in crate::tui) tab_id: u64,
    pub(in crate::tui) area: Rect,
    pub(in crate::tui) scroll: usize,
    pub(in crate::tui) row_count: usize,
}

#[derive(Debug, Clone, Copy)]
pub(in crate::tui) struct OnboardingBodyHit {
    pub(in crate::tui) body_area: Rect,
    pub(in crate::tui) viewport_height: u16,
    pub(in crate::tui) max_scroll: usize,
}

#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct UiLayout {
    pub(in crate::tui) progress_hits: Vec<(Rect, u64)>,
    pub(in crate::tui) main_content: Option<Rect>,
    pub(in crate::tui) composer: Option<Rect>,
    pub(in crate::tui) composer_access: Option<Rect>,
    pub(in crate::tui) pending_header_permissions: Option<permissions::Displayed>,
    pub(in crate::tui) commit_cancel: Option<Rect>,
    pub(in crate::tui) reply_hit: Option<(u64, Uuid, Rect)>,
    pub(in crate::tui) plan_ready_hit: Option<(u64, u64, Rect)>,
    pub(in crate::tui) composer_prompt: Option<Rect>,
    pub(in crate::tui) activity_rail: Option<Rect>,
    pub(in crate::tui) side_panel: Option<Rect>,
    pub(in crate::tui) side_splitter_x: Option<u16>,
    pub(in crate::tui) tab_hits: Vec<TabHit>,
    pub(in crate::tui) pane_hits: Vec<PaneHit>,
    pub(in crate::tui) composer_control_hits: Vec<ComposerControlHit>,
    pub(in crate::tui) composer_toggle: Option<Rect>,
    pub(in crate::tui) composer_dialog_notice_hit: Option<Rect>,
    pub(in crate::tui) composer_workflow_field_hits: Vec<ComposerWorkflowFieldHit>,
    pub(in crate::tui) composer_workflow_title_hits: Vec<ComposerWorkflowTitleHit>,
    pub(in crate::tui) composer_workflow_collapse_hits: Vec<ComposerWorkflowCollapseHit>,
    pub(in crate::tui) composer_workflow_profile_hits: Vec<ComposerWorkflowProfileHit>,
    pub(in crate::tui) composer_workflow_plan_auxiliary_hits: Vec<ComposerWorkflowPlanAuxiliaryHit>,
    pub(in crate::tui) composer_workflow_profiles_dialog: Option<Rect>,
    pub(in crate::tui) composer_workflow_preview_area: Option<Rect>,
    pub(in crate::tui) activity_rail_hits: Vec<ActivityRailHit>,
    pub(in crate::tui) explorer_row_hits: Vec<RowHit>,
    pub(in crate::tui) backlog_row_hits: Vec<RowHit>,
    pub(in crate::tui) backlog_action_hits: Vec<BacklogActionHit>,
    pub(in crate::tui) backlog_sync_hit: Option<Rect>,
    pub(in crate::tui) git_row_hits: Vec<RowHit>,
    pub(in crate::tui) git_history_row_hits: Vec<(u16, HistorySelection)>,
    pub(in crate::tui) git_history_splitter_y: Option<u16>,
    pub(in crate::tui) git_action_hits: Vec<GitActionHit>,
    pub(in crate::tui) task_link_hits: Vec<TaskLinkHit>,
    pub(in crate::tui) task_output_action_hits: Vec<TaskOutputActionHit>,
    pub(in crate::tui) role_panels: Vec<Rect>,
    pub(in crate::tui) preference_panels: Vec<Rect>,
    pub(in crate::tui) main_content_hits: Vec<MainContentHit>,
    pub(in crate::tui) dashboard_step_targets: Vec<crate::tui::dashboard::DashboardCardStepTargets>,
    pub(in crate::tui) dashboard_progress_hits: Vec<DashboardProgressHit>,
    pub(in crate::tui) dashboard_inline_progress_hits: Vec<DashboardInlineProgressHit>,
    pub(in crate::tui) warning_close_hits: Vec<WarningCloseHit>,
    pub(in crate::tui) prompt_hits: Vec<PromptHit>,
    pub(in crate::tui) dashboard_card_text_body_hits: Vec<DashboardCardTextBodyHit>,
    pub(in crate::tui) popover_hits: Vec<PopoverHit>,
    pub(in crate::tui) model_picker: Option<ModelPickerHit>,
    pub(in crate::tui) banked_reset_hits: Vec<Rect>,
    pub(in crate::tui) footer_field_hits: Vec<FooterFieldHit>,
    pub(in crate::tui) branch_picker_area: Option<Rect>,
    pub(in crate::tui) branch_picker_row_hits: Vec<BranchPickerRowHit>,
    pub(in crate::tui) project_picker_area: Option<Rect>,
    pub(in crate::tui) project_picker_row_hits: Vec<ProjectPickerRowHit>,
    pub(in crate::tui) confirmation_button_hits: Vec<ConfirmationButtonHit>,
    pub(in crate::tui) step_failure_button_hits: Vec<StepFailureDialogButtonHit>,
    pub(in crate::tui) step_failure_body_hit: Option<DialogBodyHit>,
    pub(in crate::tui) completion_result_button_hits: Vec<CompletionResultDialogButtonHit>,
    pub(in crate::tui) completion_result_body_hit: Option<DialogBodyHit>,
    pub(in crate::tui) feature_suggestion_row_hits: Vec<FeatureSuggestionRowHit>,
    pub(in crate::tui) feature_suggestion_add_hits: Vec<FeatureSuggestionAddHit>,
    pub(in crate::tui) feature_suggestions_body_hit: Option<DialogBodyHit>,
    pub(in crate::tui) feature_suggestion_filter_all_hit: Option<Rect>,
    pub(in crate::tui) feature_suggestion_filter_sourced_hit: Option<Rect>,
    pub(in crate::tui) feature_suggestion_add_all_hit: Option<Rect>,
    pub(in crate::tui) feature_suggestion_list_area: Option<Rect>,
    pub(in crate::tui) feature_suggestion_detail_area: Option<Rect>,
    pub(in crate::tui) feature_suggestions_layout_info: Option<FeatureSuggestionsLayoutInfo>,
    pub(in crate::tui) audit_finding_row_hits: Vec<AuditFindingRowHit>,
    pub(in crate::tui) audit_finding_action_hits: Vec<AuditFindingActionHit>,
    pub(in crate::tui) audit_findings_body_hit: Option<DialogBodyHit>,
    pub(in crate::tui) approval_button_hits: Vec<ApprovalButtonHit>,
    pub(in crate::tui) approval_body_hit: Option<ApprovalBodyHit>,
    pub(in crate::tui) onboarding_actions: Vec<(Rect, OnboardingAction)>,
    pub(in crate::tui) onboarding_body_hit: Option<OnboardingBodyHit>,
    pub(in crate::tui) details_toggle_hit: Option<UserQuestionDetailsToggleHit>,
    pub(in crate::tui) user_question_option_hits: Vec<UserQuestionOptionHit>,
    pub(in crate::tui) explanation_hit: Option<ExplanationHit>,
    pub(in crate::tui) question_region_hit: Option<QuestionRegionHit>,
    pub(in crate::tui) displayed_acp_request: Option<String>,
    pub(in crate::tui) displayed_question_path: Option<String>,
    pub(in crate::tui) displayed_conflict_review: Option<DisplayedConflictReview>,
    pub(in crate::tui) git_diff_control_hits: Vec<GitDiffControlHit>,
    pub(in crate::tui) git_diff_row_hits: Vec<GitDiffRowHit>,
    pub(in crate::tui) git_diff_fold_hits: Vec<GitDiffFoldHit>,
    pub(in crate::tui) codex_composer_control_hits: Vec<CodexComposerControlHit>,
    pub(in crate::tui) new_output_hits: Vec<(Rect, u64, NewOutputTarget)>,
    pub(in crate::tui) codex_session_transcript_body_hits: Vec<CodexSessionTranscriptBodyHit>,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct ImagePress {
    pub position: (u16, u16),
    pub tab: Option<u64>,
    pub modal: Option<VisibleModalDialog>,
    pub target: model_images::Press,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum DialogFilePress {
    Implement(SavedDiff),
    Conflict {
        key: UserQuestionKey,
        review: DisplayedConflictReview,
        position: SelectableTextPosition,
        destination: usize,
    },
}

#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct MouseState {
    pub(in crate::tui) image_press: Option<ImagePress>,
    pub(in crate::tui) file_press: Option<DialogFilePress>,
    pub(in crate::tui) dragging_tab_id: Option<u64>,
    pub(in crate::tui) resizing_side_panel: bool,
    pub(in crate::tui) resizing_git_history: bool,
    pub(in crate::tui) pending_dashboard_card_click: Option<DashboardCardTextSelectionTarget>,
    pub(in crate::tui) pending_codex_session_fold_click: Option<CodexSessionFoldClick>,
    pub(in crate::tui) last_click: Option<(Instant, ClickTarget)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct CodexSessionFoldClick {
    pub(in crate::tui) tab_id: u64,
    pub(in crate::tui) event_index: FoldId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum DialogBodySelectionTarget {
    Subtasks(Box<DialogBodySelectionTarget>, u32),
    Rating(Box<DialogBodySelectionTarget>),
    VisualSummary(Box<DialogBodySelectionTarget>),
    Approval { task_id: Uuid, step_id: String },
    StepFailure { task_id: Uuid, step_id: String },
    CompletionResult { task_id: Uuid, step_id: String },
}

pub(in crate::tui) type DialogBodySelectionPosition = SelectableTextPosition;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct DialogBodySelectionState {
    pub(in crate::tui) target: DialogBodySelectionTarget,
    pub(in crate::tui) anchor: DialogBodySelectionPosition,
    pub(in crate::tui) focus: DialogBodySelectionPosition,
    pub(in crate::tui) dragging: bool,
    pub(in crate::tui) body_area: Rect,
    pub(in crate::tui) scroll: usize,
    pub(in crate::tui) row_count: usize,
}

impl DialogBodySelectionState {
    pub(in crate::tui) fn has_selection(&self) -> bool {
        self.anchor != self.focus
    }

    pub(in crate::tui) fn range(&self) -> SelectableTextRange {
        SelectableTextRange {
            anchor: self.anchor,
            focus: self.focus,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct DashboardCardTextSelectionState {
    pub(in crate::tui) target: DashboardCardTextSelectionTarget,
    pub(in crate::tui) anchor: SelectableTextPosition,
    pub(in crate::tui) focus: SelectableTextPosition,
    pub(in crate::tui) dragging: bool,
    pub(in crate::tui) body_area: Rect,
    pub(in crate::tui) scroll: usize,
    pub(in crate::tui) row_count: usize,
}

impl DashboardCardTextSelectionState {
    pub(in crate::tui) fn has_selection(&self) -> bool {
        self.anchor != self.focus
    }

    pub(in crate::tui) fn range(&self) -> SelectableTextRange {
        SelectableTextRange {
            anchor: self.anchor,
            focus: self.focus,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct CodexSessionTranscriptSelectionState {
    pub(in crate::tui) off_page: Option<String>,
    pub(in crate::tui) tab_id: u64,
    pub(in crate::tui) anchor: SelectableTextPosition,
    pub(in crate::tui) focus: SelectableTextPosition,
    pub(in crate::tui) dragging: bool,
    pub(in crate::tui) restore_follow_tail: bool,
    pub(in crate::tui) body_area: Rect,
    pub(in crate::tui) scroll: usize,
    pub(in crate::tui) row_count: usize,
}

impl CodexSessionTranscriptSelectionState {
    pub(in crate::tui) fn has_selection(&self) -> bool {
        self.anchor != self.focus
    }

    pub(in crate::tui) fn range(&self) -> SelectableTextRange {
        SelectableTextRange {
            anchor: self.anchor,
            focus: self.focus,
        }
    }
}

pub(in crate::tui) fn activity_icon(item: ActivityRailItem, mode: IconMode) -> &'static str {
    item.icons().for_mode(mode)
}

pub(in crate::tui) fn activity_rail_slots(height: u16) -> Vec<(u16, ActivityRailItem)> {
    let mut slots = ACTIVITY_RAIL_TOP_ITEMS
        .into_iter()
        .filter(|(offset, _)| *offset < height)
        .collect::<Vec<_>>();
    let settings_y = height.saturating_sub(2);
    if settings_y >= ACTIVITY_RAIL_TOP_ITEMS.len() as u16 {
        slots.push((settings_y, ActivityRailItem::Settings));
    }
    slots
}
