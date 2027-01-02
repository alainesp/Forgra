use super::dashboard::{DashboardFrameCache, DashboardProgressSource};
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) type ClearChatDone = Box<dyn FnOnce(&mut TuiApp) + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TrackerSyncFeedback {
    Success(String),
    Warning(String),
    Failed(String),
}

pub struct TuiApp {
    pub(super) tree: chat_tree::Switcher,
    pub(super) notifications: notifications::Notifications,
    pub(super) workflows: Vec<WorkflowSummary>,
    pub(super) queue_order: queue_order::QueueOrder,
    pub(super) parked_launches: BTreeMap<Uuid, ParkedLaunch>,
    pub(super) recent_tasks: Vec<RecentTask>,
    pub(super) recent_task_cache: RecentTaskCache,
    pub(super) dashboard_audit_cache: DashboardAuditCache,
    pub(super) projection_signatures: Arc<Mutex<ProjectionSignatures>>,
    pub(super) live_acp_usage: crate::acp::live_usage::LiveUsageStore,
    pub(super) live_step_costs: BTreeMap<Uuid, BTreeMap<String, UsageCostResult>>,
    pub(super) live_execution_usages:
        BTreeMap<Uuid, BTreeMap<u32, crate::tui::task_cost::AttemptUsage>>,
    pub(super) dashboard_task_projections: BTreeMap<Uuid, DashboardTaskProjection>,
    pub(super) task_dashboard_projection: ProjectionStore<TaskDashboardSnapshot>,
    #[cfg(test)]
    pub(super) captured_chat_launches: Option<Vec<InteractiveLaunchOptions>>,
    pub(super) chat_composer: Option<(Uuid, ComposerState)>,
    pub(super) failed_chat_drafts: BTreeMap<Uuid, Uuid>,
    pub(super) chat_drafts: BTreeMap<Uuid, ComposerState>,
    pub(super) permission_previews: permissions::Cache,
    pub(super) review_picker: Option<ReviewPicker>,
    pub(super) ui_preview_jobs:
        std::collections::HashMap<Uuid, super::ui_preview::UiPreviewJobHandle>,
    pub(super) ui_preview_picker: Option<super::ui_preview::UiPreviewPicker>,
    pub(super) plan_visuals: std::collections::HashMap<
        super::plan_visual::PlanVisualKey,
        super::plan_visual::PlanVisualState,
    >,
    #[cfg(test)]
    pub(super) plan_visual_adapters: Option<HarnessAdapterMap>,
    #[cfg(test)]
    pub(super) plan_visual_timeout: Option<Duration>,
    #[cfg(test)]
    pub(super) explain_adapters: Option<HarnessAdapterMap>,
    #[cfg(test)]
    pub(super) explain_timeout: Option<Duration>,
    pub(super) workflow_steering: composer::steering::State,
    pub(super) recovery_picker: Option<(Uuid, usize)>,
    pub(super) interactive_sessions: Vec<InteractiveSessionRecord>,
    pub(super) interactive_session_usage_cache: BTreeMap<(Uuid, PricingPeriod), TranscriptUsage>,
    pub(super) base_dir: Utf8PathBuf,
    pub(super) state_dir: Utf8PathBuf,
    pub(super) git_dir: Option<Utf8PathBuf>,
    pub(super) git_warning: Option<String>,
    pub(super) dismissed_warnings: BTreeMap<WarningSource, String>,
    pub(super) config_warning: Option<String>,
    pub(super) defaults_path: Option<std::path::PathBuf>,
    pub(super) forgra_config: crate::harness_config::ForgraConfig,
    pub(super) ui_state_warning: Option<String>,
    pub(super) last_tui_state_snapshot: Option<TuiState>,
    pub(super) workspace_owner_warning: Option<String>,
    pub(super) workspace_owner: Option<TuiOwnerLock>,
    pub(super) fresh_catalogs: Vec<HarnessKind>,
    pub(super) model_catalog_warning: Option<String>,
    pub(super) model_catalog_local_warning: Option<String>,
    pub(super) provider_health: ProviderHealth,
    pub(super) task_recovery_warning: Option<String>,
    pub(super) projection_warning: Option<String>,
    pub(super) project_warning: Option<String>,
    pub(super) project_refresh_request_id: u64,
    pub(super) project_refresh_pending: Option<ProjectRefreshPending>,
    // Domain deadlines for the project refresh split. `None` means due.
    pub(super) git_status_checked_at: Option<Instant>,
    pub(super) git_history_checked_at: Option<Instant>,
    pub(super) config_checked_at: Option<Instant>,
    pub(super) skills_checked_at: Option<Instant>,
    pub(super) worktree_sizes_checked_at: Option<Instant>,
    pub(super) git_status_dirty: bool,
    pub(super) git_history_dirty: bool,
    pub(super) git_stashes_loaded: bool,
    pub(super) git_stashes_dirty: bool,
    pub(super) config_dirty: bool,
    pub(super) skills_dirty: bool,
    pub(super) config_fingerprint: Option<String>,
    pub(super) skills_fingerprint: Option<String>,
    pub(super) permission_previews_stale: bool,
    pub(super) repo_context: Option<crate::git::RepoContext>,
    pub(super) repository_index_dirty: bool,
    pub(super) explorer_index_dirty: bool,
    pub(super) chat_mention_status_dirty: bool,
    pub(super) repository_index_request_kind: RepositoryIndexLoadKind,
    pub(super) checkpoint_snapshots:
        std::sync::Arc<std::sync::Mutex<super::diff_view::CheckpointSnapshotCache>>,
    pub(super) queue_projection: ProjectionStore<QueueProjectionSnapshot>,
    pub(super) connector_config_projection: ProjectionStore<ConnectorConfigProjection>,
    pub(super) repository_index_projection: ProjectionStore<RepositoryIndexProjection>,
    pub(super) branch_reload_generation: u64,
    pub(super) queue_warning: Option<String>,
    pub(super) queue_notice_warning: Option<String>,
    pub(super) backlog_warning: Option<String>,
    pub(super) interactive_session_warning: Option<String>,
    pub(super) crash_warning: Option<String>,
    pub(super) worktree_snapshot: WorktreeSnapshot,
    pub(super) worktree_warning: Option<String>,
    pub(super) worktree_prune_pending: bool,
    pub(super) worktree_prune_confirmation_anchor: Option<Rect>,
    pub(super) footer_config: FooterConfig,
    pub(super) images: model_images::Images,
    pub(super) icon_mode: IconMode,
    pub(super) theme_id: String,
    pub(super) committed_theme_id: ThemeId,
    pub(super) theme_color_overrides: BTreeMap<ColorToken, ColorValue>,
    pub(super) theme_preview_active: bool,
    pub(super) palette: ThemePalette,
    pub(super) max_auto_open_panes: usize,
    pub(super) remote_push_after_task_delivery: bool,
    pub(super) pr_ui_preview: bool,
    pub(super) chat_default_mode_approval: ApprovalPolicy,
    pub(super) max_active_tasks_config: Option<usize>,
    pub(super) max_active_tasks: usize,
    pub(super) dashboard_max_age_hours_config: Option<usize>,
    pub(super) dashboard_max_age_hours: usize,
    pub(super) dashboard_tasks_mode_config: Option<DashboardTasksMode>,
    pub(super) dashboard_tasks_mode: DashboardTasksMode,
    pub(super) dashboard_inline_progress_views:
        BTreeMap<DashboardProgressSource, InlineProgressViewState>,
    pub(super) label_definitions: Vec<ConfiguredLabel<Color>>,
    pub(super) label_definitions_edit_epoch: u64,
    pub(super) github_settings: GitHubSettings,
    pub(super) github_sync_pending: bool,
    pub(super) github_sync_warning: Option<String>,
    pub(super) github_sync_feedback: Option<TrackerSyncFeedback>,
    pub(super) tracker_claim_warning: Option<String>,
    pub(super) tracker_create_warning: Option<String>,
    pub(super) tracker_plan_sync_warning: Option<String>,
    pub(super) tracker_label_sync_pending: bool,
    pub(super) tracker_label_sync_warning: Option<String>,
    pub(super) pending_backlog_starts: BTreeSet<Uuid>,
    pub(super) pending_tracker_creations: BTreeSet<Uuid>,
    pub(super) deferred_backlog_starts: BTreeMap<Uuid, Option<u64>>,
    pub(super) local_tracker_create_semaphore: Arc<tokio::sync::Semaphore>,
    #[cfg(test)]
    pub(super) tracker_claim_clients: Option<crate::connectors::TrackerClaimClients>,
    pub(super) last_tracker_sync_error: Option<String>,
    pub(super) last_tracker_sync_status: Option<String>,
    pub(super) manual_tracker_sync_reset_epoch: u64,
    pub(super) manual_tracker_sync_reset_at: Option<Instant>,
    pub(super) side_panel_visible: bool,
    pub(super) side_panel_drag_reveal: bool,
    pub(super) side_panel_override: Option<bool>,
    pub(super) last_terminal_width: Option<u16>,
    pub(super) side_panel_width: u16,
    pub(super) active_side_panel: SidePanel,
    pub(super) focus_pane: FocusPane,
    pub(super) explorer: ExplorerState,
    pub(super) explorer_trace: Option<ExplorerTrace>,
    pub(super) git_view: GitStatusView,
    pub(super) git_status: GitStatusSnapshot,
    pub(super) explorer_git_status_index: ExplorerGitStatusIndex,
    pub(super) git_history: GitHistorySnapshot,
    pub(super) git_panel_focus: GitPanelFocus,
    pub(super) git_selected_line: usize,
    pub(super) git_history_selected_line: usize,
    pub(super) history_loaded: bool,
    pub(super) history_file_error: Option<String>,
    pub(super) history_restore: Option<HistorySelection>,
    pub(super) history_line_offset: usize,
    pub(super) git_history_scroll: usize,
    pub(super) git_history_expanded_commit: Option<String>,
    pub(super) pending_history: Option<(String, PendingHistory)>,
    pub(super) git_history_file_cache: BTreeMap<String, Vec<GitCommitFile>>,
    pub(super) git_history_height_percent: u16,
    pub(super) backlog_items: Vec<BacklogItem>,
    pub(super) backlog_selected_line: usize,
    pub(super) backlog_scroll: usize,
    pub(super) tabs: Vec<MainTab>,
    pub(super) active_tab: usize,
    pub(super) next_tab_id: u64,
    pub(super) pane_tree: PaneNode,
    pub(super) active_pane_id: u64,
    pub(super) next_pane_id: u64,
    pub(super) progress_dialog: Option<(u64, ProgressViewState)>,
    pub(super) dashboard_progress_dialog: Option<DashboardProgressDialog>,
    pub(super) command_palette: Option<CommandPalette>,
    pub(super) dismissed_user_questions: BTreeSet<UserQuestionKey>,
    pub(super) restored_blocked_questions: BTreeSet<UserQuestionKey>,
    pub(super) protected_user_question_key: Option<UserQuestionKey>,
    pub(super) visible_non_question_modal: Option<VisibleNonQuestionModal>,
    pub(super) modal_dialog_reveal_override: bool,
    pub(super) dialog_button_focus: Option<DialogButtonFocus>,
    pub(super) selected_plan_child: Option<(Uuid, usize)>,
    pub(super) splitting: Option<UserQuestionKey>,
    pub(super) plan_approval_feedback: Option<PlanApprovalFeedback>,
    pub(super) task_label_editor: Option<TaskLabelEditorState>,
    pub(super) explanation_jobs: Vec<explain::Job>,
    pub(super) explanations: std::collections::HashMap<Uuid, explain::Panel>,
    pub(super) user_question_state: Option<UserQuestionUiState>,
    pub(super) pending_user_question_submission: Option<PendingUserQuestionSubmission>,
    pub(super) pending_plan_choice: Option<PendingPlanChoice>,
    pub(super) saved_user_question_drafts: BTreeMap<UserQuestionKey, UserQuestionDraftState>,
    pub(super) branch_picker: Option<BranchPickerState>,
    pub(super) project_registry_path: Option<std::path::PathBuf>,
    pub(super) project_launcher: Arc<dyn ProjectLauncher>,
    pub(super) project_snapshot: Vec<ProjectRow>,
    pub(super) project_generation: u64,
    pub(super) project_loaded: bool,
    pub(super) project_registry_refresh_pending: bool,
    pub(super) project_registry_refresh_queued: bool,
    pub(super) project_registration_started: bool,
    pub(super) project_registry_warning: Option<String>,
    pub(super) project_picker: Option<ProjectPickerState>,
    pub(super) project_launch_pending: Option<ProjectLaunchTarget>,
    pub(super) folder_launch_pending: bool,
    pub(super) project_launch_outcome: Option<ProjectLaunchOutcome>,
    pub(super) onboarding_preset: crate::harness_config::ModelPreset,
    pub(super) onboarding: Option<OnboardingWizard>,
    pub(super) onboarding_request_id: u64,
    pub(super) settings: SettingsState,
    pub(super) charts: ChartsState,
    pub(super) chart_generation: Option<u64>,
    pub(super) chart_loading: bool,
    pub(super) runtime_tx: Option<mpsc::UnboundedSender<TuiMessage>>,
    pub(super) tui_state_dirty: TuiStateDirty,
    pub(super) crash_context_fingerprint: std::cell::Cell<Option<u64>>,
    pub(super) awaiting_dependency_refresh: bool,
    pub(super) pending_finishes: Vec<PendingFinish>,
    pub(super) last_answer_order: u64,
    pub(super) writer: Option<WorkspaceWriter>,
    pub(super) live_automation: tokio::sync::watch::Sender<crate::task_runner::WorkspaceAutomation>,
    #[cfg(test)]
    pub(super) scheduler_adapters: Option<crate::harness_adapters::HarnessAdapterMap>,
    pub(super) workflow_overrides: WorkflowOverrides,
    pub(super) workflow_git_delivery: WorkflowGitDelivery,
    pub(super) model_catalog: HarnessCatalog,
    pub(super) model_probes: BTreeSet<String>,
    pub(super) opencode_read: Option<tokio_util::sync::CancellationToken>,
    pub(super) opencode_fork: Option<(Uuid, tokio::task::JoinHandle<Result<()>>)>,
    pub(super) opencode_view: Option<opencode::View>,
    pub(super) model_catalog_pending: bool,
    pub(super) limit_relevance: LimitRelevance,
    pub(super) agy_limits: AntigravityLimits,
    pub(super) claude_limits: ClaudeLimits,
    pub(super) muse_limits: MuseLimits,
    pub(super) opencode_limits: OpenCodeLimits,
    pub(super) copilot_limits: harness_limits::CopilotLimits,
    pub(super) harness_limits: Vec<HarnessLimitEntry>,
    pub(super) pending_limit_observations: BTreeMap<LimitWindowKind, PendingLimitObservation>,
    pub(super) fresh_limit_windows: BTreeSet<LimitWindowKind>,
    pub(super) usage_limit_estimate_snapshot: Option<UsageLimitEstimateSnapshot>,
    pub(super) harness_limits_generation: u64,
    pub(super) harness_limits_pending: bool,
    pub(super) harness_limits_last_refresh: Option<Instant>,
    pub(super) harness_limits_warning: Option<String>,
    pub(super) harness_limits_refresh_due: bool,
    pub(super) banked_reset_message: Option<String>,
    pub(super) harness_limits_overlay: Option<HarnessLimitsOverlay>,
    pub(super) cached_claude_skills: Vec<String>,
    pub(super) cached_skill_names: Vec<String>,
    pub(super) file_mention_candidates: Vec<FileMentionCandidate>,
    pub(super) file_mention_candidate_refresh_pending: Option<u64>,
    pub(super) file_mention_candidate_refresh_session: Option<FileMentionCandidateRefreshSession>,
    pub(super) shared_composer_expanded: bool,
    pub(super) shared_composer_location: Option<(u64, Option<u64>)>,
    pub(super) composer: ComposerState,
    pub(super) replan_expanded: bool,
    pub(super) refactor_expanded: bool,
    pub(super) terminal_focused: bool,
    pub(super) cursor_target: Option<Position>,
    pub(super) layout: UiLayout,
    pub(super) mouse: MouseState,
    pub(super) dialog_reading: Option<(DialogBodySelectionTarget, DialogReading)>,
    pub(super) subtasks: Option<SubtasksDialog>,
    pub(super) subtask_details: Option<SubtaskDetailsDialog>,
    pub(super) dialog_body_selection: Option<DialogBodySelectionState>,
    pub(super) dashboard_card_text_selection: Option<DashboardCardTextSelectionState>,
    pub(super) codex_session_transcript_selection: Option<CodexSessionTranscriptSelectionState>,
    pub(super) main_view: MainView,
    pub(super) dashboard_focus: DashboardFocus,
    pub(super) selected_task_card: Option<TaskCardSelection>,
    pub(super) dashboard_scroll: usize,
    pub(super) dashboard_columns: usize,
    pub(super) dashboard_visible_cards: usize,
    pub(super) dashboard_visible_rows: usize,
    pub(super) dashboard_card_rows: Vec<usize>,
    pub(super) dashboard_card_centers: Vec<u16>,
    pub(in crate::tui) dashboard_frame_cache: DashboardFrameCache,
    pub(super) dashboard_empty_wordmark_animating: bool,
    pub(super) archived_task_card: Option<TaskCardSelection>,
    pub(super) archived_tasks_scroll: usize,
    pub(super) archived_tasks_columns: usize,
    pub(super) archived_tasks_visible_cards: usize,
    pub(super) archived_tasks_visible_rows: usize,
    pub(super) archived_tasks_card_rows: Vec<usize>,
    pub(super) archived_tasks_card_centers: Vec<u16>,
    pub(super) queue_items: Vec<QueueItem>,
    pub(super) queue_paused: bool,
    pub(super) selected_queue_item: usize,
    pub(super) queue_worker_active: bool,
    pub(super) display_unavailable: Arc<AtomicBool>,
    pub(super) selected_workflow: usize,
    pub(super) target_input: String,
    pub(super) workflow_target_git_root: Option<Utf8PathBuf>,
    pub(super) workflow_target_settings_cache: Option<CachedWorkflowTargetSettings>,
    pub(super) doctor_report: Option<DoctorReport>,
    pub(super) doctor_pending: bool,
    pub(super) muse_recheck_pending: bool,
    pub(super) muse_recheck_queued: bool,
    pub(super) doctor_queued: bool,
    pub(super) diagnostic_id: u64,
    pub(super) diagnostic_applied_id: u64,
    pub(super) muse_recheck_id: u64,
    pub(super) commit_generation: Option<CommitGeneration>,
    pub(super) generated_commit_message_adapters: Option<HarnessAdapterMap>,
    pub(super) status_message: Option<String>,
    pub(super) error_message: Option<String>,
    pub(super) error_message_deadline: Option<Instant>,
    pub(super) card_reading: CardReading,
    pub(super) confirmation_rows: ReadingRows,
    pub(super) confirmation_scroll: usize,
    pub(super) confirmation: Option<(String, ConfirmAction)>,
    pub(super) pending_opencode_posture_switch: Option<(u64, tokio::sync::oneshot::Sender<bool>)>,
    pub(super) pending_opencode_fresh: Option<(u64, String, SubmissionIntent)>,
    pub(super) pending_opencode_worktree_switch: Option<Uuid>,
    pub(super) opencode_worktree_switch_approved: Option<Uuid>,
    pub(super) pending_clear_chat_done: Option<ClearChatDone>,
    pub(super) opencode_quit_receipts: Vec<tokio::sync::oneshot::Receiver<()>>,
    pub(super) pending_quit: Option<PendingQuit>,
    pub(super) step_failure_dialogs: VecDeque<StepFailureDialog>,
    pub(super) completion_result_dialogs: VecDeque<CompletionResultDialog>,
    pub(super) feature_suggestions_dialogs: VecDeque<FeatureSuggestionsDialog>,
    pub(super) audit_findings_dialogs: VecDeque<AuditFindingsDialog>,
    pub(super) active_tasks: BTreeMap<TaskKey, ActiveTask>,
    pub(super) pending_for_each_extractors: BTreeMap<Uuid, ForEachExtractorRequest>,
    pub(super) pending_feature_suggestions: BTreeSet<Uuid>,
    pub(super) pending_audit_codebase_extractors: BTreeMap<Uuid, AuditCodebaseExtractorRequest>,
    pub(super) task_output_entries_cache: BTreeMap<u64, TaskOutputEntriesCache>,
    pub(super) artifact_jobs: BTreeMap<u64, preview_layout::ArtifactJob>,
    pub(super) layout_recency: Vec<u64>,
    pub(super) task_artifact_preview_cache: BTreeMap<u64, TaskArtifactPreviewCache>,
    pub(super) pending_transcript_copy: Option<Uuid>,
    pub(super) task_artifact_views: BTreeMap<u64, BTreeMap<Utf8PathBuf, TaskArtifactView>>,
    pub(super) task_transcript_replay_cache: BTreeMap<u64, TaskTranscriptReplayCache>,
    pub(super) transcript_fold_states: BTreeMap<u64, TranscriptFoldState>,
    pub(super) next_task_key: TaskKey,
    pub(super) run_action_errors: BTreeMap<Uuid, String>,
}

