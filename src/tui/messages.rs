use super::app::{PendingFinish, TrackerSyncFeedback};
use super::*;

pub(super) struct ChatHistoryResult {
    pub reply: Option<reply::ResolvedReply>,
    pub history: Result<(u64, tasks::SemanticTranscriptSource), String>,
    pub recovered: Option<InteractiveSessionRecord>,
}

#[allow(clippy::large_enum_variant)]
pub(super) enum TuiMessage {
    SteeringChanged,
    SteeringPaste(Uuid, Result<composer::steering::Paste, String>),
    PlanSplit(UserQuestionKey, Result<(), String>),
    ChatTree(Box<chat_tree::Update>),
    CatalogPartial(
        HarnessCatalog,
        Vec<HarnessKind>,
        BTreeMap<HarnessKind, (u64, crate::harness_catalog::DiscoveryState)>,
    ),
    CatalogError(String),
    ModelImage(Box<model_images::Publication>),
    CurrentImageChanged(Option<String>),
    LinkError(String),
    LinkStatus(String),
    Efforts(
        String,
        Box<Result<crate::harness_catalog::HarnessCatalogEntry>>,
    ),
    OpenCode(Uuid, Box<Result<opencode::View>>),
    ExplanationTranscript,
    ExplanationProgress(Uuid, Uuid, String),
    Explanation(Uuid, Uuid, explain::Outcome),
    ArtifactEntries(u64, Box<tasks::TaskOutputEntriesCache>),
    StepHistory(
        u64,
        Uuid,
        TaskKey,
        Box<Result<tasks::SemanticTranscriptSource, String>>,
    ),
    ChatReply(u64, Box<reply::ResolvedReply>),
    ReplyCopy(Uuid, u64, Uuid, Result<String, String>),
    ChatHistory(Uuid, u64, Box<ChatHistoryResult>),
    TranscriptLoaded(
        Uuid,
        u64,
        Utf8PathBuf,
        Box<Result<tasks::ArtifactPreviewSource, String>>,
    ),
    TranscriptCopy(Uuid, u64, Result<String, String>),
    PermissionPreview(Box<permissions::PreviewResult>),
    ReviewRows(Uuid, Result<Vec<ReviewRow>, String>),
    UiPreviewPickerRows(Uuid, Result<Vec<ui_preview::UiPreviewPickerRow>, String>),
    UiPreviewProgress {
        preview_id: Uuid,
        detail: String,
    },
    UiPreviewFinished {
        preview_id: Uuid,
        outcome: ui_preview::UiPreviewRunOutcome,
    },
    UiPreviewLoaded {
        tab_id: u64,
        preview_id: Uuid,
        result: Result<Box<crate::ui_preview_store::UiPreviewRecord>, String>,
    },
    PlanVisualProgress {
        key: plan_visual::PlanVisualKey,
        visual_id: Uuid,
        detail: String,
    },
    PlanVisualFinished {
        key: plan_visual::PlanVisualKey,
        visual_id: Uuid,
        outcome: plan_visual::PlanVisualRunOutcome,
    },
    DoctorFinished(DoctorReport),
    MuseRecheckFinished {
        id: u64,
        capability: HarnessCapability,
    },
    MuseFreshReady {
        tab_id: u64,
        prompt: String,
        replay: bool,
    },
    Task(TuiTaskMessage),
    QueueFinished {
        result: Result<QueueDrainReport, String>,
    },
    Session(TuiSessionMessage),
    ProcessExited {
        tab_id: u64,
        result: Result<PtyExit, String>,
    },
    ProcessPtyReaderFinished {
        tab_id: u64,
        result: Result<(), String>,
    },
    Refresh(TuiRefreshMessage),
    Projection(TuiProjectionMessage),
    Backlog(TuiBacklogMessage),
    Project(TuiProjectMessage),
    FolderOpened(Result<(), String>),
    GeneratedCommitMessage {
        id: Uuid,
        result: Result<GeneratedGitCommitPrefill, String>,
    },
    WorktreePruneFinished {
        result: Result<WorktreePruneReport, String>,
    },
    PromptSettings(PromptSettingsMessage),
    Onboarding(TuiOnboardingMessage),
}

pub(super) enum PromptExternalPollOutcome {
    Unchanged,
    Conflict,
    Reloaded {
        catalog: Box<PromptCatalog>,
        signature: Option<(u64, u64)>,
        keep_draft: bool,
    },
    Error(String),
}

pub(super) enum PromptSettingsMessage {
    ExternalPoll {
        generation: u64,
        outcome: PromptExternalPollOutcome,
    },
}

pub(super) enum TuiProjectMessage {
    Registered {
        generation: u64,
        result: Result<Vec<ProjectRow>, String>,
    },
    Refreshed {
        generation: u64,
        result: Result<Vec<ProjectRow>, String>,
    },
    LaunchFinished {
        target: ProjectLaunchTarget,
        result: Result<(), String>,
    },
}

