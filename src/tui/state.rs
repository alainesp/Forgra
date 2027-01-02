use super::*;

pub(super) const LOG_TAIL_LIMIT: usize = 200;
pub(super) const ACTIVE_TASK_SCROLLBACK_LIMIT: usize = 10_000;
pub(super) const SAVED_TASK_SCROLLBACK_LIMIT: usize = 10_000;
pub(super) const ACTIVE_TASK_RAW_BUFFER_LIMIT: usize = 1_000_000;
pub(super) const ACTIVE_TASK_REFRESH_INTERVAL: Duration = Duration::from_millis(500);
pub(super) const PROJECT_REFRESH_INTERVAL: Duration = Duration::from_secs(5);
/// Fallback cadence for Git status while focused. The 5-second legacy tick
/// (explorer, backlog, workflow settings) carries no Git work between probes.
pub(super) const GIT_STATUS_INTERVAL: Duration = Duration::from_secs(30);
pub(super) const GIT_HISTORY_INTERVAL: Duration = Duration::from_secs(30);
pub(super) const CONFIG_PROBE_INTERVAL: Duration = Duration::from_secs(30);
pub(super) const SKILLS_PROBE_INTERVAL: Duration = Duration::from_secs(30);
pub(super) const QUIT_AFTER_ABORT_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const USER_QUESTION_SUBMISSION_FEEDBACK: Duration = Duration::from_millis(400);
pub(super) const PLAN_CHOICE_ACTIVATION_DELAY: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MainView {
    Dashboard,
    ArchivedTasks,
    Charts,
    Queue,
    Doctor,
    Settings,
}