fn default_project_launcher() -> Arc<dyn ProjectLauncher> {
    #[cfg(test)]
    {
        Arc::new(TestDisabledProjectLauncher)
    }
    #[cfg(not(test))]
    {
        Arc::new(RealProjectLauncher::default())
    }
}

#[cfg(test)]
fn default_project_registry_path() -> (Option<std::path::PathBuf>, Option<String>) {
    (None, None)
}

#[cfg(not(test))]
fn default_project_registry_path() -> (Option<std::path::PathBuf>, Option<String>) {
    match crate::runtime_config::projects::path() {
        Ok(path) => (Some(path), None),
        Err(error) => (
            None,
            Some(format!("Project registry unavailable: {error:#}")),
        ),
    }
}

impl TuiApp {
    pub(super) fn muse_discovery(&self) -> Option<(u64, crate::harness_catalog::DiscoveryState)> {
        self.provider_health.muse_discovery()
    }

    pub fn new(current_dir: Utf8PathBuf) -> Result<Self> {
        #[cfg(test)]
        let path = None;
        #[cfg(not(test))]
        let path = crate::runtime_config::defaults::path().ok();
        Self::new_with_defaults(current_dir, path)
    }

    pub(super) fn new_with_defaults(
        current_dir: Utf8PathBuf,
        defaults_path: Option<std::path::PathBuf>,
    ) -> Result<Self> {
        let (project_registry_path, project_registry_warning) = default_project_registry_path();
        Self::new_with_injected(
            current_dir,
            defaults_path,
            project_registry_path,
            project_registry_warning,
            default_project_launcher(),
        )
    }