pub(super) enum TuiProjectionMessage {
    Charts {
        generation: u64,
        result: Result<Box<ChartsState>, String>,
    },
    TaskDashboard {
        generation: u64,
        result: std::result::Result<Box<TaskDashboardSnapshot>, String>,
    },
    Queue {
        generation: u64,
        result: std::result::Result<QueueProjectionSnapshot, String>,
    },
    ConnectorConfig {
        generation: u64,
        result: std::result::Result<ConnectorConfigProjection, String>,
    },
    RepositoryIndex {
        generation: u64,
        kind: RepositoryIndexLoadKind,
        result: Box<std::result::Result<RepositoryIndexProjection, String>>,
    },
    RepositoryTabs {
        generation: u64,
        files: Vec<(u64, FileContent)>,
    },
    Unchanged {
        generation: u64,
        domain: ProjectionDomain,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProjectionDomain {
    TaskDashboard,
    Queue,
    ConnectorConfig,
}

pub(super) enum TuiTaskMessage {
    FixReview {
        task_key: TaskKey,
        review: crate::task_runner::fix::Review,
    },
    FixProgress {
        task_key: TaskKey,
        source: Uuid,
        stage: &'static str,
    },
    Deferred {
        task_key: TaskKey,
        reason: String,
    },
    Event {
        task_key: TaskKey,
        event: TaskEvent,
    },
    Events {
        task_key: TaskKey,
        events: Vec<TaskEvent>,
    },
    Finished {
        task_key: TaskKey,
        result: Result<TaskOutcome, String>,
    },
}

#[allow(clippy::large_enum_variant)]
pub(super) enum TuiSessionMessage {
    OutputReady(TuiSessionOutputTarget),
    CodexEvent {
        identity: CodexSessionTurnIdentity,
        event: CodexSessionEvent,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TuiSessionOutputTarget {
    Process { tab_id: u64 },
    Codex { tab_id: u64 },
}

pub(super) enum TuiRefreshMessage {
    ModelCatalog(CatalogRefresh),
    HarnessLimits(u64, HarnessLimitsRefresh),
    ClaudeLimits(u64, Option<Vec<acp_adapter::usage::UsageLimit>>),
    MuseLimits(u64, crate::muse::usage::RefreshOutcome),
    MuseLimitsObserved {
        allowance: crate::muse::usage::Allowance,
        live_msp: bool,
    },
    CopilotLimits(u64, Option<String>),
    OpenCodeLimits(u64, Result<crate::opencode_limits::LimitsOutcome, String>),
    AntigravityLimits(Result<crate::antigravity_limits::Snapshot, String>),
    BankedResetOutcome {
        message: String,
        applied: bool,
    },
    Project {
        request_id: u64,
        result: Box<ProjectRefreshResult>,
    },
    ProjectUnchanged {
        request_id: u64,
    },
}

pub(super) enum TuiBacklogMessage {
    GitHubSync {
        manual: bool,
        result: Result<crate::connectors::ConnectorsSyncReport, String>,
    },
    StartCheckFinished {
        item_id: Uuid,
        open_started_tab: Option<u64>,
        still_in_backlog: bool,
        result: Result<crate::connectors::BacklogCheckOutcome, String>,
    },
    ClaimFinished {
        source_chip: String,
        result: Result<crate::connectors::TrackerClaimReport, String>,
    },
    LocalIssueCreateFinished {
        task_id: Uuid,
        result: Result<Box<crate::connectors::LocalTrackerCreateOutcome>, String>,
    },
    PlanSyncFinished {
        task_id: Uuid,
        source_chip: Option<String>,
        warnings: Vec<String>,
    },
    TrackerLabelSync {
        edit_epoch: u64,
        result: Result<crate::connectors::LabelSyncOutcome, String>,
    },
}

fn normalize_sync_message(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn join_normalized_messages(items: &[String]) -> Option<String> {
    let parts: Vec<String> = items
        .iter()
        .map(|item| normalize_sync_message(item))
        .filter(|item| !item.is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join("; "))
}

fn tracker_sync_failure_detail(report: &crate::connectors::ConnectorsSyncReport) -> String {
    if let Some(warnings) = join_normalized_messages(&report.warnings) {
        return warnings;
    }
    let parts: Vec<String> = report
        .reports
        .iter()
        .filter(|entry| entry.enabled && entry.status == "failed")
        .map(|entry| {
            let error = entry
                .error
                .as_deref()
                .map(normalize_sync_message)
                .filter(|error| !error.is_empty())
                .unwrap_or_else(|| "unknown error".to_owned());
            format!(
                "connector '{}' ({}) failed: {error}",
                entry.connector_id,
                entry.provider.id()
            )
        })
        .collect();
    if parts.is_empty() {
        "unknown error".to_owned()
    } else {
        parts.join("; ")
    }
}

pub(super) enum TuiOnboardingMessage {
    GitChecked {
        request_id: u64,
        status: OnboardingGit,
    },
    GitHubChecked {
        request_id: u64,
        report: crate::github::GitHubReadinessReport,
    },
    LocalDetected {
        request_id: u64,
        result: ProjectDetectionResult,
    },
    DetectionBlocked {
        request_id: u64,
        error: String,
    },
    DetectionFinished {
        request_id: u64,
        result: ProjectDetectionResult,
    },
    TestRunProgress {
        request_id: u64,
        progress: OnboardingTestRunProgress,
    },
    TestRunFinished {
        request_id: u64,
        outcome: OnboardingTestRunOutcome,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct TuiMessageEffects {
    pub(super) redraw: bool,
    pub(super) deferred_redraw: bool,
    pub(super) check_work_queues: bool,
    pub(super) persist_state: bool,
    pub(super) session_output_only: bool,
}

impl TuiMessageEffects {
    pub(super) fn redraw() -> Self {
        Self {
            redraw: true,
            deferred_redraw: false,
            check_work_queues: false,
            persist_state: true,
            session_output_only: false,
        }
    }

    pub(super) fn session_output() -> Self {
        Self {
            redraw: true,
            deferred_redraw: false,
            check_work_queues: false,
            persist_state: false,
            session_output_only: true,
        }
    }

    pub(super) fn deferred_redraw() -> Self {
        Self {
            redraw: false,
            deferred_redraw: true,
            check_work_queues: false,
            persist_state: false,
            session_output_only: false,
        }
    }

    pub(super) fn redraw_and_check_work_queues() -> Self {
        Self {
            redraw: true,
            deferred_redraw: false,
            check_work_queues: true,
            persist_state: true,
            session_output_only: false,
        }
    }

    pub(super) fn merge(&mut self, other: Self) {
        let had_non_session_redraw = self.redraw && !self.session_output_only;
        let other_non_session_redraw = other.redraw && !other.session_output_only;
        self.redraw |= other.redraw;
        self.deferred_redraw |= other.deferred_redraw;
        self.check_work_queues |= other.check_work_queues;
        self.persist_state |= other.persist_state;
        self.session_output_only =
            self.redraw && !had_non_session_redraw && !other_non_session_redraw;
    }
}

impl TuiMessage {
    pub(super) fn effects(&self) -> TuiMessageEffects {
        match self {
            Self::PlanSplit(..) => TuiMessageEffects::redraw_and_check_work_queues(),
            Self::Efforts(..)
            | Self::CatalogError(_)
            | Self::SteeringChanged
            | Self::SteeringPaste(..)
            | Self::ModelImage(_)
            | Self::CurrentImageChanged(_)
            | Self::LinkStatus(_)
            | Self::LinkError(_)
            | Self::ChatTree(_)
            | Self::CatalogPartial(..)
            | Self::OpenCode(..) => TuiMessageEffects::redraw(),
            Self::QueueFinished { result: Ok(report) } if report.busy.is_some() => {
                TuiMessageEffects::redraw()
            }
            Self::Task(message) => message.effects(),
            Self::Backlog(message) => message.effects(),
            Self::QueueFinished { .. } => TuiMessageEffects::redraw_and_check_work_queues(),
            Self::ProcessExited { .. } | Self::ProcessPtyReaderFinished { .. } => {
                TuiMessageEffects::redraw()
            }
            Self::Session(message) => message.effects(),
            Self::Projection(
                TuiProjectionMessage::Queue { .. } | TuiProjectionMessage::TaskDashboard { .. },
            ) => TuiMessageEffects::redraw_and_check_work_queues(),
            Self::Projection(TuiProjectionMessage::Unchanged { .. })
            | Self::Refresh(TuiRefreshMessage::ProjectUnchanged { .. })
            | Self::PromptSettings(PromptSettingsMessage::ExternalPoll {
                outcome: PromptExternalPollOutcome::Unchanged,
                ..
            }) => TuiMessageEffects::default(),
            Self::PromptSettings(_) => TuiMessageEffects {
                redraw: true,
                deferred_redraw: false,
                check_work_queues: false,
                persist_state: false,
                session_output_only: false,
            },
            Self::DoctorFinished(_)
            | Self::MuseRecheckFinished { .. }
            | Self::Refresh(_)
            | Self::Projection(_)
            | Self::Project(_)
            | Self::FolderOpened(_)
            | Self::GeneratedCommitMessage { .. }
            | Self::WorktreePruneFinished { .. }
            | Self::ExplanationTranscript
            | Self::ExplanationProgress(..)
            | Self::Explanation(..)
            | Self::ArtifactEntries(..)
            | Self::StepHistory(..)
            | Self::ChatReply(..)
            | Self::ReplyCopy(..)
            | Self::ChatHistory(..)
            | Self::TranscriptLoaded(..)
            | Self::TranscriptCopy(..)
            | Self::PermissionPreview(..)
            | Self::ReviewRows(..)
            | Self::UiPreviewPickerRows(..)
            | Self::UiPreviewProgress { .. }
            | Self::UiPreviewLoaded { .. }
            | Self::PlanVisualProgress { .. }
            | Self::PlanVisualFinished { .. }
            | Self::MuseFreshReady { .. }
            | Self::Onboarding(_) => TuiMessageEffects::redraw(),
            Self::UiPreviewFinished {
                outcome: ui_preview::UiPreviewRunOutcome::Completed(_),
                ..
            } => TuiMessageEffects {
                redraw: true,
                deferred_redraw: false,
                check_work_queues: false,
                persist_state: true,
                session_output_only: false,
            },
            Self::UiPreviewFinished { .. } => TuiMessageEffects::redraw(),
        }
    }
}

impl TuiTaskMessage {
    fn effects(&self) -> TuiMessageEffects {
        match self {
            Self::FixReview { .. } | Self::FixProgress { .. } => TuiMessageEffects::redraw(),
            Self::Deferred { .. } | Self::Finished { .. } => {
                TuiMessageEffects::redraw_and_check_work_queues()
            }
            Self::Event { event, .. } => task_event_message_effects(event),
            Self::Events { events, .. } => {
                events
                    .iter()
                    .fold(TuiMessageEffects::default(), |mut effects, event| {
                        effects.merge(task_event_message_effects(event));
                        effects
                    })
            }
        }
    }
}

impl TuiSessionMessage {
    fn effects(&self) -> TuiMessageEffects {
        match self {
            Self::OutputReady(_) => TuiMessageEffects::session_output(),
            Self::CodexEvent {
                event:
                    CodexSessionEvent::Output { .. }
                    | CodexSessionEvent::ActiveTools(_)
                    | CodexSessionEvent::Progress(_),
                ..
            } => TuiMessageEffects::session_output(),
            Self::CodexEvent { .. } => TuiMessageEffects::redraw(),
        }
    }
}

impl TuiBacklogMessage {
    fn effects(&self) -> TuiMessageEffects {
        match self {
            Self::GitHubSync { .. }
            | Self::StartCheckFinished { .. }
            | Self::LocalIssueCreateFinished { .. } => {
                TuiMessageEffects::redraw_and_check_work_queues()
            }
            Self::ClaimFinished { .. } | Self::PlanSyncFinished { .. } => {
                TuiMessageEffects::redraw()
            }
            Self::TrackerLabelSync { result, .. } => match result {
                Ok(
                    crate::connectors::LabelSyncOutcome::SkippedNoDefaultTracker
                    | crate::connectors::LabelSyncOutcome::SkippedEmptyRemote
                    | crate::connectors::LabelSyncOutcome::SkippedConcurrentEdit,
                ) => TuiMessageEffects::default(),
                Ok(crate::connectors::LabelSyncOutcome::Synced { .. }) | Err(_) => {
                    TuiMessageEffects {
                        redraw: true,
                        deferred_redraw: false,
                        check_work_queues: false,
                        persist_state: false,
                        session_output_only: false,
                    }
                }
            },
        }
    }
}

fn task_event_message_effects(event: &TaskEvent) -> TuiMessageEffects {
    match event {
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::Progress { .. }
            | crate::harness_adapters::HarnessStreamEvent::Stdout { .. }
            | crate::harness_adapters::HarnessStreamEvent::Stderr { .. }
            | crate::harness_adapters::HarnessStreamEvent::SemanticTranscript { .. }
            | crate::harness_adapters::HarnessStreamEvent::Selection { .. }
            | crate::harness_adapters::HarnessStreamEvent::Usage { .. },
        )
        | TaskEvent::TranscriptAdvanced { .. } => TuiMessageEffects::deferred_redraw(),
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::UserQuestion { .. }
            | crate::harness_adapters::HarnessStreamEvent::AutoAnsweredQuestion { .. }
            | crate::harness_adapters::HarnessStreamEvent::RateLimit { .. },
        )
        | TaskEvent::Started { .. }
        | TaskEvent::Running { .. }
        | TaskEvent::StepStarted { .. }
        | TaskEvent::StepFinished { .. } => TuiMessageEffects::redraw(),
    }
}

pub(super) fn quiet_audit_codebase_group_child(metadata: &TaskMetadata) -> bool {
    matches!(
        metadata
            .input
            .as_ref()
            .and_then(|input| input.input.as_ref())
            .and_then(|input| input.get("audit_codebase"))
            .and_then(|audit| audit.get("kind"))
            .and_then(serde_json::Value::as_str),
        Some("inventory" | "prompt_refinement" | "audit")
    )
}

impl TuiApp {
    #[cfg(test)]
    pub(super) fn handle_tui_message(&mut self, message: TuiMessage) {
        self.handle_tui_message_inner(message, None);
    }

    pub(super) fn handle_tui_message_with_sender(
        &mut self,
        message: TuiMessage,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        self.handle_tui_message_inner(message, Some(app_tx));
    }

    fn handle_tui_message_inner(
        &mut self,
        message: TuiMessage,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        match message {
            TuiMessage::UiPreviewPickerRows(id, result) => {
                self.publish_ui_preview_picker_rows(id, result)
            }
            TuiMessage::UiPreviewProgress { preview_id, detail } => {
                self.ui_preview_progress(preview_id, detail)
            }
            TuiMessage::UiPreviewFinished {
                preview_id,
                outcome,
            } => self.ui_preview_finished(preview_id, outcome),
            TuiMessage::UiPreviewLoaded {
                tab_id,
                preview_id,
                result,
            } => self.ui_preview_loaded(tab_id, preview_id, result),
            TuiMessage::PlanVisualProgress {
                key,
                visual_id,
                detail,
            } => self.plan_visual_progress(key, visual_id, detail),
            TuiMessage::PlanVisualFinished {
                key,
                visual_id,
                outcome,
            } => self.plan_visual_finished(key, visual_id, outcome),
            TuiMessage::OpenCode(id, result) => self.opencode_result(id, *result),
            TuiMessage::PromptSettings(message) => self.handle_prompt_settings_message(message),
            TuiMessage::Efforts(model, result) => {
                self.model_probes.remove(&model);
                match *result {
                    Err(e) => {
                        // Selected-model effort probes are local diagnostics,
                        // not whole-list discovery checks.
                        self.model_catalog_warning =
                            Some(format!("OpenCode discovery failed: {e:#}"));
                        self.model_catalog_local_warning =
                            Some(format!("OpenCode discovery failed: {e:#}"));
                    }
                    Ok(entry) => {
                        let current = self
                            .model_catalog
                            .harnesses
                            .entry(HarnessKind::OpenCode)
                            .or_default();
                        current.publish(entry);
                    }
                }
            }
            TuiMessage::PlanSplit(key, result) => {
                if self.splitting.as_ref() == Some(&key) {
                    self.splitting = None;
                    match result {
                        Ok(()) => {
                            if self
                                .pending_user_question_dialog()
                                .is_some_and(|q| q.key == key)
                            {
                                self.subtasks = None;
                                self.user_question_state = None;
                            }
                            if let Some(id) = key.workflow_task_id()
                                && let Some(task) = self.active_task_key_for_task_id(id)
                            {
                                self.detach_scheduled_task(task, id);
                            }
                            self.release_protected_user_question(&key);
                            self.saved_user_question_drafts.remove(&key);
                            self.refresh_tasks();
                        }
                        Err(e) => self.error_message = Some(e),
                    }
                }
            }
            TuiMessage::CurrentImageChanged(error) => {
                self.images.invalidate();
                self.status_message = Some(error.map_or_else(
                    || "Image changed. Refreshing preview. Click again to open.".into(),
                    |reason| format!("Image unavailable: {reason}"),
                ));
            }
            TuiMessage::SteeringChanged => {}
            TuiMessage::SteeringPaste(id, result) => self.apply_steering_paste(id, result),
            TuiMessage::ModelImage(publication) => self.images.publish(*publication),
            TuiMessage::LinkStatus(status) => self.status_message = Some(status),
            TuiMessage::LinkError(error) => self.error_message = Some(error),
            TuiMessage::CatalogError(error) => {
                self.model_catalog_local_warning = Some(error.clone());
                self.model_catalog_warning = Some(error);
            }
            TuiMessage::ChatTree(result) => self.tree_update(*result),
            TuiMessage::CatalogPartial(catalog, fresh, discoveries) => {
                self.publish_catalog(catalog, fresh, &discoveries);
            }
            TuiMessage::DoctorFinished(report) => {
                self.doctor_pending = false;
                self.diagnostic_id = self.diagnostic_id.saturating_add(1);
                self.diagnostic_applied_id = self.diagnostic_id;
                self.finish_codex_auth(&report);
                self.doctor_report = Some(report);
                self.sync_provider_readiness();
                if let Some(tx) = app_tx {
                    self.start_next_diagnostic(tx);
                }
            }
            TuiMessage::MuseFreshReady {
                tab_id,
                prompt,
                replay,
            } => {
                let Some(app_tx) = app_tx else {
                    return;
                };
                if self.tab_by_id(tab_id).is_some() {
                    self.activate_tab_by_id(tab_id);
                }
                let intent = if replay {
                    SubmissionIntent::Replay
                } else {
                    SubmissionIntent::Replacement
                };
                if let Err(error) = self.submit_interactive_launch(None, &prompt, app_tx, intent) {
                    self.error_message = Some(format!("Cannot start fresh Muse chat: {error:#}"));
                }
            }
            TuiMessage::MuseRecheckFinished { id, capability } => {
                self.finish_muse_recheck(id, capability, app_tx);
            }
            TuiMessage::Task(message) => self.handle_task_message(message, app_tx),
            TuiMessage::QueueFinished { result } => {
                self.queue_worker_active = false;
                match result {
                    Ok(report) => {
                        if let Some(app_tx) = app_tx {
                            self.invalidate_queue_projection(Some(app_tx));
                        } else {
                            self.refresh_queue();
                        }
                        let reworked_count =
                            self.enqueue_queue_reworked_tasks(&report.reworked_task_ids);
                        let has_queue_warnings = !report.warnings.is_empty();
                        if has_queue_warnings {
                            self.queue_notice_warning = Some(report.warnings.join("; "));
                            self.dismissed_warnings.remove(&WarningSource::QueueNotice);
                        }
                        if let Some(busy) = report.busy {
                            self.status_message = Some(busy.status_text());
                        } else if let Some(blocked) = report.blocked {
                            self.queue_warning =
                                Some(queue_blocker_warning(&blocked, self.icon_mode));
                            self.status_message = Some("queue blocked".to_owned());
                        } else if reworked_count > 0 {
                            self.status_message =
                                Some(format!("queue reworked {reworked_count} task(s)"));
                        } else if has_queue_warnings && !self.display_unavailable() {
                            self.status_message = Some("queue drained with warnings".to_owned());
                        } else if !self.display_unavailable() {
                            self.status_message = Some("queue drained".to_owned());
                        }
                    }
                    Err(error) => {
                        self.error_message = Some(error);
                        if let Some(app_tx) = app_tx {
                            self.invalidate_queue_projection(Some(app_tx));
                        } else {
                            self.refresh_queue();
                        }
                    }
                }
                self.request_workflow_refresh(true);
                self.refresh_workflows();
            }
            TuiMessage::Session(message) => self.handle_session_message(message, app_tx),
            TuiMessage::ProcessExited { tab_id, result } => {
                self.handle_process_session_exited(tab_id, result);
            }
            TuiMessage::ProcessPtyReaderFinished { tab_id, result } => {
                self.handle_process_pty_reader_finished(tab_id, result);
            }
            TuiMessage::ExplanationTranscript => {
                self.invalidate_task_dashboard_projection(self.runtime_tx.clone().as_ref());
            }
            TuiMessage::ExplanationProgress(id, request, detail) => {
                if let Some(panel) = self.explanations.get_mut(&id) {
                    panel.set_progress(request, detail);
                }
            }
            TuiMessage::Explanation(id, request, result) => {
                if matches!(result, explain::Outcome::ReadOnlyCacheMiss) {
                    if let Some(panel) = self.explanations.get_mut(&id)
                        && panel.matches_request(request)
                    {
                        panel.close();
                        self.status_message = Some(
                            "Workspace is read-only; cached explanation unavailable.".to_owned(),
                        );
                    }
                } else if let Some(panel) = self.explanations.get_mut(&id) {
                    panel.finish(request, result);
                }
            }
            TuiMessage::ArtifactEntries(tab, cache) => self.publish_entries(tab, *cache),
            TuiMessage::StepHistory(boundary, request, key, result) => {
                if let Some(active) = self.active_tasks.get_mut(&key)
                    && active.semantic_transcript.request == Some(request)
                {
                    active.semantic_transcript.request = None;
                    if let Some(folds) = active.semantic_transcript.queued_history.take() {
                        self.request_step_history(key, folds);
                        return;
                    }
                    match *result {
                        Ok(history) => {
                            if let Some(warning) = &history.warning {
                                self.error_message = Some(warning.clone());
                            }
                            active.semantic_transcript.publish_history(history);
                        }
                        Err(error) => {
                            active.semantic_transcript.retry_history =
                                Some(std::time::Instant::now() + std::time::Duration::from_secs(1));
                            self.error_message = Some(error);
                        }
                    }
                    if active.semantic_transcript.boundary > boundary {
                        let folds = active
                            .tab_id
                            .and_then(|id| self.transcript_fold_states.get(&id))
                            .cloned()
                            .unwrap_or_default();
                        self.request_step_history(key, folds);
                    }
                }
            }
            TuiMessage::ChatReply(id, reply) => self.publish_reply(id, *reply),
            TuiMessage::ReplyCopy(copy, id, request, result) => {
                self.publish_reply_copy(copy, id, request, result)
            }
            TuiMessage::ChatHistory(request, tab, result) => {
                if let Some(mut recovered) = result.recovered
                    && let Some(chat) = self.codex_session_tab_mut_by_id(tab)
                    && chat.history_request.is_some_and(|(id, _)| id == request)
                    && chat.session_id == recovered.id
                {
                    chat.transcript_only |= recovered.status.is_running();
                    self.invalidate_session_usage(recovered.id);
                    self.invalidate_task_dashboard_projection(None);
                    recovered.attach_live_tab(tab);
                    if let Some(record) = self
                        .interactive_sessions
                        .iter_mut()
                        .find(|r| r.id == recovered.id)
                    {
                        *record = recovered;
                    }
                    self.sync_chat_composer();
                }
                let valid = result.history.is_ok()
                    && self
                        .codex_session_tab_mut_by_id(tab)
                        .is_some_and(|t| t.history_request.is_some_and(|(r, _)| r == request));
                self.publish_chat_history(request, tab, result.history);
                if valid && let Some(reply) = result.reply {
                    self.publish_reply(tab, reply);
                }
            }
            TuiMessage::TranscriptLoaded(request, tab, path, result) => {
                self.publish_transcript(request, tab, path, *result)
            }
            TuiMessage::TranscriptCopy(request, tab, result) => {
                if self.pending_transcript_copy == Some(request) {
                    self.pending_transcript_copy = None;
                    if self.tab_by_id(tab).is_some() {
                        self.publish_artifact_copy(result);
                    }
                }
            }
            TuiMessage::PermissionPreview(result) => self.finish_permission_preview(*result),
            TuiMessage::ReviewRows(id, rows) => self.publish_review_rows(id, rows),
            TuiMessage::Refresh(message) => self.handle_refresh_message(message),
            TuiMessage::Projection(message) => {
                self.handle_projection_message(message, app_tx);
            }
            TuiMessage::Backlog(message) => self.handle_backlog_message(message, app_tx),
            TuiMessage::Project(message) => self.handle_project_message(message, app_tx),
            TuiMessage::FolderOpened(result) => self.finish_folder_launch(result),
            TuiMessage::GeneratedCommitMessage { id, result } => {
                // The loop still drains input for the spinner before the next draw.
                if let Some(request) = &mut self.commit_generation
                    && request.id == id
                {
                    request.result = Some(result);
                }
            }
            TuiMessage::WorktreePruneFinished { result } => {
                self.handle_worktree_prune_finished(result);
            }
            TuiMessage::Onboarding(message) => self.handle_onboarding_message(message),
        }
        self.reconcile_dismissed_warnings();
    }

    fn handle_task_message(
        &mut self,
        message: TuiTaskMessage,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        let task_key = match &message {
            TuiTaskMessage::Finished { task_key, .. }
            | TuiTaskMessage::FixReview { task_key, .. }
            | TuiTaskMessage::FixProgress { task_key, .. }
            | TuiTaskMessage::Deferred { task_key, .. }
            | TuiTaskMessage::Event { task_key, .. }
            | TuiTaskMessage::Events { task_key, .. } => task_key,
        };
        // A replacement launch always has a fresh key. Late events must not
        // resurrect its predecessor or reset an existing prompt deadline.
        let Some(active) = self
            .active_tasks
            .get_mut(task_key)
            .filter(|a| !a.worker_exited)
        else {
            return;
        };
        let finished = matches!(message, TuiTaskMessage::Finished { .. });
        self.dashboard_frame_cache.clear();
        match message {
            TuiTaskMessage::FixReview { review, .. } => {
                if let Some(task_id) = active.task_id
                    && !review.approve.is_closed()
                {
                    self.completion_result_dialogs
                        .push_back(CompletionResultDialog {
                            fix_approval: Some(review.approve),
                            fix_origin: None,
                            history: None,
                            task_id,
                            step_id: "fix-review".into(),
                            title: review.title.into(),
                            difficulty: None,
                            execution: None,
                            origin: None,
                            preview_available: false,
                            ui_preview_summary: None,
                            result: CompletionResult::Markdown(review.markdown),
                            plan_reading: Default::default(),
                            body_scroll: 0,
                        });
                    self.reveal_pending_modal_dialogs();
                }
            }
            TuiTaskMessage::FixProgress { source, stage, .. } => {
                active.fix_progress = Some((source, stage));
                if let Some(projection) = self.dashboard_task_projections.get_mut(&source) {
                    projection.fix_status = Some(stage);
                }
            }
            // A stop can arrive after admission deferred but before we received its result.
            TuiTaskMessage::Deferred { task_key, .. }
            | TuiTaskMessage::Finished {
                task_key,
                result:
                    Ok(TaskOutcome {
                        status: TaskStatus::WaitingForDependencies,
                        ..
                    }),
            } if active.stop_requested => {
                let id = active.task_id;
                active.live_answer_sender = None;
                active.phase = ActiveTaskPhase::Queued;
                if let Err(error) = self.stop_queued_run(task_key) {
                    self.error_message = Some(format!("{error:#}"));
                } else if let Some(id) = id {
                    self.replace_active_task_tab(task_key, id);
                }
                self.request_workflow_refresh(true);
                return;
            }
            TuiTaskMessage::Deferred { task_key, reason } => {
                if let Some(id) = active.task_id {
                    self.release_queued_slot(task_key, id);
                    if let Some(p) = self.dashboard_task_projections.get_mut(&id) {
                        p.git_wait = Some(reason.clone());
                    }
                }
                self.status_message = Some(reason);
                self.request_workflow_refresh(true);
            }
            TuiTaskMessage::Event { task_key, event } => {
                self.handle_task_event(task_key, event);
            }
            TuiTaskMessage::Events { task_key, events } => {
                for event in events {
                    self.handle_task_event(task_key, event);
                }
            }
            TuiTaskMessage::Finished {
                task_key,
                result: Ok(outcome),
            } => {
                if outcome.status == TaskStatus::Stopped
                    && self
                        .active_tasks
                        .get(&task_key)
                        .is_some_and(|a| a.stop_requested)
                    && let Err(error) =
                        crate::checkout_gate::stop_if_owner(&self.state_dir, outcome.task_id)
                {
                    self.error_message = Some(format!("{error:#}"));
                }
                let diagnostic = self.is_active_diagnostic(task_key);
                if outcome.status == TaskStatus::WaitingForUser {
                    let serial = self.active_task_is_serial(task_key);
                    if let Some(active) = self.active_tasks.get_mut(&task_key) {
                        active.worker_exited = true;
                        active.answer_order = None;
                        active.reservation = Some(if serial {
                            SlotReservation::Reserved
                        } else {
                            SlotReservation::Until(
                                tokio::time::Instant::now() + Duration::from_secs(120),
                            )
                        });
                        active.rate_limit_started_at = None;
                        active.task_id = Some(outcome.task_id);
                        active.task_dir = Some(outcome.task_dir.clone());
                        active.last_activity_at = Some(OffsetDateTime::now_utc());
                        active.live_answer_sender = None;
                    }
                    self.status_message =
                        Some(format!("task {} waiting for user", outcome.task_id));
                    self.request_workflow_refresh(true);
                    if !diagnostic && self.selected_task_card.is_none() {
                        self.selected_task_card = Some(TaskCardSelection::Active(task_key));
                    }
                    return;
                }
                let suppress_step_failure_dialog = self
                    .active_tasks
                    .get(&task_key)
                    .is_some_and(|active| active.suppress_step_failure_dialog_on_finish);
                self.replace_active_task_tab(task_key, outcome.task_id);
                self.active_tasks.remove(&task_key);
                self.status_message =
                    Some(format!("task {} {:?}", outcome.task_id, outcome.status));
                if self.runtime_tx.is_none() {
                    self.refresh_tasks();
                }
                self.pending_finishes.push(PendingFinish {
                    task_id: outcome.task_id,
                    status: Some(outcome.status),
                    suppress_step_failure_dialog,
                });
                if self.runtime_tx.is_none() {
                    self.refresh_project_state();
                }
                self.harness_limits_refresh_due = true;
                if self.selected_task_card == Some(TaskCardSelection::Active(task_key))
                    || (!diagnostic
                        && outcome.status != TaskStatus::Blocked
                        && self.selected_task_card.is_none())
                {
                    self.selected_task_card = Some(TaskCardSelection::Recent(outcome.task_id));
                }
            }
            TuiTaskMessage::Finished {
                task_key,
                result: Err(error),
            } => {
                let (failed_task_id, suppress_step_failure_dialog) = self
                    .active_tasks
                    .get(&task_key)
                    .map(|active| {
                        (
                            active.task_id,
                            active.suppress_step_failure_dialog_on_finish,
                        )
                    })
                    .unwrap_or((None, false));
                if let Some(task_id) = failed_task_id {
                    self.replace_active_task_tab(task_key, task_id);
                    self.run_action_errors.insert(task_id, error.clone());
                    if self.selected_task_card == Some(TaskCardSelection::Active(task_key))
                        || (!self.is_active_diagnostic(task_key)
                            && self.selected_task_card.is_none())
                    {
                        self.selected_task_card = Some(TaskCardSelection::Recent(task_id));
                    }
                }
                if let Some(active) = self.active_tasks.get_mut(&task_key) {
                    active.error = Some(error.clone());
                }
                self.active_tasks.remove(&task_key);
                self.error_message = Some(error);
                if self.runtime_tx.is_none() {
                    self.refresh_tasks();
                }
                if let Some(task_id) = failed_task_id {
                    self.pending_finishes.push(PendingFinish {
                        task_id,
                        status: None,
                        suppress_step_failure_dialog,
                    });
                }
                if self.runtime_tx.is_none() {
                    self.refresh_project_state();
                }
                self.harness_limits_refresh_due = true;
            }
        }
        if finished {
            if self.runtime_tx.is_some() {
                self.request_workflow_refresh(true);
            } else {
                self.apply_pending_finishes(app_tx);
            }
        }
    }

    pub(super) fn apply_pending_finishes(
        &mut self,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        for PendingFinish {
            task_id,
            status,
            suppress_step_failure_dialog,
        } in std::mem::take(&mut self.pending_finishes)
        {
            if self
                .recent_task(task_id)
                .is_some_and(|run| crate::diagnostic::origin(&run.metadata).is_some())
                && status != Some(TaskStatus::Completed)
            {
                self.enqueue_completion_result_dialog_for_task(task_id);
                if self
                    .completion_result_dialogs
                    .iter()
                    .any(|d| d.task_id == task_id)
                {
                    continue;
                }
            }
            if status == Some(TaskStatus::WaitingForDependencies) {
                // Admission deferred. Keep any extractor for the eventual run.
                continue;
            }
            if let Some(status) = status {
                let handled_feature_suggestions =
                    match self.handle_feature_suggestions_terminal_run(task_id, status) {
                        Ok(handled) => handled,
                        Err(error) => {
                            self.error_message = Some(format!("{error:#}"));
                            true
                        }
                    };
                let handled_audit_codebase = match self
                    .handle_audit_codebase_modules_terminal_run(task_id, status, app_tx)
                {
                    Ok(handled) => handled,
                    Err(error) => {
                        self.error_message = Some(format!("{error:#}"));
                        true
                    }
                };
                let handled_audit_codebase_summary = match self
                    .handle_audit_codebase_summary_terminal_run(task_id, status, app_tx)
                {
                    Ok(handled) => handled,
                    Err(error) => {
                        self.error_message = Some(format!("{error:#}"));
                        true
                    }
                };
                let quiet_audit_codebase_child = self
                    .recent_task(task_id)
                    .is_some_and(|run| quiet_audit_codebase_group_child(&run.metadata));
                if status == TaskStatus::Completed
                    && !handled_feature_suggestions
                    && !handled_audit_codebase
                    && !handled_audit_codebase_summary
                    && !quiet_audit_codebase_child
                    && self
                        .recent_task(task_id)
                        .is_none_or(|task| task.metadata.plan_member().is_none())
                {
                    self.enqueue_completion_result_dialog_for_task(task_id);
                }
                if status == TaskStatus::Failed
                    && !suppress_step_failure_dialog
                    && !handled_feature_suggestions
                    && !handled_audit_codebase
                    && !handled_audit_codebase_summary
                    && !quiet_audit_codebase_child
                {
                    self.enqueue_step_failure_dialog_for_task(task_id);
                }
                if let Err(error) = self.handle_for_each_terminal_run(task_id, status) {
                    self.error_message = Some(format!("{error:#}"));
                }
            } else {
                let handled_feature_suggestions = self.pending_feature_suggestions.remove(&task_id);
                let handled_audit_codebase =
                    self.pending_audit_codebase_extractors.remove(&task_id);
                let quiet_audit_codebase_child = self
                    .recent_task(task_id)
                    .is_some_and(|run| quiet_audit_codebase_group_child(&run.metadata));
                if !suppress_step_failure_dialog
                    && !handled_feature_suggestions
                    && handled_audit_codebase.is_none()
                    && !quiet_audit_codebase_child
                {
                    self.enqueue_step_failure_dialog_for_task(task_id);
                }
                self.pending_for_each_extractors.remove(&task_id);
            }
        }
    }

    fn handle_session_message(
        &mut self,
        message: TuiSessionMessage,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        match message {
            TuiSessionMessage::OutputReady(target) => match target {
                TuiSessionOutputTarget::Process { tab_id } => {
                    self.drain_process_output_buffer_for_tab(tab_id);
                }
                TuiSessionOutputTarget::Codex { tab_id } => {
                    self.drain_codex_session_output_buffer(tab_id);
                }
            },
            TuiSessionMessage::CodexEvent { identity, event } => {
                // Background host events belong to the chat, not to a turn
                // generation; they route by tab/session identity only.
                let background = matches!(
                    event,
                    CodexSessionEvent::OpenCodeHostStarted { .. }
                        | CodexSessionEvent::OpenCodeBackgroundState { .. }
                        | CodexSessionEvent::OpenCodeBackground { .. }
                        | CodexSessionEvent::OpenCodeBackgroundQuestion { .. }
                        | CodexSessionEvent::OpenCodeSteerDelivery { .. }
                        | CodexSessionEvent::OpenCodePostureSwitch { .. }
                        | CodexSessionEvent::AutoAnsweredQuestion { .. }
                        | CodexSessionEvent::AutoAnsweredTranscript { .. }
                );
                // A replacement session can reuse a tab and generation. Never
                // attribute a late provider confirmation to its successor.
                // Persistent Muse background events are chat-scoped rather
                // than tied to the Forgra turn that happened to launch the
                // worker.
                let muse_chat_scoped = matches!(
                    &event,
                    CodexSessionEvent::MuseBackgroundActivity(_)
                        | CodexSessionEvent::MuseBackgroundQuestion { .. }
                        | CodexSessionEvent::MuseBackgroundQuestionUnavailable { .. }
                        | CodexSessionEvent::MuseWorkerRegistered { .. }
                        | CodexSessionEvent::AutoAnsweredQuestion { .. }
                );
                if (background
                    && self
                        .codex_session_tab_ref_by_id(identity.tab_id)
                        .is_some_and(|tab| tab.session_id == identity.session_id))
                    || self
                        .codex_session_tab_ref_by_id(identity.tab_id)
                        .is_some_and(|tab| {
                            tab.session_id == identity.session_id
                                && (tab.active_turn_index == Some(identity.turn_index)
                                    || (muse_chat_scoped
                                        && tab.harness == InteractiveHarness::Muse))
                        })
                {
                    self.handle_codex_session_event_with_sender(
                        identity.tab_id,
                        identity.turn_generation,
                        event,
                        app_tx,
                    );
                }
            }
        }
    }

    fn handle_process_session_exited(&mut self, tab_id: u64, result: Result<PtyExit, String>) {
        self.drain_process_output_buffer_for_tab(tab_id);
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return;
        };
        match result {
            Ok(exit) if exit.success => {
                self.handle_process_success_exit(index, exit);
            }
            Ok(exit) => {
                self.handle_process_unsuccessful_exit(index, exit);
            }
            Err(error) => {
                self.handle_process_wait_error(index, error);
            }
        }
    }

    fn handle_process_pty_reader_finished(&mut self, tab_id: u64, result: Result<(), String>) {
        self.drain_process_output_buffer_for_tab(tab_id);
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return;
        };
        match result {
            Ok(()) => self.handle_process_reader_finished_ok(index),
            Err(error) => self.handle_process_reader_error(index, error),
        }
    }

    fn handle_process_success_exit(&mut self, index: usize, exit: PtyExit) {
        let keep_open_on_success = match &self.tabs[index].kind {
            MainTabKind::Process(tab) => {
                if tab.status.is_killed() || !tab.status.is_running() {
                    return;
                }
                tab.keep_open_on_success
            }
            _ => return,
        };
        if keep_open_on_success {
            let (title, refresh_git) = match &self.tabs[index].kind {
                MainTabKind::Process(tab) => (tab.title.clone(), tab.refresh_git_on_exit),
                _ => return,
            };
            self.set_process_tab_status(index, PtyStatus::Exited(exit));
            self.status_message = Some(format!("{title} exited successfully"));
            if refresh_git {
                self.request_git_event_refresh_via_runtime();
            }
            return;
        }
        let finalize_now = match &mut self.tabs[index].kind {
            MainTabKind::Process(tab) => {
                if tab.status.is_killed() || !tab.status.is_running() {
                    return;
                }
                let finalize_now = if tab.drain_state.reader_finished {
                    true
                } else {
                    tab.drain_state.pending_success = Some(exit);
                    false
                };
                clear_process_handles(tab);
                finalize_now
            }
            _ => return,
        };
        if finalize_now {
            self.finalize_process_success_exit(index);
        }
    }

    fn handle_process_unsuccessful_exit(&mut self, index: usize, exit: PtyExit) {
        let refresh_git = match &mut self.tabs[index].kind {
            MainTabKind::Process(tab) => {
                if tab.status.is_killed() || !tab.status.is_running() {
                    return;
                }
                tab.drain_state.pending_success = None;
                tab.refresh_git_on_exit
            }
            _ => return,
        };
        let label = exit_status_label(&exit);
        self.set_process_tab_status(index, PtyStatus::Exited(exit));
        self.error_message = Some(format!("terminal exited {label}"));
        if refresh_git {
            self.request_git_event_refresh_via_runtime();
        }
    }

    fn handle_process_wait_error(&mut self, index: usize, error: String) {
        let refresh_git = match &mut self.tabs[index].kind {
            MainTabKind::Process(tab) => {
                if tab.status.is_killed() || !tab.status.is_running() {
                    return;
                }
                tab.drain_state.pending_success = None;
                tab.refresh_git_on_exit
            }
            _ => return,
        };
        self.set_process_tab_status(index, PtyStatus::Failed(error.clone()));
        self.error_message = Some(error);
        if refresh_git {
            self.request_git_event_refresh_via_runtime();
        }
    }

    fn handle_process_reader_finished_ok(&mut self, index: usize) {
        let pending_success = match &mut self.tabs[index].kind {
            MainTabKind::Process(tab) => {
                if tab.status.is_killed() {
                    return;
                }
                tab.drain_state.reader_finished = true;
                if tab.status.is_running() {
                    tab.drain_state.pending_success.take()
                } else {
                    tab.drain_state.pending_success = None;
                    None
                }
            }
            _ => return,
        };
        if pending_success.is_some() {
            self.finalize_process_success_exit(index);
        }
    }

    fn handle_process_reader_error(&mut self, index: usize, error: String) {
        let should_fail = match &mut self.tabs[index].kind {
            MainTabKind::Process(tab) => {
                if tab.status.is_killed() {
                    return;
                }
                tab.drain_state.reader_finished = true;
                tab.drain_state.pending_success = None;
                tab.status.is_running()
            }
            _ => return,
        };
        if should_fail {
            self.set_process_tab_status(index, PtyStatus::Failed(error.clone()));
            self.error_message = Some(error);
        }
    }

    fn finalize_process_success_exit(&mut self, index: usize) {
        let (title, refresh_git) = match &self.tabs[index].kind {
            MainTabKind::Process(tab) => (tab.title.clone(), tab.refresh_git_on_exit),
            _ => return,
        };
        self.remove_tab_by_index(index);
        self.status_message = Some(format!("{title} exited successfully"));
        if refresh_git {
            self.request_git_event_refresh_via_runtime();
        }
    }

    fn handle_refresh_message(&mut self, message: TuiRefreshMessage) {
        match message {
            TuiRefreshMessage::ModelCatalog(refresh) => {
                let previous_generations: BTreeMap<HarnessKind, u64> = self
                    .model_catalog
                    .harnesses
                    .iter()
                    .filter_map(|(&kind, entry)| entry.generation.map(|g| (kind, g)))
                    .collect();
                let incoming_generations: BTreeMap<HarnessKind, u64> = refresh
                    .catalog
                    .harnesses
                    .iter()
                    .filter_map(|(&kind, entry)| entry.generation.map(|g| (kind, g)))
                    .collect();
                self.publish_catalog(
                    refresh.catalog.clone(),
                    refresh.fresh.clone(),
                    &refresh.discoveries,
                );
                let muse_accepted = refresh.muse.is_none() || self.muse_discovery() == refresh.muse;
                for outcome in &refresh.outcomes {
                    let provider = outcome.harness.real_kind();
                    if provider == HarnessKind::Muse && !muse_accepted {
                        continue;
                    }
                    let previous = previous_generations
                        .get(&provider)
                        .copied()
                        .unwrap_or_default();
                    let incoming = incoming_generations
                        .get(&provider)
                        .copied()
                        .unwrap_or_default();
                    if incoming < previous
                        || (matches!(
                            &outcome.status,
                            crate::harness_catalog::ModelDiscoveryStatus::Failure(_)
                        ) && incoming != previous)
                    {
                        continue;
                    }
                    let check = match &outcome.status {
                        crate::harness_catalog::ModelDiscoveryStatus::Success => {
                            CheckOutcome::Success
                        }
                        crate::harness_catalog::ModelDiscoveryStatus::Failure(detail) => {
                            CheckOutcome::failure(detail.as_str())
                        }
                    };
                    self.record_provider_check(provider, ProviderCheckKind::ModelDiscovery, check);
                }
                self.model_catalog_pending = false;
                self.model_catalog_warning = if refresh.warnings.is_empty() {
                    None
                } else {
                    Some(refresh.warnings.join("; "))
                };
                self.model_catalog_local_warning = if refresh.local_warnings.is_empty() {
                    None
                } else {
                    Some(refresh.local_warnings.join("; "))
                };
                if self.model_catalog_warning.is_none() {
                    self.status_message = Some("model catalog refreshed".to_owned());
                }
            }
            TuiRefreshMessage::ClaudeLimits(generation, result) => {
                self.claude_limits.finish(generation, result);
            }
            TuiRefreshMessage::MuseLimits(generation, result) => {
                self.muse_limits.finish(generation, result);
            }
            TuiRefreshMessage::MuseLimitsObserved {
                allowance,
                live_msp,
            } => {
                if self.owns_workspace() {
                    self.muse_limits.observe(allowance, live_msp);
                }
            }
            TuiRefreshMessage::CopilotLimits(generation, result) => {
                self.copilot_limits.finish(generation, result);
            }
            TuiRefreshMessage::OpenCodeLimits(generation, result) => {
                let at = OffsetDateTime::now_utc().unix_timestamp();
                let accepted = self.opencode_limits.accepts_notice(generation);
                if accepted
                    && let Ok(crate::opencode_limits::LimitsOutcome::Limits(snapshot)) = &result
                {
                    self.observe_workspace(snapshot.workspace_digest);
                    self.observe_quota(
                        HarnessKind::OpenCode,
                        at,
                        [
                            ("Go weekly", &snapshot.go.weekly),
                            ("Go monthly", &snapshot.go.monthly),
                        ]
                        .into_iter()
                        .filter_map(|(name, m)| {
                            let m = m.as_ref()?;
                            Some((
                                name.to_string(),
                                100.0 - m.used_percent,
                                m.resets_at_epoch_secs,
                            ))
                        }),
                    );
                }
                if accepted
                    && matches!(
                        result.as_ref().map_err(String::as_str),
                        Ok(crate::opencode_limits::LimitsOutcome::NoLimits)
                            | Err(crate::opencode_limits::AUTH_FAILURE)
                    )
                {
                    self.forget_quota(HarnessKind::OpenCode);
                }
                self.opencode_limits.finish(
                    generation,
                    result,
                    Instant::now(),
                    OffsetDateTime::now_utc().unix_timestamp(),
                );
            }
            TuiRefreshMessage::AntigravityLimits(result) => {
                let at = OffsetDateTime::now_utc().unix_timestamp();
                if let Ok(snapshot) = &result {
                    self.observe_quota(
                        HarnessKind::Antigravity,
                        at,
                        snapshot.quota.iter().filter_map(|(key, b)| {
                            let window = key.rsplit('-').next()?;
                            if b.disabled || !matches!(window, "weekly" | "monthly") {
                                return None;
                            }
                            Some((key.clone(), b.remaining_fraction? * 100.0, b.resets_at(at)))
                        }),
                    );
                }
                if let Err(error) = &result
                    && error.contains("sign-in")
                {
                    self.forget_quota(HarnessKind::Antigravity);
                }
                self.agy_limits.finish(result, at);
                self.sync_provider_readiness();
            }
            TuiRefreshMessage::BankedResetOutcome { message, applied } => {
                if applied {
                    self.forget_quota(HarnessKind::Codex);
                    self.reset_codex_estimates();
                }
                self.banked_reset_message = Some(message)
            }
            TuiRefreshMessage::HarnessLimits(generation, refresh) => {
                if generation != self.harness_limits_generation {
                    return;
                }
                self.harness_limits_pending = false;
                let Some(mut entries) = refresh.entries else {
                    self.fresh_limit_windows.clear();
                    return;
                };
                // A configured-role refresh may predate either source of Codex demand.
                let skipped_codex = entries.is_empty() && refresh.warning.is_none();
                self.limit_relevance.codex_read_due = self.limit_relevance.codex && skipped_codex;
                if let Some(overlay) = &mut self.harness_limits_overlay {
                    overlay.codex_read_due =
                        matches!(overlay.view, LimitsView::Codex | LimitsView::Overview)
                            && skipped_codex;
                }
                self.retain_failed_codex_sample(&mut entries);
                for entry in &entries {
                    if let HarnessLimitStatus::CodexUsage(details, at) = &entry.status
                        && let Some(w) = details.codex_weekly_window()
                    {
                        self.observe_codex_weekly(
                            *at,
                            100.0 - w.used_percent,
                            w.resets_at_epoch_secs,
                        );
                    }
                }
                self.harness_limits = entries;
                self.harness_limits_last_refresh = Some(Instant::now());
                self.harness_limits_warning = refresh.warning;
                self.observe_usage_limits(OffsetDateTime::now_utc());
            }
            TuiRefreshMessage::Project { request_id, result } => {
                self.handle_project_refresh_finished(request_id, *result);
            }
            TuiRefreshMessage::ProjectUnchanged { request_id } => {
                self.handle_project_refresh_unchanged(request_id);
            }
        }
    }

    pub(super) fn handle_backlog_message(
        &mut self,
        message: TuiBacklogMessage,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        match message {
            TuiBacklogMessage::StartCheckFinished {
                item_id,
                open_started_tab,
                still_in_backlog,
                result,
            } => {
                let was_pending = self.pending_backlog_starts.remove(&item_id);
                match result {
                    Ok(crate::connectors::BacklogCheckOutcome::Skipped { .. }) => {
                        if let Some(tx) = app_tx.cloned().or_else(|| self.runtime_tx.clone()) {
                            let _ = self.queue_backlog_item_local_only_by_id(
                                item_id,
                                open_started_tab,
                                &tx,
                            );
                        }
                    }
                    Ok(crate::connectors::BacklogCheckOutcome::Eligible(verified)) => {
                        let source_chip = sanitize_plain_text(&verified.source.source_chip());
                        if let Some(tx) = app_tx.cloned().or_else(|| self.runtime_tx.clone())
                            && let Some(task_id) = self.queue_backlog_item_local_only_by_id(
                                item_id,
                                open_started_tab,
                                &tx,
                            )
                        {
                            self.spawn_tracker_claim(task_id, source_chip, *verified, Some(&tx));
                        }
                    }
                    Ok(crate::connectors::BacklogCheckOutcome::Ineligible { reason, snapshot }) => {
                        if let Some(item) = self
                            .backlog_items
                            .iter_mut()
                            .find(|item| item.id == item_id)
                            && let Some(source) = item.source.as_mut()
                        {
                            source.remote_status = snapshot.remote_status;
                            source.remote_assignees = snapshot.remote_assignees;
                        }
                        if !still_in_backlog
                            || (!was_pending
                                && self.backlog_items.iter().all(|item| item.id != item_id))
                        {
                            return;
                        }
                        let detail = sanitize_plain_text(&reason);
                        self.open_or_surface_backlog_start_confirmation(
                            item_id,
                            open_started_tab,
                            format!(
                                "{detail}\n\nStart this task locally anyway? The remote tracker will not be updated."
                            ),
                            detail,
                        );
                    }
                    Err(error) => {
                        if !still_in_backlog
                            || (!was_pending
                                && self.backlog_items.iter().all(|item| item.id != item_id))
                        {
                            return;
                        }
                        let detail =
                            sanitize_plain_text(&crate::log_redaction::redact_secrets(&error));
                        self.open_or_surface_backlog_start_confirmation(
                            item_id,
                            open_started_tab,
                            format!(
                                "Could not verify remote backlog status: {detail}\n\nStart this task locally anyway? The remote tracker will not be updated."
                            ),
                            format!("Could not verify remote backlog status: {detail}"),
                        );
                    }
                }
            }
            TuiBacklogMessage::ClaimFinished {
                source_chip,
                result,
            } => match result {
                Ok(report) => {
                    self.request_workflow_refresh(true);
                    if report.warnings.is_empty() {
                        let detail = match (&report.status_set, &report.assigned_to) {
                            (Some(status), Some(assignee)) => format!(
                                "{}, {}",
                                sanitize_plain_text(status),
                                sanitize_plain_text(assignee)
                            ),
                            (Some(status), None) => sanitize_plain_text(status),
                            (None, Some(assignee)) => sanitize_plain_text(assignee),
                            (None, None) => String::new(),
                        };
                        self.status_message = Some(if detail.is_empty() {
                            format!("claimed {source_chip}")
                        } else {
                            format!("claimed {source_chip} ({detail})")
                        });
                    } else {
                        let joined = report
                            .warnings
                            .iter()
                            .map(|warning| {
                                sanitize_plain_text(&crate::log_redaction::redact_secrets(warning))
                            })
                            .collect::<Vec<_>>()
                            .join("; ");
                        self.dismissed_warnings.remove(&WarningSource::TrackerClaim);
                        self.status_message = None;
                        self.tracker_claim_warning =
                            Some(format!("Tracker claim warning ({source_chip}): {joined}"));
                    }
                }
                Err(error) => {
                    let detail = sanitize_plain_text(&crate::log_redaction::redact_secrets(&error));
                    self.dismissed_warnings.remove(&WarningSource::TrackerClaim);
                    self.status_message = None;
                    self.tracker_claim_warning =
                        Some(format!("Tracker claim failed ({source_chip}): {detail}"));
                }
            },
            TuiBacklogMessage::LocalIssueCreateFinished { task_id, result } => {
                self.pending_tracker_creations.remove(&task_id);
                let deferred_start = self.deferred_backlog_starts.remove(&task_id);
                if deferred_start.is_some() {
                    self.pending_backlog_starts.remove(&task_id);
                }
                match result.map(|outcome| *outcome) {
                    Ok(crate::connectors::LocalTrackerCreateOutcome::Skipped) => {
                        if let Some(open_started_tab) = deferred_start
                            && let Some(tx) = app_tx.cloned().or_else(|| self.runtime_tx.clone())
                        {
                            let _ = self.queue_backlog_item_local_only_by_id_with_auto_create(
                                task_id,
                                open_started_tab,
                                false,
                                &tx,
                            );
                        }
                    }
                    Ok(
                        ref
                        outcome @ (crate::connectors::LocalTrackerCreateOutcome::AlreadyLinked {
                            ref source,
                            ..
                        }
                        | crate::connectors::LocalTrackerCreateOutcome::Created {
                            ref source,
                            ..
                        }),
                    ) => {
                        self.request_workflow_refresh(true);
                        let chip = sanitize_plain_text(&source.source_chip());
                        if let Some(item) = self
                            .backlog_items
                            .iter_mut()
                            .find(|item| item.id == task_id)
                        {
                            item.source = Some(source.clone());
                            crate::connectors::merge_labels_case_insensitively(
                                &mut item.labels,
                                &source.labels,
                            );
                        }
                        let all_warnings = outcome.redacted_warnings();
                        if !all_warnings.is_empty() {
                            let joined = all_warnings
                                .iter()
                                .map(|warning| sanitize_plain_text(warning))
                                .collect::<Vec<_>>()
                                .join("; ");
                            self.dismissed_warnings
                                .remove(&WarningSource::TrackerCreate);
                            self.tracker_create_warning =
                                Some(format!("Tracker issue warning ({chip}): {joined}"));
                        }
                        if let Some(open_started_tab) = deferred_start
                            && let Some(tx) = app_tx.cloned().or_else(|| self.runtime_tx.clone())
                        {
                            match outcome {
                                crate::connectors::LocalTrackerCreateOutcome::Created {
                                    claim,
                                    ..
                                } => {
                                    if let Some(queued_task_id) = self
                                        .queue_backlog_item_local_only_by_id_with_auto_create(
                                            task_id,
                                            open_started_tab,
                                            false,
                                            &tx,
                                        )
                                        && claim.is_none()
                                        && self
                                            .connector_config_projection
                                            .snapshot()
                                            .config
                                            .trackers
                                            .get(&source.connector_state_id())
                                            .is_some_and(|tracker| {
                                                tracker.enabled && tracker.claim_on_start
                                            })
                                    {
                                        self.spawn_newly_created_tracker_claim(
                                            queued_task_id,
                                            chip,
                                            Some(&tx),
                                        );
                                    }
                                }
                                crate::connectors::LocalTrackerCreateOutcome::AlreadyLinked {
                                    ..
                                } => {
                                    self.queue_backlog_item_by_id_with_open(
                                        task_id,
                                        open_started_tab,
                                        &tx,
                                    );
                                }
                                crate::connectors::LocalTrackerCreateOutcome::Skipped => {}
                            }
                        }
                    }
                    Err(error) => {
                        let detail =
                            sanitize_plain_text(&crate::log_redaction::redact_secrets(&error));
                        self.dismissed_warnings
                            .remove(&WarningSource::TrackerCreate);
                        self.tracker_create_warning =
                            Some(format!("Tracker issue create failed: {detail}"));
                        if let Some(open_started_tab) = deferred_start
                            && let Some(tx) = app_tx.cloned().or_else(|| self.runtime_tx.clone())
                        {
                            let _ = self.queue_backlog_item_local_only_by_id_with_auto_create(
                                task_id,
                                open_started_tab,
                                false,
                                &tx,
                            );
                        }
                    }
                }
            }
            TuiBacklogMessage::PlanSyncFinished {
                task_id,
                source_chip,
                warnings,
            } => {
                self.request_workflow_refresh(true);
                if !warnings.is_empty() {
                    let joined = warnings
                        .iter()
                        .map(|warning| {
                            sanitize_plain_text(&crate::log_redaction::redact_secrets(warning))
                        })
                        .filter(|warning| !warning.is_empty())
                        .collect::<Vec<_>>()
                        .join("; ");
                    if !joined.is_empty() {
                        self.dismissed_warnings
                            .remove(&WarningSource::TrackerPlanSync);
                        self.tracker_plan_sync_warning = Some(
                            match source_chip
                                .as_deref()
                                .map(sanitize_plain_text)
                                .filter(|chip| !chip.is_empty())
                            {
                                Some(chip) => {
                                    format!("Tracker plan sync warning ({chip}): {joined}")
                                }
                                None => format!("Tracker plan sync warning ({task_id}): {joined}"),
                            },
                        );
                    }
                }
            }
            TuiBacklogMessage::GitHubSync { manual, result } => {
                self.github_sync_pending = false;
                if manual {
                    self.dismissed_warnings.remove(&WarningSource::TrackerSync);
                    self.record_manual_tracker_sync_reset(Instant::now());
                }
                match result {
                    Ok(report) => {
                        let totals = report.totals();
                        let enabled_count =
                            report.reports.iter().filter(|entry| entry.enabled).count();
                        let succeeded = enabled_count.saturating_sub(totals.failed);
                        let all_enabled_failed =
                            enabled_count > 0 && totals.failed >= enabled_count;
                        let total_failure = report.status == "failed" || all_enabled_failed;
                        if !total_failure {
                            self.enqueue_connector_auto_started_tasks(&report.auto_started_tasks());
                        }
                        self.request_workflow_refresh(true);
                        if !self.terminal_focused
                            && let Some(tx) = self.runtime_tx.clone()
                        {
                            self.start_project_refresh_worker_if_needed(&tx, Instant::now());
                        }
                        let summary = format!(
                            "{} imported, {} updated, {} auto-started",
                            totals.imported, totals.updated, totals.auto_started
                        );
                        if total_failure {
                            let detail = tracker_sync_failure_detail(&report);
                            self.set_tracker_sync_failure(
                                manual,
                                format!("tracker sync failed: {detail}"),
                            );
                        } else if totals.failed > 0 {
                            let detail = tracker_sync_failure_detail(&report);
                            self.set_tracker_sync_failure(
                                manual,
                                format!(
                                    "tracker sync: {succeeded} ok ({summary}), {} failed: {detail}",
                                    totals.failed
                                ),
                            );
                        } else if let Some(warnings) = join_normalized_messages(&report.warnings) {
                            let detail =
                                format!("tracker sync ({summary}) with warnings: {warnings}");
                            self.github_sync_warning = Some(detail.clone());
                            self.github_sync_feedback = Some(TrackerSyncFeedback::Warning(detail));
                            self.clear_stale_tracker_sync_error();
                            self.clear_stale_tracker_sync_status(manual);
                        } else {
                            self.github_sync_warning = None;
                            self.clear_stale_tracker_sync_error();
                            self.github_sync_feedback =
                                Some(TrackerSyncFeedback::Success(summary.clone()));
                            let status = format!("tracker sync: {summary}");
                            self.status_message = Some(status.clone());
                            self.last_tracker_sync_status = Some(status);
                        }
                    }
                    Err(error) => {
                        let detail = normalize_sync_message(&error);
                        let detail = if detail.is_empty() {
                            "unknown error"
                        } else {
                            detail.as_str()
                        };
                        self.set_tracker_sync_failure(
                            manual,
                            format!("tracker sync failed: {detail}"),
                        );
                    }
                }
            }
            TuiBacklogMessage::TrackerLabelSync { edit_epoch, result } => {
                self.tracker_label_sync_pending = false;
                match result {
                    Ok(crate::connectors::LabelSyncOutcome::Synced {
                        labels, changed, ..
                    }) => {
                        self.tracker_label_sync_warning = None;
                        self.dismissed_warnings
                            .remove(&WarningSource::TrackerLabelSync);
                        if self.label_definitions_edit_epoch == edit_epoch {
                            self.label_definitions = labels
                                .into_iter()
                                .map(configured_label_from_validated)
                                .collect();
                            self.dashboard_frame_cache.clear();
                            self.sync_limit_relevance();
                            if changed {
                                self.config_checked_at = None;
                                if self
                                    .project_refresh_pending
                                    .as_ref()
                                    .is_some_and(|pending| pending.force)
                                {
                                    self.invalidate_pending_project_refresh();
                                }
                            }
                        }
                    }
                    Ok(
                        crate::connectors::LabelSyncOutcome::SkippedNoDefaultTracker
                        | crate::connectors::LabelSyncOutcome::SkippedEmptyRemote
                        | crate::connectors::LabelSyncOutcome::SkippedConcurrentEdit,
                    ) => {
                        self.tracker_label_sync_warning = None;
                        self.dismissed_warnings
                            .remove(&WarningSource::TrackerLabelSync);
                    }
                    Err(error) => {
                        let detail =
                            sanitize_plain_text(&crate::log_redaction::redact_secrets(&error));
                        self.tracker_label_sync_warning =
                            Some(format!("Tracker label sync failed: {detail}"));
                        self.dismissed_warnings
                            .remove(&WarningSource::TrackerLabelSync);
                    }
                }
            }
        }
    }

    fn open_or_surface_backlog_start_confirmation(
        &mut self,
        item_id: Uuid,
        open_started_tab: Option<u64>,
        prompt: String,
        fallback_error: String,
    ) {
        if self.confirmation.is_some() {
            self.error_message = Some(fallback_error);
            self.error_message_deadline = None;
            return;
        }
        self.confirmation_scroll = 0;
        self.confirmation_rows = ReadingRows::default();
        self.confirmation = Some((
            prompt,
            ConfirmAction::StartTrackerBacklogAnyway {
                item_id,
                open_started_tab,
            },
        ));
    }

    fn set_tracker_sync_failure(&mut self, manual: bool, message: String) {
        self.github_sync_warning = Some(message.clone());
        self.github_sync_feedback = Some(TrackerSyncFeedback::Failed(message.clone()));
        self.error_message = Some(message.clone());
        self.error_message_deadline = None;
        self.last_tracker_sync_error = Some(message);
        self.clear_stale_tracker_sync_status(manual);
    }

    fn clear_stale_tracker_sync_error(&mut self) {
        if self.last_tracker_sync_error.is_some() {
            if self.error_message == self.last_tracker_sync_error {
                self.error_message = None;
                self.error_message_deadline = None;
            }
            self.last_tracker_sync_error = None;
        }
    }

    fn clear_stale_tracker_sync_status(&mut self, manual: bool) {
        if manual
            || (self.last_tracker_sync_status.is_some()
                && self.status_message == self.last_tracker_sync_status)
        {
            self.status_message = None;
        }
        self.last_tracker_sync_status = None;
    }

    fn handle_onboarding_message(&mut self, message: TuiOnboardingMessage) {
        match message {
            TuiOnboardingMessage::GitChecked { request_id, status } => {
                self.finish_onboarding_git_check(request_id, status)
            }
            TuiOnboardingMessage::GitHubChecked { request_id, report } => {
                self.finish_onboarding_github_check(request_id, report)
            }
            TuiOnboardingMessage::LocalDetected { request_id, result } => {
                self.handle_onboarding_local_detection(request_id, result);
            }
            TuiOnboardingMessage::DetectionBlocked { request_id, error } => {
                self.handle_onboarding_detection_blocked(request_id, error);
            }
            TuiOnboardingMessage::DetectionFinished { request_id, result } => {
                self.handle_onboarding_detection_finished(request_id, result);
            }
            TuiOnboardingMessage::TestRunProgress {
                request_id,
                progress,
            } => {
                self.handle_onboarding_test_run_progress(request_id, progress);
            }
            TuiOnboardingMessage::TestRunFinished {
                request_id,
                outcome,
            } => {
                self.handle_onboarding_test_run_finished(request_id, outcome);
            }
        }
    }

    fn drain_process_output_buffer_for_tab(&mut self, tab_id: u64) {
        let drain_result = self
            .tab_mut_by_id(tab_id)
            .and_then(|tab| match &mut tab.kind {
                MainTabKind::Process(term) => Some(drain_pty_output_buffer(
                    &term.output_buffer,
                    &mut term.parser,
                    term.writer.as_ref(),
                    term.scrollback,
                )),
                _ => None,
            });
        if let Some(Err(error)) = drain_result {
            self.error_message = Some(error);
        }
    }

    fn enqueue_queue_reworked_tasks(&mut self, task_ids: &[Uuid]) -> usize {
        if !self.ensure_workspace_owner("enqueue reworked queue tasks") {
            return 0;
        }
        let mut queued = 0;
        for task_id in task_ids {
            match self.enqueue_queue_reworked_run(*task_id) {
                Ok(true) => queued += 1,
                Ok(false) => {}
                Err(error) => {
                    self.error_message = Some(format!("{error:#}"));
                }
            }
        }
        queued
    }

    fn enqueue_queue_reworked_run(&mut self, task_id: Uuid) -> Result<bool> {
        if self
            .active_tasks
            .values()
            .any(|active| active.task_id == Some(task_id))
        {
            return Ok(false);
        }
        let store = ArtifactStore::find_from(&self.state_dir, task_id)?;
        let metadata = store.read_metadata()?;
        if metadata.status != TaskStatus::Queued {
            bail!("reworked task {task_id} is not queued");
        }
        let workflow_id = metadata.workflow_id.clone();
        let prompt = metadata
            .input
            .as_ref()
            .map(|input| input.user_prompt.clone());
        let outcome = TaskOutcome::from_store(&store, &metadata);
        let manifest = if tui_launch_manifest_path(store.root()).is_file() {
            read_tui_launch_manifest(store.root())?
        } else {
            TuiLaunchManifest::resume_workflow(self.workflow_options_for_metadata(&metadata))
        };
        self.enqueue_prepared_task_pending(
            outcome,
            workflow_id,
            prompt,
            None,
            false,
            true,
            &manifest,
        )?;
        Ok(true)
    }

    pub(in crate::tui) fn enqueue_connector_auto_started_tasks(
        &mut self,
        tasks: &[crate::connectors::ConnectorAutoStartedTask],
    ) -> usize {
        if !self.ensure_workspace_owner("enqueue auto-started tasks") {
            return 0;
        }
        let mut queued = 0;
        for task in tasks {
            match self.enqueue_auto_started_run(task.task_id, "tracker") {
                Ok(true) => queued += 1,
                Ok(false) => {}
                Err(error) => {
                    self.error_message = Some(format!("{error:#}"));
                }
            }
        }
        if queued > 0 {
            self.refresh_tasks();
        }
        queued
    }

    fn enqueue_auto_started_run(&mut self, task_id: Uuid, label: &str) -> Result<bool> {
        if self
            .active_tasks
            .values()
            .any(|active| active.task_id == Some(task_id))
        {
            return Ok(false);
        }
        let store = ArtifactStore::find_from(&self.state_dir, task_id)?;
        let metadata = store.read_metadata()?;
        if !matches!(
            metadata.status,
            TaskStatus::Queued | TaskStatus::WaitingForDependencies
        ) {
            return Ok(false);
        }
        let workflow_id = metadata.workflow_id.clone();
        let input = metadata
            .input
            .clone()
            .ok_or_else(|| anyhow!("{label} auto-started task {task_id} has no input"))?;
        let prompt = input.user_prompt.clone();
        let mut options = self
            .workflow_options_for_metadata(&metadata)
            .with_depends_on(metadata.depends_on.clone())
            .with_labels(metadata.labels.clone())
            .with_serial(metadata.serial);
        if let Some(source) = metadata.tracker_source() {
            options = options.with_tracker_source(source);
        }
        if let Some(source) = metadata.github_source.clone() {
            options = options.with_github_source(source);
        }
        if let Some(source) = metadata.automation_source.clone() {
            options = options.with_automation_source(source);
        }
        let outcome = TaskOutcome::from_store(&store, &metadata);
        let manifest =
            TuiLaunchManifest::start_workflow(workflow_id.clone(), input, metadata.jobs, options);
        self.enqueue_prepared_task_pending(
            outcome,
            workflow_id,
            Some(prompt),
            None,
            false,
            true,
            &manifest,
        )?;
        Ok(true)
    }

    pub(super) fn replace_active_task_tab(&mut self, task_key: TaskKey, task_id: Uuid) {
        self.save_live_transcript_view(task_key);
        let Some(active) = self.active_tasks.get_mut(&task_key) else {
            return;
        };
        active.semantic_transcript.detach_history();
        for tab in &mut self.tabs {
            if let MainTabKind::ActiveTask(view) = &tab.kind
                && view.task_key == Some(task_key)
            {
                tab.kind = MainTabKind::Task(TaskTab {
                    task_id,
                    output: view.output.clone(),
                });
            }
        }
    }

    fn set_process_tab_status(&mut self, index: usize, status: PtyStatus) {
        let terminal = !status.is_running();
        if let Some(MainTabKind::Process(tab)) = self.tabs.get_mut(index).map(|tab| &mut tab.kind) {
            if terminal {
                tab.drain_state.pending_success = None;
            }
            tab.status = status;
            clear_process_handles(tab);
        }
        self.sync_context_from_active_tab();
    }
}