impl MainView {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Dashboard => "Dashboard",
            Self::ArchivedTasks => "Archived Tasks",
            Self::Charts => "Charts",
            Self::Queue => "Queue",
            Self::Doctor => "Doctor",
            Self::Settings => "Settings",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SidePanel {
    Explorer,
    Git,
    Backlog,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FocusPane {
    Side,
    Main,
    Composer,
}

pub(super) type TaskKey = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DashboardFocus {
    Timeline,
}

impl DashboardFocus {
    pub(super) fn next(self) -> Self {
        self
    }

    pub(super) fn previous(self) -> Self {
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TaskCardSelection {
    Active(TaskKey),
    Recent(Uuid),
    Session(Uuid),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum WorkflowQuestionKind {
    Question,
    Checkpoint,
    PlanApproval,
    ReviewApproval,
    Failure,
    GitConflictResolution,
    ConflictScopeApproval,
}

impl From<&UserQuestionPresentation> for WorkflowQuestionKind {
    fn from(presentation: &UserQuestionPresentation) -> Self {
        match presentation {
            UserQuestionPresentation::Question => Self::Question,
            UserQuestionPresentation::Checkpoint { .. } => Self::Checkpoint,
            UserQuestionPresentation::PlanApproval { .. } => Self::PlanApproval,
            UserQuestionPresentation::ReviewApproval { .. } => Self::ReviewApproval,
            UserQuestionPresentation::Failure { .. } => Self::Failure,
            UserQuestionPresentation::ConflictScopeApproval { .. } => Self::ConflictScopeApproval,
            UserQuestionPresentation::GitConflictResolution { .. } => Self::GitConflictResolution,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum UserQuestionKey {
    Workflow {
        task_id: Uuid,
        step_id: String,
        kind: WorkflowQuestionKind,
        question_path: Option<String>,
    },
    CodexSession {
        tab_id: u64,
        turn_generation: u64,
    },
}

impl UserQuestionKey {
    pub(super) fn new(
        task_id: Uuid,
        step: &crate::artifacts::StepTaskMetadata,
        presentation: &UserQuestionPresentation,
    ) -> Self {
        Self::Workflow {
            task_id,
            step_id: step.id.clone(),
            kind: WorkflowQuestionKind::from(presentation),
            question_path: step.pending_question.clone(),
        }
    }

    pub(super) fn question(task_id: Uuid, step_id: impl Into<String>) -> Self {
        Self::Workflow {
            task_id,
            step_id: step_id.into(),
            kind: WorkflowQuestionKind::Question,
            question_path: None,
        }
    }

    pub(super) fn codex_session(tab_id: u64, turn_generation: u64) -> Self {
        Self::CodexSession {
            tab_id,
            turn_generation,
        }
    }

    pub(super) fn workflow_task_id(&self) -> Option<Uuid> {
        match self {
            Self::Workflow { task_id, .. } => Some(*task_id),
            Self::CodexSession { .. } => None,
        }
    }

    pub(super) fn workflow_identity(&self) -> Option<(Uuid, &str, WorkflowQuestionKind)> {
        match self {
            Self::Workflow {
                task_id,
                step_id,
                kind,
                ..
            } => Some((*task_id, step_id.as_str(), *kind)),
            Self::CodexSession { .. } => None,
        }
    }

    pub(super) fn codex_session_identity(&self) -> Option<(u64, u64)> {
        match self {
            Self::Workflow { .. } => None,
            Self::CodexSession {
                tab_id,
                turn_generation,
            } => Some((*tab_id, *turn_generation)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DialogButtonFocusTarget {
    Confirmation(String),
    StepFailure { task_id: Uuid, step_id: String },
    CompletionResult { task_id: Uuid, step_id: String },
    UserQuestion(UserQuestionKey),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DialogButtonFocus {
    pub(super) target: DialogButtonFocusTarget,
    pub(super) button_index: usize,
}

#[derive(Debug, Clone)]
pub(super) struct RecentTask {
    pub(super) metadata: TaskMetadata,
    pub(super) task_dir: Utf8PathBuf,
}

pub(super) type ProjectRefreshResult = std::result::Result<ProjectRefreshSnapshot, String>;

pub(super) struct ProjectRefreshPending {
    pub(super) request_id: u64,
    pub(super) started_at: Instant,
    pub(super) warned_stale: bool,
    pub(super) invalidated: bool,
    pub(super) force: bool,
    pub(super) explicit_load: bool,
}

pub(super) struct CachedWorkflowTargetSettings {
    pub(super) root: Utf8PathBuf,
    pub(super) config: crate::harness_config::ForgraConfig,
    pub(super) catalog: crate::harness_catalog::HarnessCatalog,
    pub(super) has_label_definitions: bool,
}

pub(super) struct ProjectRefreshSnapshot {
    pub(super) explorer_rows: std::result::Result<Vec<ExplorerRow>, String>,
    /// `None` when the status domain was not due; the cached snapshot stays.
    pub(super) git_status: Option<std::result::Result<GitStatusSnapshot, String>>,
    /// `None` when stashes were not requested or their reported count is zero.
    pub(super) git_stashes: Option<std::result::Result<Vec<GitStashEntry>, String>>,
    /// `None` when history was not visible/due; the cached snapshot stays.
    pub(super) git_history: Option<std::result::Result<GitHistorySnapshot, String>>,
    pub(super) backlog_items: std::result::Result<Vec<BacklogItem>, String>,
    /// `None` when the skills domain was not due.
    pub(super) claude_skills: Option<Vec<String>>,
    pub(super) skill_names: Option<std::result::Result<Vec<String>, String>>,
    pub(super) skills_checked: bool,
    pub(super) worktrees: std::result::Result<WorktreeSnapshot, String>,
    pub(super) worktree_sizes_included: bool,
    pub(super) forgra_config: Option<crate::harness_config::ForgraConfig>,
    pub(super) config_checked: bool,
    pub(super) config_input_changed: bool,
    pub(super) config_unreadable: bool,
    /// Fingerprint computed by this run when the config probe evaluated
    /// readable inputs successfully.
    pub(super) config_fingerprint: Option<String>,
    pub(super) skills_fingerprint: Option<String>,
    pub(super) repo_context: Option<crate::git::RepoContext>,
    pub(super) tui_config: Option<(TuiConfig, Option<String>)>,
    pub(super) workflow_target_settings: Option<CachedWorkflowTargetSettings>,
}

/// Content fingerprints from the last published config/skills probes.
/// Workers re-evaluate or re-parse only when the freshly computed digest
/// differs from the stored one.
#[derive(Debug, Clone, Default)]
pub(super) struct ProjectRefreshFingerprints {
    pub(super) config: Option<String>,
    pub(super) skills: Option<String>,
}

/// Which domains one project-refresh worker run should load. Computed on the
/// UI thread from in-memory deadlines; workers never decide visibility.
#[derive(Debug, Clone, Copy)]
pub(super) struct ProjectRefreshNeeds {
    pub(super) status: bool,
    pub(super) stashes: bool,
    pub(super) history: bool,
    pub(super) config: bool,
    pub(super) skills: bool,
    pub(super) worktree_sizes: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PendingQuit {
    pub(super) deadline: Instant,
}

pub(super) enum ConfirmAction {
    ReplaceGlobalDefaults,
    StopBlocker(Uuid),
    RetryPlanChild {
        parent: Uuid,
        result: Box<crate::artifacts::GroupResult>,
    },
    StopPlanChild {
        parent: Uuid,
        child: Uuid,
        task_key: TaskKey,
    },
    ApplyFinal {
        task_id: Uuid,
    },
    CleanupSelected {
        task_id: Uuid,
    },
    AbortInteractiveSession {
        session_id: Uuid,
    },
    CleanupInteractiveSession {
        session_id: Uuid,
    },
    StopAcpTurn {
        tab_id: u64,
        generation: u64,
    },
    DiscardChat {
        tab_id: u64,
    },
    KillCodexSession {
        tab_id: u64,
    },
    StopMuseHost {
        tab_id: u64,
    },
    FreshMuseChat {
        tab_id: u64,
        prompt: String,
        replay: bool,
    },
    ClearMuseChat {
        tab_id: u64,
    },
    KillProcess {
        tab_id: u64,
    },
    ClosePane {
        pane_id: u64,
    },
    QuitWithLiveInteractive,
    QuitWithLiveTerminals,
    AbortTask {
        task_key: TaskKey,
        suppress_step_failure_dialog_on_finish: bool,
    },
    ViewImplementationDiffs {
        task_id: Uuid,
        step_id: String,
        question_key: UserQuestionKey,
    },
    AddVisibleFeatureSuggestions {
        task_id: Uuid,
    },
    BatchAuditFindings {
        summary_task_id: Uuid,
        action: AuditFindingAction,
    },
    RunForEachBatch {
        batch: Box<ForEachResolvedBatch>,
    },
    RunAuditCodebaseFanout {
        batch: Box<AuditCodebaseBatch>,
    },
    DeleteUntrackedPaths {
        paths: Vec<String>,
    },
    PruneIdleWorktrees,
    ContinueLimitRisk {
        task_key: TaskKey,
    },
    QuitAfterAbortAllTasks,
    OpenCodePostureSwitch {
        tab_id: u64,
    },
    CloseTabWithBackground {
        tab_id: u64,
    },
    ClearChatWithBackground {
        tab_id: u64,
    },
    FreshChatWithBackground {
        tab_id: u64,
    },
    SwitchWorktreeWithBackground {
        tab_id: u64,
        session_id: Uuid,
    },
    StopOpenCodeBackground {
        tab_id: u64,
    },
    QuitWithOpenCodeBackground,
    RemoveBacklogItem {
        item_id: Uuid,
        tab_id: Option<u64>,
    },
    StartTrackerBacklogAnyway {
        item_id: Uuid,
        open_started_tab: Option<u64>,
    },
}

impl ConfirmAction {
    pub(super) fn task_id_target(&self) -> Option<Uuid> {
        match self {
            Self::RetryPlanChild {
                parent: task_id, ..
            }
            | Self::StopBlocker(task_id)
            | Self::ApplyFinal { task_id }
            | Self::CleanupSelected { task_id } => Some(*task_id),
            Self::AbortInteractiveSession { .. } | Self::CleanupInteractiveSession { .. } => None,
            Self::StopAcpTurn { .. }
            | Self::DiscardChat { .. }
            | Self::KillCodexSession { .. }
            | Self::StopMuseHost { .. }
            | Self::FreshMuseChat { .. }
            | Self::ClearMuseChat { .. }
            | Self::KillProcess { .. }
            | Self::ClosePane { .. }
            | Self::QuitWithLiveInteractive
            | Self::QuitWithLiveTerminals
            | Self::StopPlanChild { .. }
            | Self::AbortTask { .. }
            | Self::ViewImplementationDiffs { .. }
            | Self::AddVisibleFeatureSuggestions { .. }
            | Self::BatchAuditFindings { .. }
            | Self::RunForEachBatch { .. }
            | Self::RunAuditCodebaseFanout { .. }
            | Self::DeleteUntrackedPaths { .. }
            | Self::ReplaceGlobalDefaults
            | Self::PruneIdleWorktrees
            | Self::ContinueLimitRisk { .. }
            | Self::QuitAfterAbortAllTasks
            | Self::OpenCodePostureSwitch { .. }
            | Self::CloseTabWithBackground { .. }
            | Self::ClearChatWithBackground { .. }
            | Self::FreshChatWithBackground { .. }
            | Self::SwitchWorktreeWithBackground { .. }
            | Self::StopOpenCodeBackground { .. }
            | Self::RemoveBacklogItem { .. }
            | Self::StartTrackerBacklogAnyway { .. }
            | Self::QuitWithOpenCodeBackground => None,
        }
    }

    pub(super) fn task_key_target(&self) -> Option<TaskKey> {
        match self {
            Self::StopPlanChild { task_key, .. }
            | Self::AbortTask { task_key, .. }
            | Self::ContinueLimitRisk { task_key } => Some(*task_key),
            Self::RetryPlanChild { .. }
            | Self::StopBlocker(_)
            | Self::ApplyFinal { .. }
            | Self::CleanupSelected { .. }
            | Self::AbortInteractiveSession { .. }
            | Self::CleanupInteractiveSession { .. }
            | Self::StopAcpTurn { .. }
            | Self::DiscardChat { .. }
            | Self::KillCodexSession { .. }
            | Self::StopMuseHost { .. }
            | Self::FreshMuseChat { .. }
            | Self::ClearMuseChat { .. }
            | Self::KillProcess { .. }
            | Self::ClosePane { .. }
            | Self::QuitWithLiveInteractive
            | Self::QuitWithLiveTerminals
            | Self::ViewImplementationDiffs { .. }
            | Self::AddVisibleFeatureSuggestions { .. }
            | Self::BatchAuditFindings { .. }
            | Self::RunForEachBatch { .. }
            | Self::RunAuditCodebaseFanout { .. }
            | Self::DeleteUntrackedPaths { .. }
            | Self::ReplaceGlobalDefaults
            | Self::PruneIdleWorktrees
            | Self::QuitAfterAbortAllTasks
            | Self::OpenCodePostureSwitch { .. }
            | Self::CloseTabWithBackground { .. }
            | Self::ClearChatWithBackground { .. }
            | Self::FreshChatWithBackground { .. }
            | Self::SwitchWorktreeWithBackground { .. }
            | Self::StopOpenCodeBackground { .. }
            | Self::RemoveBacklogItem { .. }
            | Self::StartTrackerBacklogAnyway { .. }
            | Self::QuitWithOpenCodeBackground => None,
        }
    }

    pub(super) fn session_id_target(&self) -> Option<Uuid> {
        match self {
            Self::AbortInteractiveSession { session_id }
            | Self::CleanupInteractiveSession { session_id } => Some(*session_id),
            Self::RetryPlanChild { .. }
            | Self::StopBlocker(_)
            | Self::ApplyFinal { .. }
            | Self::CleanupSelected { .. }
            | Self::StopAcpTurn { .. }
            | Self::DiscardChat { .. }
            | Self::KillCodexSession { .. }
            | Self::StopMuseHost { .. }
            | Self::FreshMuseChat { .. }
            | Self::ClearMuseChat { .. }
            | Self::KillProcess { .. }
            | Self::ClosePane { .. }
            | Self::QuitWithLiveInteractive
            | Self::QuitWithLiveTerminals
            | Self::StopPlanChild { .. }
            | Self::AbortTask { .. }
            | Self::ViewImplementationDiffs { .. }
            | Self::AddVisibleFeatureSuggestions { .. }
            | Self::BatchAuditFindings { .. }
            | Self::RunForEachBatch { .. }
            | Self::RunAuditCodebaseFanout { .. }
            | Self::DeleteUntrackedPaths { .. }
            | Self::ReplaceGlobalDefaults
            | Self::PruneIdleWorktrees
            | Self::ContinueLimitRisk { .. }
            | Self::QuitAfterAbortAllTasks
            | Self::OpenCodePostureSwitch { .. }
            | Self::CloseTabWithBackground { .. }
            | Self::ClearChatWithBackground { .. }
            | Self::FreshChatWithBackground { .. }
            | Self::SwitchWorktreeWithBackground { .. }
            | Self::StopOpenCodeBackground { .. }
            | Self::RemoveBacklogItem { .. }
            | Self::StartTrackerBacklogAnyway { .. }
            | Self::QuitWithOpenCodeBackground => None,
        }
    }

    pub(super) fn requires_default_cancel(&self) -> bool {
        matches!(
            self,
            Self::OpenCodePostureSwitch { .. }
                | Self::CloseTabWithBackground { .. }
                | Self::ClearChatWithBackground { .. }
                | Self::FreshChatWithBackground { .. }
                | Self::SwitchWorktreeWithBackground { .. }
                | Self::StopOpenCodeBackground { .. }
                | Self::QuitWithOpenCodeBackground
                | Self::StartTrackerBacklogAnyway { .. }
        )
    }

    pub(super) fn is_quit_action(&self) -> bool {
        matches!(
            self,
            Self::QuitWithLiveInteractive
                | Self::QuitWithLiveTerminals
                | Self::QuitAfterAbortAllTasks
                | Self::QuitWithOpenCodeBackground
        )
    }

    pub(super) fn workspace_owner_action_label(&self) -> Option<&'static str> {
        match self {
            Self::ApplyFinal { .. } => Some("queue final patch application"),
            Self::CleanupSelected { .. } => Some("clean up tasks"),
            Self::AbortInteractiveSession { .. } => Some("abort interactive sessions"),
            Self::CleanupInteractiveSession { .. } => Some("clean up interactive sessions"),
            Self::RetryPlanChild { .. } => Some("retry Plan subtask"),
            Self::StopBlocker(_) | Self::StopPlanChild { .. } | Self::AbortTask { .. } => {
                Some("abort tasks")
            }
            Self::RunForEachBatch { .. } => Some("run /for-each batches"),
            Self::RunAuditCodebaseFanout { .. } => Some("run /audit-codebase fanout"),
            Self::AddVisibleFeatureSuggestions { .. } => Some("add feature suggestions to backlog"),
            Self::BatchAuditFindings { action, .. } => Some(match action {
                AuditFindingAction::Backlog => "add audit findings to backlog",
                AuditFindingAction::Enqueue => "queue audit finding fix tasks",
            }),
            Self::RemoveBacklogItem { .. } => Some("remove backlog items"),
            Self::StartTrackerBacklogAnyway { .. } => Some("queue backlog items"),
            Self::DeleteUntrackedPaths { .. } => Some("delete untracked paths"),
            Self::ReplaceGlobalDefaults => Some("save global defaults"),
            Self::PruneIdleWorktrees => Some("prune worktrees"),
            Self::ContinueLimitRisk { .. } => Some("continue queued tasks"),
            Self::QuitAfterAbortAllTasks => Some("abort tasks before quit"),
            Self::StopAcpTurn { .. }
            | Self::DiscardChat { .. }
            | Self::KillCodexSession { .. }
            | Self::StopMuseHost { .. }
            | Self::FreshMuseChat { .. }
            | Self::ClearMuseChat { .. }
            | Self::KillProcess { .. }
            | Self::ClosePane { .. }
            | Self::QuitWithLiveInteractive
            | Self::QuitWithLiveTerminals
            | Self::ViewImplementationDiffs { .. }
            | Self::OpenCodePostureSwitch { .. }
            | Self::CloseTabWithBackground { .. }
            | Self::ClearChatWithBackground { .. }
            | Self::FreshChatWithBackground { .. }
            | Self::SwitchWorktreeWithBackground { .. }
            | Self::StopOpenCodeBackground { .. }
            | Self::QuitWithOpenCodeBackground => None,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct PlanApprovalFeedback {
    pub(super) original: UserQuestionDialog,
    pub(super) key: UserQuestionKey,
    pub(super) edit: DialogTextEditState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TaskLabelEditorState {
    pub(super) task_id: Uuid,
    pub(super) edit: DialogTextEditState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DialogTextEditState {
    pub(super) text: String,
    pub(super) cursor: usize,
    pub(super) caret_epoch: Instant,
}

impl DialogTextEditState {
    pub(super) fn new() -> Self {
        Self {
            text: String::new(),
            cursor: 0,
            caret_epoch: Instant::now(),
        }
    }

    pub(super) fn trimmed_text(&self) -> String {
        self.text.trim().to_owned()
    }

    pub(super) fn insert_char_at_cursor(&mut self, ch: char) {
        self.clamp_cursor();
        self.text.insert(self.cursor, ch);
        self.cursor = self.cursor.saturating_add(ch.len_utf8());
        self.reset_caret();
    }

    pub(super) fn insert_str_at_cursor(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.clamp_cursor();
        self.text.insert_str(self.cursor, text);
        self.cursor = self.cursor.saturating_add(text.len());
        self.reset_caret();
    }

    pub(super) fn insert_newline_at_cursor(&mut self) {
        self.insert_char_at_cursor('\n');
    }

    pub(super) fn backspace_at_cursor(&mut self) {
        self.clamp_cursor();
        let Some(previous) = previous_char_boundary(&self.text, self.cursor) else {
            return;
        };
        self.text.drain(previous..self.cursor);
        self.cursor = previous;
        self.reset_caret();
    }

    pub(super) fn delete_at_cursor(&mut self) {
        self.clamp_cursor();
        if let Some(next) = next_char_boundary(&self.text, self.cursor) {
            self.text.drain(self.cursor..next);
            self.reset_caret();
        }
    }

    pub(super) fn move_cursor_left(&mut self) {
        self.clamp_cursor();
        if let Some(previous) = previous_char_boundary(&self.text, self.cursor) {
            self.cursor = previous;
            self.reset_caret();
        }
    }

    pub(super) fn move_cursor_right(&mut self) {
        self.clamp_cursor();
        if self.cursor < self.text.len()
            && let Some(ch) = self.text[self.cursor..].chars().next()
        {
            self.cursor = self.cursor.saturating_add(ch.len_utf8());
            self.reset_caret();
        }
    }

    pub(super) fn move_cursor_home(&mut self) {
        self.cursor = 0;
        self.reset_caret();
    }

    pub(super) fn move_cursor_end(&mut self) {
        self.cursor = self.text.len();
        self.reset_caret();
    }

    fn clamp_cursor(&mut self) {
        self.cursor = clamp_to_char_boundary(&self.text, self.cursor);
    }

    fn reset_caret(&mut self) {
        self.caret_epoch = Instant::now();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct UserQuestionDraftState {
    pub(super) acp_request: Option<String>,
    pub(super) selected_option: usize,
    pub(super) approval_body_scroll: usize,
    pub(super) plan_reading: PlanReading,
    // Logical line and character, independent of the last rendered width.
    pub(super) question_position: (usize, usize),
    pub(super) editing_notes: bool,
    pub(super) details_expanded: bool,
    pub(super) notes: DialogTextEditState,
    pub(super) checked_options: std::collections::BTreeSet<usize>,
    pub(super) review: Option<ReviewDraft>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ReworkPicker {
    pub kind: ReviewControl,
    pub index: Option<usize>,
    pub query: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReviewControl {
    Provider,
    Model,
    Effort,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ReviewDraft {
    pub(super) pending: Option<crate::task_options::RepairModel>,
    pub(super) choices: std::sync::Arc<Vec<crate::task_runner::review_effort::RepairChoice>>,
    pub(super) reviewed_by: Option<String>,
    pub(super) effort: Option<String>,
    pub(super) picker: Option<ReworkPicker>,
    pub(super) context: Option<crate::task_runner::review_effort::ReviewEffortContext>,
    pub(super) checkpoint: crate::task_runner::ReviewCheckpoint,
    pub(super) checked: Vec<bool>,
    pub(super) cursor: usize,
    pub(super) reveal_cursor: bool,
    pub(super) error: Option<String>,
}

pub(super) fn review_effort_label(level: &str) -> &str {
    if level.eq_ignore_ascii_case("thinking") {
        return "Thinking";
    }
    ["Minimal", "Low", "Medium", "High", "XHigh", "Max", "Ultra"]
        .into_iter()
        .find(|label| label.eq_ignore_ascii_case(level))
        .unwrap_or(level)
}
impl ReviewDraft {
    pub(super) fn indices(&self) -> Vec<usize> {
        self.checkpoint
            .artifact
            .checklist()
            .iter()
            .zip(&self.checked)
            .filter_map(|(r, &checked)| checked.then_some(r.index))
            .collect()
    }
    pub(super) fn recommendation(&self) -> Option<crate::artifacts::ReviewEffortDecision> {
        Some(
            self.context
                .as_ref()?
                .resolve(&self.checkpoint.artifact, &self.indices(), None),
        )
    }
    pub(super) fn levels(&self) -> &[String] {
        self.context.as_ref().map_or(&[], |c| c.levels.as_slice())
    }
    fn provider(&self) -> HarnessKind {
        self.context
            .as_ref()
            .map_or(HarnessKind::Codex, |c| c.base.harness)
    }

    fn models(&self) -> Vec<(&crate::task_runner::review_effort::RepairChoice, String)> {
        let query = self
            .picker
            .as_ref()
            .map(|p| p.query.trim().to_lowercase())
            .unwrap_or_default();
        self.models_for_query(&query)
    }

    fn models_for_query(
        &self,
        query: &str,
    ) -> Vec<(&crate::task_runner::review_effort::RepairChoice, String)> {
        let models = self
            .choices
            .iter()
            .filter(|m| m.selection.harness == self.provider())
            .collect::<Vec<_>>();
        let labels = model_labels::model_labels(models.iter().map(|m| m.selection.model.as_str()));
        models
            .into_iter()
            .zip(labels)
            .filter(|(m, label)| {
                label.to_lowercase().contains(query)
                    || m.selection.model.to_lowercase().contains(query)
                    || m.display
                        .as_ref()
                        .is_some_and(|s| s.to_lowercase().contains(query))
            })
            .collect()
    }

    pub(super) fn labels(&self, kind: ReviewControl) -> Vec<String> {
        match kind {
            ReviewControl::Provider => HarnessKind::REAL_HARNESSES
                .iter()
                .map(|h| h.display_name().into())
                .collect(),
            ReviewControl::Model => self.models().into_iter().map(|(_, label)| label).collect(),
            ReviewControl::Effort => std::iter::once("Auto".into())
                .chain(self.levels().iter().map(|e| review_effort_label(e).into()))
                .collect(),
        }
    }

    pub(super) fn unfiltered_labels(&self, kind: ReviewControl) -> Vec<String> {
        match kind {
            ReviewControl::Model => self
                .models_for_query("")
                .into_iter()
                .map(|(_, label)| label)
                .collect(),
            ReviewControl::Provider | ReviewControl::Effort => self.labels(kind),
        }
    }

    pub(super) fn move_model_picker_selection(&mut self, delta: isize) -> bool {
        let len = self.models().len();
        let Some(picker) = self
            .picker
            .as_mut()
            .filter(|picker| picker.kind == ReviewControl::Model)
        else {
            return false;
        };
        if len == 0 {
            return true;
        }
        picker.index = move_optional_picker_index(picker.index, len, delta);
        true
    }

    pub(super) fn open_picker(&mut self, kind: ReviewControl) {
        let index = match kind {
            ReviewControl::Provider => HarnessKind::REAL_HARNESSES
                .iter()
                .position(|h| *h == self.provider())
                .unwrap_or_default(),
            ReviewControl::Model => self
                .models()
                .iter()
                .position(|(m, _)| {
                    self.context
                        .as_ref()
                        .and_then(|c| c.requested_model.as_ref())
                        == Some(&m.selection.model)
                })
                .unwrap_or_default(),
            ReviewControl::Effort => self
                .levels()
                .iter()
                .position(|s| Some(s) == self.effort.as_ref())
                .map_or(0, |i| i + 1),
        };
        self.picker = Some(ReworkPicker {
            kind,
            index: Some(index),
            query: String::new(),
        });
    }

    pub(super) fn refresh_choices(
        &mut self,
        preview: &crate::task_runner::review_effort::ReviewPreview,
        meta: &TaskMetadata,
    ) {
        let model_index = self
            .picker
            .as_ref()
            .filter(|p| p.kind == ReviewControl::Model)
            .and_then(|p| p.index);
        let highlighted = model_index.and_then(|i| {
            self.models()
                .get(i)
                .map(|(choice, _)| choice.selection.clone())
        });
        let highlighted_effort = self
            .picker
            .as_ref()
            .filter(|p| p.kind == ReviewControl::Effort)
            .and_then(|p| p.index?.checked_sub(1))
            .and_then(|i| self.levels().get(i))
            .cloned();
        self.choices = preview.choices.clone();
        if let Some(pending) = &self.pending {
            if self.choices.iter().any(|c| c.selection == *pending) {
                self.context = preview.context_for(meta, pending);
            }
        } else {
            self.context = Some(preview.current.clone());
        }
        if let Some(index) = model_index {
            let models = self.models();
            let next = models
                .iter()
                .position(|(m, _)| Some(&m.selection) == highlighted.as_ref())
                .unwrap_or_else(|| index.min(models.len().saturating_sub(1)));
            self.picker.as_mut().unwrap().index = Some(next);
        } else if let Some(level) = highlighted_effort {
            // Keep Enter in the picker if discovery removed the highlighted level.
            self.picker.as_mut().unwrap().index = self
                .levels()
                .iter()
                .position(|s| s.eq_ignore_ascii_case(&level))
                .map(|i| i + 1);
        }
    }

    pub(super) fn choose(
        &mut self,
        index: usize,
        preview: &crate::task_runner::review_effort::ReviewPreview,
        meta: &TaskMetadata,
    ) {
        let Some(picker) = &self.picker else { return };
        let choice = match picker.kind {
            ReviewControl::Effort => {
                if index > self.levels().len() {
                    return;
                }
                self.effort = index
                    .checked_sub(1)
                    .and_then(|i| self.levels().get(i))
                    .cloned();
                self.picker = None;
                self.error = None;
                return;
            }
            ReviewControl::Provider => {
                let Some(&provider) = HarnessKind::REAL_HARNESSES.get(index) else {
                    return;
                };
                if provider == self.provider() {
                    self.picker = None;
                    return;
                }
                self.choices
                    .iter()
                    .find(|m| m.default && m.selection.harness == provider)
            }
            ReviewControl::Model => self.models().get(index).map(|(m, _)| *m),
        };
        let Some(choice) = choice.cloned() else {
            if picker.kind == ReviewControl::Provider {
                self.error = Some("No models available. Refresh the model catalog.".into());
                self.picker = None;
            }
            return;
        };
        let Some(context) = preview.context_for(meta, &choice.selection) else {
            return;
        };
        self.effort = self
            .effort
            .as_ref()
            .filter(|_| choice.selection.harness == self.provider())
            .and_then(|e| context.levels.iter().find(|v| v.eq_ignore_ascii_case(e)))
            .cloned();
        self.context = Some(context);
        self.pending = Some(choice.selection);
        self.error = None;
        self.picker = None;
    }

    pub(super) fn toggle(&mut self, position: usize) {
        self.cursor = position;
        self.checked[position] = !self.checked[position];
        self.error = None;
    }
}

impl UserQuestionDraftState {
    pub(super) fn new() -> Self {
        Self {
            selected_option: 0,
            approval_body_scroll: 0,
            plan_reading: PlanReading::default(),
            question_position: (0, 0),
            acp_request: None,
            editing_notes: false,
            details_expanded: false,
            notes: DialogTextEditState::new(),
            checked_options: std::collections::BTreeSet::new(),
            review: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct UserQuestionUiState {
    pub(super) key: UserQuestionKey,
    pub(super) question_row_starts: Vec<(usize, usize)>,
    pub(super) initial_selected_option: usize,
    pub(super) permission_title: Option<String>,
    pub(super) draft: UserQuestionDraftState,
}

impl UserQuestionUiState {
    pub(super) fn new(
        key: UserQuestionKey,
        draft: UserQuestionDraftState,
        permission_title: Option<String>,
    ) -> Self {
        Self {
            key,
            question_row_starts: Vec::new(),
            initial_selected_option: draft.selected_option,
            permission_title,
            draft,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PendingUserQuestionSubmission {
    pub(super) question_id: Option<Uuid>,
    pub(super) key: UserQuestionKey,
    pub(super) acp_request_token: Option<String>,
    pub(super) selected_option: usize,
    pub(super) deadline: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PlanChoice {
    ImplementCurrent,
    ImplementClear,
    AddDetails,
    Copy,
    Destination,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PlanOrigin {
    pub(super) tab_id: u64,
    pub(super) session_id: Uuid,
    pub(super) generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PendingPlanChoice {
    pub(super) origin: PlanOrigin,
    pub(super) choice: PlanChoice,
    pub(super) deadline: Instant,
}

#[allow(dead_code)]
pub(super) type PendingPlanActivation = PendingPlanChoice;

impl std::ops::Deref for UserQuestionUiState {
    type Target = UserQuestionDraftState;

    fn deref(&self) -> &Self::Target {
        &self.draft
    }
}

impl std::ops::DerefMut for UserQuestionUiState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.draft
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StepFailureDialog {
    pub(super) task_id: Uuid,
    pub(super) task_title: String,
    pub(super) step_id: String,
    pub(super) reason: String,
    pub(super) additional_error_count: usize,
    pub(super) body_scroll: usize,
}