    pub(super) fn new_with_injected(
        current_dir: Utf8PathBuf,
        defaults_path: Option<std::path::PathBuf>,
        project_registry_path: Option<std::path::PathBuf>,
        project_registry_warning: Option<String>,
        project_launcher: Arc<dyn ProjectLauncher>,
    ) -> Result<Self> {
        let workflows = tui_workflow_list(built_in_registry()?.list());
        let base_dir = current_dir.clone();
        let git_repo = match crate::crash::take_initial_repo(&current_dir) {
            Some(repo) => Ok(repo),
            None => GitRepo::discover(&current_dir),
        };
        let (git_dir, git_warning) = match &git_repo {
            Ok(Some(repo)) => (Some(repo.root.clone()), None),
            Ok(None) => (
                None,
                Some(
                    "Not inside a git repository. Workflows require a git target; interactive chats can still run."
                        .to_owned(),
                ),
            ),
            Err(error) => (None, Some(format!("Git diagnostics unavailable: {error:#}"))),
        };
        let state_dir = match crate::git::discover_forgra_state_root_with_repo(
            &current_dir,
            git_repo.as_ref().ok().and_then(|repo| repo.as_ref()),
        ) {
            Ok(Some(root)) => root,
            Ok(None) => current_dir.clone(),
            Err(_) if git_warning.is_some() => current_dir.clone(),
            Err(error) => return Err(error).with_context(|| "resolving Forgra state root"),
        };

        let ownership = match &git_repo {
            Ok(repo) => TuiOwnerLock::acquire_with_repo(&state_dir, &base_dir, repo.as_ref()),
            Err(_) => TuiOwnerLock::acquire(&state_dir, &base_dir),
        };
        let workspace_owner_warning = ownership.warning;
        let workspace_owner = ownership.owner;
        let owns_workspace = workspace_owner.is_some();
        let mut defaults_warning = None;
        let imported = if owns_workspace
            && git_dir.is_some()
            && let Some(path) = &defaults_path
        {
            crate::runtime_config::defaults::initialize(&state_dir, path).unwrap_or_else(|error| {
                defaults_warning = Some(format!("Could not load global defaults: {error:#}"));
                false
            })
        } else {
            false
        };
        let launch_settings_valid =
            crate::runtime_config::check_launch_harness_settings(&state_dir).is_ok();

        let (ui_state, ui_state_warning) = load_tui_state(&state_dir);
        let mut pending_finishes = Vec::new();
        let mut startup_scan_error = None;
        let (mut startup_tasks, mut recent_task_cache) = if owns_workspace {
            match scan_startup_tasks_for_restore(&state_dir, &ui_state.tabs) {
                Ok(tasks) => tasks,
                Err(error) => {
                    startup_scan_error = Some(format!("Task recovery failed: {error:#}"));
                    (Vec::new(), RecentTaskCache::default())
                }
            }
        } else {
            (Vec::new(), RecentTaskCache::default())
        };
        let startup_scan_succeeded = owns_workspace && startup_scan_error.is_none();
        let mut task_recovery_warning = startup_scan_error;
        if owns_workspace
            && task_recovery_warning.is_none()
            && let Err(error) = recover_startup_tasks_from_scan(
                &state_dir,
                &mut startup_tasks,
                &mut recent_task_cache,
                &mut pending_finishes,
                &ui_state.tabs,
            )
        {
            task_recovery_warning = Some(format!("Task recovery failed: {error:#}"));
        }
        let interactive_session_warning = if owns_workspace {
            recover_running_interactive_sessions_on_startup(&state_dir)
                .err()
                .map(|error| format!("Interactive session recovery failed: {error:#}"))
        } else {
            None
        };
        if owns_workspace && launch_settings_valid {
            let mut task_pairs = startup_tasks
                .iter()
                .map(|task| (task.task_dir.clone(), task.metadata.clone()))
                .collect::<Vec<_>>();
            match crate::queue::reconcile_pending_task_deliveries_from_tasks(
                &state_dir,
                &mut task_pairs,
            ) {
                Ok(report) => {
                    for (index, (_, metadata)) in task_pairs.into_iter().enumerate() {
                        if let Some(task) = startup_tasks.get_mut(index) {
                            update_scanned_task_metadata(task, metadata, &mut recent_task_cache);
                        }
                    }
                    if !report.errors.is_empty() {
                        let message = format!(
                            "Task delivery reconciliation reported {} error(s)",
                            report.errors.len()
                        );
                        if let Some(warning) = &mut task_recovery_warning {
                            warning.push_str(&format!("; {message}"));
                        } else {
                            task_recovery_warning = Some(message);
                        }
                    }
                }
                Err(error) => {
                    let message = format!("Task delivery reconciliation failed: {error:#}");
                    if let Some(warning) = &mut task_recovery_warning {
                        warning.push_str(&format!("; {message}"));
                    } else {
                        task_recovery_warning = Some(message);
                    }
                }
            }
        }
        let recent_tasks = startup_tasks;
        let task_dashboard_projection = ProjectionStore::default();
        let mut tree = chat_tree::Switcher::default();
        let mut interactive_session_warning = interactive_session_warning;
        if owns_workspace {
            match chat_tree::Switcher::restore_with_repo(
                &state_dir,
                git_repo.as_ref().ok().and_then(|repo| repo.as_ref()),
            ) {
                Ok(saved) => {
                    if !saved.warnings.is_empty() {
                        interactive_session_warning = Some(saved.warnings.join("\n"));
                    }
                    tree = saved;
                }
                Err(e) => {
                    interactive_session_warning =
                        Some(format!("Check chat worktree recovery: {e:#}"))
                }
            }
        }
        let interactive_sessions = Vec::new();
        let (usage_limit_estimate_snapshot, usage_limit_estimate_warning) =
            load_usage_limit_estimate_snapshot(&state_dir);
        let (config, config_warning, migration_warning) =
            load_startup_tui_config(&state_dir, owns_workspace);
        let config_valid = config_warning.is_none();
        let (model_catalog, model_catalog_warning) = load_tui_model_catalog(&state_dir);
        let (forgra_config, forgra_warning) = load_forgra_config(&state_dir);
        let mut config_warning = config_warning.or(forgra_warning).or(defaults_warning);
        if let Some(migration_warning) = migration_warning {
            if let Some(existing) = &mut config_warning {
                existing.push_str(&format!("; {migration_warning}"));
            } else {
                config_warning = Some(migration_warning);
            }
        }
        let mut order_error = None;
        let queue_order = queue_order::QueueOrder::load(&state_dir).unwrap_or_else(|error| {
            order_error = Some(format!("Loading queue order: {error:#}"));
            Default::default()
        });
        let mut composer = ComposerState::from_config_with_history(
            config.composer.clone(),
            ui_state.prompt_history.clone(),
        );
        composer.mode = ComposerMode::Workflow;
        let cached_skill_names = Vec::new();
        let mut explorer = ExplorerState::new(base_dir.clone());
        apply_explorer_workspace_state(&mut explorer, &ui_state, &state_dir);
        let project_warning = Some("Project projections are loading".to_owned());
        apply_explorer_selection_workspace_state(&mut explorer, &ui_state, &state_dir);
        let explorer_trace = explorer_trace_enabled_from_env().then(ExplorerTrace::new);
        let git_status = GitStatusSnapshot::default();
        let git_history = GitHistorySnapshot::default();
        let queue_store = QueueStore::new(state_dir.clone());
        let mut queue_status_message = None;
        let queue_warning = owns_workspace
            .then(|| match queue_store.recover_interrupted_with_drain_lock() {
                Ok(report) => {
                    if let Some(busy) = report.busy {
                        queue_status_message = Some(busy.status_text());
                    }
                    None
                }
                Err(error) => Some(format!("Queue recovery failed: {error:#}")),
            })
            .flatten();
        let queue_items = Vec::new();
        let icon_mode = config.icon_mode;
        let queue_paused = false;
        let queue_projection = ProjectionStore::from_snapshot(QueueProjectionSnapshot {
            items: queue_items.clone(),
            paused: queue_paused,
            eligible: false,
        });
        let connector_config_projection = ProjectionStore::from_snapshot(
            load_connector_config_projection(&state_dir).unwrap_or_default(),
        );
        let (backlog_items, backlog_warning) = if startup_scan_succeeded {
            (backlog_items_from_tasks(&recent_tasks), None)
        } else {
            match load_backlog_items(&state_dir) {
                Ok(items) => (items, None),
                Err(error) => (Vec::new(), Some(format!("Backlog load failed: {error:#}"))),
            }
        };
        let crash_warning = crate::crash::tui_recent_crash_warning(&state_dir);
        let worktree_snapshot = WorktreeSnapshot::default();
        let has_saved_github_connector = crate::github::has_saved_github_connector(
            &connector_config_projection.snapshot().config,
        );
        let has_workflow_delivery_override = config
            .workflow_git_delivery
            .contains_key(crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID);
        let onboarding = (!config.onboarding.completed_v1()).then(|| {
            let mut wizard = OnboardingWizard::new(None)
                .with_effort(forgra_config.review.rework_effort)
                .with_settings(config.tasks.max_active, forgra_config.review.minimum_impact)
                .with_git_and_github(
                    config.git,
                    &config.github,
                    has_saved_github_connector,
                    has_workflow_delivery_override,
                );
            wizard.subtasks = forgra_config.subtasks.minimum_difficulty;
            wizard.refactor = forgra_config.refactor.minimum_difficulty;
            wizard.model_preset = config.onboarding.model_preset;
            if config.project_tests_pending && owns_workspace && git_dir.is_some() {
                wizard.project_setup_only(
                    &base_dir,
                    &state_dir,
                    &forgra_config,
                    imported && launch_settings_valid,
                );
            }
            wizard
        });
        let project_loaded = project_registry_path.is_none();
        let active_side_panel = restore_side_panel(&ui_state);
        let focus_pane = restore_focus_pane(&ui_state);
        let target_input = base_dir.to_string();
        let workflow_target_settings_cache =
            load_workflow_target_settings(&state_dir, git_dir.as_deref());

        let notifications =
            notifications::Notifications::load(&state_dir, &model_catalog, owns_workspace);
        let provider_health = ProviderHealth::load(&state_dir, &model_catalog, owns_workspace);
        let model_catalog_local_warning = model_catalog_warning.clone();
        let mut app = Self {
            workflows,
            recent_tasks,
            recent_task_cache,
            dashboard_audit_cache: DashboardAuditCache::default(),
            projection_signatures: Arc::new(Mutex::new(ProjectionSignatures::default())),
            queue_order,
            parked_launches: BTreeMap::new(),
            dashboard_task_projections: BTreeMap::new(),
            live_acp_usage: Default::default(),
            live_step_costs: BTreeMap::new(),
            live_execution_usages: BTreeMap::new(),
            task_dashboard_projection,
            #[cfg(test)]
            captured_chat_launches: None,
            chat_composer: None,
            failed_chat_drafts: BTreeMap::new(),
            chat_drafts: BTreeMap::new(),
            permission_previews: Default::default(),
            review_picker: None,
            ui_preview_jobs: std::collections::HashMap::new(),
            ui_preview_picker: None,
            plan_visuals: std::collections::HashMap::new(),
            #[cfg(test)]
            plan_visual_adapters: None,
            #[cfg(test)]
            plan_visual_timeout: None,
            #[cfg(test)]
            explain_adapters: None,
            #[cfg(test)]
            explain_timeout: None,
            workflow_steering: Default::default(),
            recovery_picker: None,
            tree,
            interactive_sessions,
            interactive_session_usage_cache: BTreeMap::new(),
            base_dir,
            state_dir,
            workflow_target_git_root: git_dir.clone(),
            workflow_target_settings_cache,
            git_dir,
            git_warning,
            dismissed_warnings: BTreeMap::new(),
            config_warning,
            defaults_path,
            forgra_config,
            ui_state_warning,
            last_tui_state_snapshot: None,
            workspace_owner_warning,
            workspace_owner,
            fresh_catalogs: vec![],
            model_catalog_warning,
            model_catalog_local_warning,
            provider_health,
            task_recovery_warning,
            projection_warning: None,
            project_warning,
            project_refresh_request_id: 0,
            project_refresh_pending: None,
            git_status_checked_at: None,
            git_history_checked_at: None,
            config_checked_at: None,
            skills_checked_at: None,
            worktree_sizes_checked_at: None,
            git_status_dirty: true,
            git_history_dirty: true,
            git_stashes_loaded: false,
            git_stashes_dirty: true,
            config_dirty: false,
            skills_dirty: false,
            config_fingerprint: None,
            skills_fingerprint: None,
            permission_previews_stale: false,
            repo_context: None,
            repository_index_dirty: true,
            explorer_index_dirty: true,
            chat_mention_status_dirty: true,
            repository_index_request_kind: RepositoryIndexLoadKind::Full,
            checkpoint_snapshots: Default::default(),
            queue_projection,
            connector_config_projection,
            repository_index_projection: ProjectionStore::default(),
            branch_reload_generation: 0,
            queue_warning,
            queue_notice_warning: None,
            backlog_warning,
            interactive_session_warning,
            crash_warning,
            worktree_snapshot,
            worktree_warning: None,
            worktree_prune_pending: false,
            worktree_prune_confirmation_anchor: None,
            footer_config: config.footer,
            images: model_images::Images::new(config.model_images),
            icon_mode,
            theme_id: config.theme_id,
            committed_theme_id: config.theme_id_enum,
            theme_color_overrides: config.color_overrides,
            theme_preview_active: false,
            palette: config.theme,
            max_auto_open_panes: config.panes.max_auto_open,
            remote_push_after_task_delivery: config.git.remote_push_after_task_delivery,
            pr_ui_preview: config.git.pr_ui_preview,
            chat_default_mode_approval: config.chat_default_mode_approval,
            max_active_tasks_config: config.tasks.max_active,
            max_active_tasks: effective_max_active_tasks(config.tasks.max_active),
            dashboard_max_age_hours_config: config.tasks.dashboard_max_age_hours,
            dashboard_max_age_hours: effective_dashboard_max_age_hours(
                config.tasks.dashboard_max_age_hours,
            ),
            dashboard_tasks_mode_config: config.tasks.dashboard_tasks,
            dashboard_tasks_mode: effective_dashboard_tasks_mode(config.tasks.dashboard_tasks),
            dashboard_inline_progress_views: BTreeMap::new(),
            label_definitions: config.labels,
            label_definitions_edit_epoch: 0,
            github_settings: config.github,
            github_sync_pending: false,
            github_sync_warning: None,
            github_sync_feedback: None,
            tracker_claim_warning: None,
            tracker_create_warning: None,
            tracker_plan_sync_warning: None,
            tracker_label_sync_pending: false,
            tracker_label_sync_warning: None,
            pending_backlog_starts: BTreeSet::new(),
            pending_tracker_creations: BTreeSet::new(),
            deferred_backlog_starts: BTreeMap::new(),
            local_tracker_create_semaphore: Arc::new(tokio::sync::Semaphore::new(2)),
            #[cfg(test)]
            tracker_claim_clients: None,
            last_tracker_sync_error: None,
            last_tracker_sync_status: None,
            manual_tracker_sync_reset_epoch: 0,
            manual_tracker_sync_reset_at: None,
            side_panel_visible: false,
            side_panel_drag_reveal: false,
            side_panel_override: ui_state.side_panel_override.or_else(|| {
                (ui_state.side_panel_visible == Some(false)
                    && ui_state.side_panel_auto_hidden == Some(false))
                .then_some(false)
            }),
            last_terminal_width: None,
            side_panel_width: sanitize_side_panel_width(ui_state.side_panel_width),
            active_side_panel,
            focus_pane,
            explorer,
            explorer_trace,
            git_status,
            explorer_git_status_index: ExplorerGitStatusIndex::default(),
            git_view: GitStatusView::new(ui_state.git_selected_line),
            git_history,
            git_panel_focus: restore_git_panel_focus(&ui_state),
            git_selected_line: ui_state.git_selected_line.unwrap_or(0),
            git_history_selected_line: ui_state.git_history_selected_line.unwrap_or(0),
            history_loaded: false,
            history_file_error: None,
            history_restore: ui_state.history_selection.clone().or_else(|| {
                ui_state
                    .git_history_selected_line
                    .map(HistorySelection::Legacy)
            }),
            history_line_offset: 0,
            git_history_scroll: ui_state.git_history_scroll.unwrap_or(0),
            git_history_expanded_commit: ui_state.git_history_expanded_commit.clone(),
            pending_history: None,
            git_history_file_cache: BTreeMap::new(),
            git_history_height_percent: sanitize_git_history_height_percent(
                ui_state.git_history_height_percent,
            ),
            backlog_items,
            backlog_selected_line: ui_state.backlog_selected_line.unwrap_or(0),
            backlog_scroll: ui_state.backlog_scroll.unwrap_or(0),
            tabs: Vec::new(),
            active_tab: 0,
            next_tab_id: 1,
            pane_tree: PaneNode::leaf(1),
            active_pane_id: 1,
            next_pane_id: 2,
            progress_dialog: None,
            dashboard_progress_dialog: None,
            command_palette: None,
            dismissed_user_questions: BTreeSet::new(),
            restored_blocked_questions: BTreeSet::new(),
            protected_user_question_key: None,
            visible_non_question_modal: None,
            modal_dialog_reveal_override: false,
            dialog_button_focus: None,
            selected_plan_child: None,
            splitting: None,
            plan_approval_feedback: None,
            task_label_editor: None,
            explanation_jobs: Vec::new(),
            explanations: Default::default(),
            user_question_state: None,
            pending_user_question_submission: None,
            pending_plan_choice: None,
            saved_user_question_drafts: BTreeMap::new(),
            branch_picker: None,
            project_registry_path,
            project_launcher,
            project_snapshot: Vec::new(),
            project_generation: 0,
            project_loaded,
            project_registry_refresh_pending: false,
            project_registry_refresh_queued: false,
            project_registration_started: false,
            project_registry_warning,
            project_picker: None,
            project_launch_pending: None,
            folder_launch_pending: false,
            project_launch_outcome: None,
            onboarding,
            onboarding_preset: config.onboarding.model_preset,
            onboarding_request_id: 0,
            settings: SettingsState::default(),
            chart_generation: None,
            chart_loading: false,
            runtime_tx: None,
            tui_state_dirty: TuiStateDirty::Clean,
            crash_context_fingerprint: std::cell::Cell::new(None),
            awaiting_dependency_refresh: false,
            pending_finishes,
            last_answer_order: 0,
            writer: None,
            charts: ChartsState::from_filters(ui_state.charts.clone()),
            live_automation: tokio::sync::watch::channel(Default::default()).0,
            #[cfg(test)]
            scheduler_adapters: None,
            workflow_overrides: config.workflow_overrides,
            workflow_git_delivery: config.workflow_git_delivery,
            notifications,
            model_catalog,
            model_probes: Default::default(),
            opencode_read: None,
            opencode_fork: None,
            opencode_view: None,
            model_catalog_pending: false,
            limit_relevance: LimitRelevance::default(),
            agy_limits: AntigravityLimits::default(),
            claude_limits: Default::default(),
            muse_limits: MuseLimits::from_cached(crate::muse::usage::load_cached_active()),
            opencode_limits: OpenCodeLimits::default(),
            copilot_limits: Default::default(),
            harness_limits: Vec::new(),
            pending_limit_observations: BTreeMap::new(),
            fresh_limit_windows: BTreeSet::new(),
            usage_limit_estimate_snapshot,
            harness_limits_generation: 0,
            harness_limits_pending: false,
            harness_limits_last_refresh: None,
            harness_limits_warning: usage_limit_estimate_warning,
            harness_limits_refresh_due: true,
            banked_reset_message: None,
            harness_limits_overlay: None,
            cached_claude_skills: Vec::new(),
            cached_skill_names,
            file_mention_candidates: Vec::new(),
            file_mention_candidate_refresh_pending: None,
            file_mention_candidate_refresh_session: None,
            shared_composer_expanded: false,
            shared_composer_location: None,
            composer,
            replan_expanded: false,
            refactor_expanded: false,
            terminal_focused: true,
            cursor_target: None,
            layout: UiLayout::default(),
            mouse: MouseState::default(),
            dialog_reading: None,
            subtasks: None,
            subtask_details: None,
            dialog_body_selection: None,
            dashboard_card_text_selection: None,
            codex_session_transcript_selection: None,
            main_view: MainView::Dashboard,
            dashboard_focus: DashboardFocus::Timeline,
            selected_task_card: None,
            dashboard_scroll: 0,
            dashboard_columns: 1,
            dashboard_visible_cards: 1,
            dashboard_visible_rows: 1,
            dashboard_card_rows: Vec::new(),
            dashboard_card_centers: Vec::new(),
            dashboard_frame_cache: DashboardFrameCache::default(),
            dashboard_empty_wordmark_animating: false,
            archived_task_card: None,
            archived_tasks_scroll: 0,
            archived_tasks_columns: 1,
            archived_tasks_visible_cards: 1,
            archived_tasks_visible_rows: 1,
            archived_tasks_card_rows: Vec::new(),
            archived_tasks_card_centers: Vec::new(),
            queue_items,
            queue_paused,
            selected_queue_item: 0,
            queue_worker_active: false,
            display_unavailable: Arc::default(),
            selected_workflow: 0,
            target_input,
            doctor_report: None,
            doctor_pending: false,
            muse_recheck_pending: false,
            muse_recheck_queued: false,
            doctor_queued: false,
            diagnostic_id: 0,
            diagnostic_applied_id: 0,
            muse_recheck_id: 0,
            commit_generation: None,
            generated_commit_message_adapters: None,
            status_message: queue_status_message,
            error_message: order_error,
            error_message_deadline: None,
            card_reading: CardReading::default(),
            confirmation_rows: ReadingRows::default(),
            confirmation_scroll: 0,
            confirmation: None,
            pending_opencode_posture_switch: None,
            pending_opencode_fresh: None,
            pending_opencode_worktree_switch: None,
            opencode_worktree_switch_approved: None,
            pending_clear_chat_done: None,
            opencode_quit_receipts: Vec::new(),
            pending_quit: None,
            step_failure_dialogs: VecDeque::new(),
            completion_result_dialogs: VecDeque::new(),
            feature_suggestions_dialogs: VecDeque::new(),
            audit_findings_dialogs: VecDeque::new(),
            active_tasks: BTreeMap::new(),
            pending_for_each_extractors: BTreeMap::new(),
            pending_feature_suggestions: BTreeSet::new(),
            pending_audit_codebase_extractors: BTreeMap::new(),
            task_output_entries_cache: BTreeMap::new(),
            artifact_jobs: Default::default(),
            layout_recency: Vec::new(),
            task_artifact_preview_cache: BTreeMap::new(),
            pending_transcript_copy: None,
            task_artifact_views: BTreeMap::new(),
            task_transcript_replay_cache: BTreeMap::new(),
            transcript_fold_states: BTreeMap::new(),
            next_task_key: 1,
            run_action_errors: BTreeMap::new(),
        };
        if config_valid {
            app.publish_workspace_automation();
        }
        app.restore_layout(&ui_state);
        app.sync_chat_composer();
        app.reconcile_shared_composer();
        app.update_side_panel_visibility();
        app.refresh_git_diff_tab_titles();
        app.last_tui_state_snapshot = Some(capture_tui_state(&app));
        Ok(app)
    }
}

impl TuiApp {
    pub(super) fn display_unavailable(&self) -> bool {
        self.display_unavailable.load(Ordering::Acquire)
    }

    #[cfg(any(windows, test))]
    pub(super) fn set_display_unavailable(&self, unavailable: bool) {
        self.display_unavailable
            .store(unavailable, Ordering::Release);
    }

    pub(in crate::tui) fn reset_cursor_target(&mut self) {
        self.cursor_target = None;
    }

    pub(in crate::tui) fn set_cursor_target(&mut self, target: Option<Position>) {
        self.cursor_target = target.filter(|_| self.terminal_focused);
    }

    pub(in crate::tui) fn cursor_target(&self) -> Option<Position> {
        self.cursor_target
    }

    pub(in crate::tui) fn record_manual_tracker_sync_reset(&mut self, now: Instant) {
        self.manual_tracker_sync_reset_epoch = self.manual_tracker_sync_reset_epoch.wrapping_add(1);
        self.manual_tracker_sync_reset_at = Some(now);
    }

    pub(super) fn owns_workspace(&self) -> bool {
        self.workspace_owner.is_some()
    }

    pub(super) fn ensure_workspace_owner(&mut self, action: &str) -> bool {
        if self.owns_workspace() {
            return true;
        }
        self.error_message = Some(format!(
            "Passive TUI cannot {action}; another Forgra TUI owns this workspace."
        ));
        false
    }

    pub(super) fn git_base_dir(&self) -> &Utf8Path {
        self.git_dir.as_deref().unwrap_or(self.base_dir.as_path())
    }

    fn warning_source_message(&self, source: WarningSource) -> Option<&str> {
        match source {
            WarningSource::Queue => self.queue_warning.as_deref(),
            WarningSource::QueueNotice => self.queue_notice_warning.as_deref(),
            WarningSource::Git => self.git_warning.as_deref(),
            WarningSource::Config => self.config_warning.as_deref(),
            WarningSource::UiState => self.ui_state_warning.as_deref(),
            WarningSource::Notifications => self.notifications.warning.as_deref(),
            WarningSource::WorkspaceOwner => self.workspace_owner_warning.as_deref(),
            WarningSource::ModelCatalog => self.model_catalog_local_warning.as_deref(),
            WarningSource::ProviderHealth => self.provider_health.warning.as_deref(),
            WarningSource::HarnessLimits => self.harness_limits_warning.as_deref(),
            WarningSource::TaskRecovery => self.task_recovery_warning.as_deref(),
            WarningSource::Projection => self.projection_warning.as_deref(),
            WarningSource::Project => self.project_warning.as_deref(),
            WarningSource::ProjectRegistry => self.project_registry_warning.as_deref(),
            WarningSource::Backlog => self.backlog_warning.as_deref(),
            WarningSource::InteractiveSession => self.interactive_session_warning.as_deref(),
            WarningSource::Crash => self.crash_warning.as_deref(),
            WarningSource::Worktree => self.worktree_warning.as_deref(),
            WarningSource::TrackerSync => self.github_sync_warning.as_deref(),
            WarningSource::TrackerClaim => self.tracker_claim_warning.as_deref(),
            WarningSource::TrackerCreate => self.tracker_create_warning.as_deref(),
            WarningSource::TrackerPlanSync => self.tracker_plan_sync_warning.as_deref(),
            WarningSource::TrackerLabelSync => self.tracker_label_sync_warning.as_deref(),
        }
    }

    pub(in crate::tui) fn reconcile_dismissed_warnings(&mut self) {
        let stale: Vec<_> = self
            .dismissed_warnings
            .iter()
            .filter_map(|(&source, message)| {
                (self.warning_source_message(source) != Some(message.as_str())).then_some(source)
            })
            .collect();
        for source in stale {
            self.dismissed_warnings.remove(&source);
        }
    }

    pub(in crate::tui) fn dismiss_warnings(&mut self, warnings: &[WarningIdentity]) {
        for warning in warnings {
            if let Some(key) = warning.provider_check {
                if self.provider_health.is_visible(key) {
                    self.dismiss_provider_check(key);
                }
                continue;
            }
            if self.warning_source_message(warning.source) == Some(warning.message.as_str()) {
                self.dismissed_warnings
                    .insert(warning.source, warning.message.clone());
            }
        }
    }

    pub(super) fn update_crash_contexts(&self) {
        let fingerprint = self.crash_context_fingerprint();
        if self.crash_context_fingerprint.get() == Some(fingerprint) {
            return;
        }
        self.crash_context_fingerprint.set(Some(fingerprint));
        crate::crash::set_active_contexts(self.crash_contexts());
    }

    fn crash_context_fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};

        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        let mut count = 0_usize;
        for (task_key, task) in &self.active_tasks {
            0_u8.hash(&mut hasher);
            task_key.hash(&mut hasher);
            task.task_id.hash(&mut hasher);
            task.prompt.hash(&mut hasher);
            task.workflow_id.hash(&mut hasher);
            task.phase.hash(&mut hasher);
            count += 1;
            if count >= crate::crash::MAX_CRASH_CONTEXTS {
                return hasher.finish();
            }
        }
        for tab in &self.tabs {
            match &tab.kind {
                MainTabKind::ActiveTask(task) => {
                    1_u8.hash(&mut hasher);
                    task.task_id.hash(&mut hasher);
                    task.workflow_id.hash(&mut hasher);
                }
                MainTabKind::CodexSession(session) => {
                    2_u8.hash(&mut hasher);
                    session.thread_id.hash(&mut hasher);
                    session.session_id.hash(&mut hasher);
                    session.title.hash(&mut hasher);
                    std::mem::discriminant(&session.status).hash(&mut hasher);
                }
                MainTabKind::Process(process) => {
                    3_u8.hash(&mut hasher);
                    tab.id.hash(&mut hasher);
                    process.title.hash(&mut hasher);
                    std::mem::discriminant(&process.status).hash(&mut hasher);
                }
                _ => continue,
            }
            count += 1;
            if count >= crate::crash::MAX_CRASH_CONTEXTS {
                break;
            }
        }
        hasher.finish()
    }

    fn crash_contexts(&self) -> Vec<crate::crash::CrashContext> {
        let mut contexts = Vec::new();
        for (task_key, task) in &self.active_tasks {
            contexts.push(crate::crash::CrashContext {
                kind: "task".to_owned(),
                id: task
                    .task_id
                    .map(|id| id.to_string())
                    .or_else(|| Some(format!("task-key-{task_key}"))),
                title: task
                    .prompt
                    .as_deref()
                    .map(short_crash_context_title)
                    .unwrap_or_else(|| task_title_display(&task.workflow_id)),
                status: format!("{:?}", task.phase),
            });
            if contexts.len() >= crate::crash::MAX_CRASH_CONTEXTS {
                return contexts;
            }
        }
        for tab in &self.tabs {
            let Some(context) = crash_context_for_tab(tab) else {
                continue;
            };
            contexts.push(context);
            if contexts.len() >= crate::crash::MAX_CRASH_CONTEXTS {
                break;
            }
        }
        contexts
    }
}

fn crash_context_for_tab(tab: &MainTab) -> Option<crate::crash::CrashContext> {
    match &tab.kind {
        MainTabKind::ActiveTask(task) => Some(crate::crash::CrashContext {
            kind: "active_task_tab".to_owned(),
            id: task.task_id.map(|id| id.to_string()),
            title: task_title_display(&task.workflow_id),
            status: "open".to_owned(),
        }),
        MainTabKind::CodexSession(session) => Some(crate::crash::CrashContext {
            kind: "codex_session".to_owned(),
            id: session
                .thread_id
                .clone()
                .or_else(|| Some(session.session_id.to_string())),
            title: session.title.clone(),
            status: format!("{:?}", session.status),
        }),
        MainTabKind::Process(process) => Some(crate::crash::CrashContext {
            kind: "process".to_owned(),
            id: Some(tab.id.to_string()),
            title: process.title.clone(),
            status: format!("{:?}", process.status),
        }),
        _ => None,
    }
}

fn short_crash_context_title(value: &str) -> String {
    const MAX_TITLE_CHARS: usize = 120;
    let mut title = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if title.chars().count() > MAX_TITLE_CHARS {
        title = title.chars().take(MAX_TITLE_CHARS).collect::<String>();
        title.push_str("...");
    }
    title
}

#[derive(Debug, Clone)]
pub(super) struct PendingFinish {
    pub(super) task_id: Uuid,
    pub(super) status: Option<TaskStatus>,
    pub(super) suppress_step_failure_dialog: bool,
}
