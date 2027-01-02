pub(in crate::tui::tasks) use core::task_delivery_delivered_status_label;
#[allow(unused_imports)] // Re-exported for Wave 2 data producers and pure status tests.
pub(in crate::tui) use core::{
    SubtaskDetailRow, TaskStatusTone, TaskStatusViewModel, completion_status_tone,
    format_execution_cost_details, resolve_subtask_detail_rows,
    resolve_task_delivery_queue_presentation, resolve_task_has_completion_status,
    resolve_task_status_label, resolve_task_status_tone, resolve_task_status_view_model,
};
pub(in crate::tui) use core::{
    TaskDeliveryQueuePresentation, format_time, short_task_id, task_delivery_queue_item_matches,
    task_delivery_queue_status_is_outstanding, task_has_retry_warning, task_status_label,
};
pub(super) use tui_adapter::execution_cost_details;
pub(in crate::tui) use tui_adapter::{completion_tone, subtask_detail_lines};

mod core {
    use time::OffsetDateTime;
    use uuid::Uuid;

    use crate::artifacts::{StepStatus, StepUsageMetrics, TaskStatus};
    use crate::queue::{QueueItem, QueueItemStatus};
    use crate::task_delivery::{
        DeliveryChannel, TaskDeliveryState, classify_task_delivery_for_parts,
        task_delivery_status_ready,
    };
    use crate::tui::state::RecentTask;
    use crate::tui::task_cost::AttemptUsage;

    use super::super::{delivery_queue_item_matches, delivery_queue_status_is_outstanding};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(in crate::tui) enum TaskStatusTone {
        #[allow(dead_code)]
        // Reserved for neutral/muted semantic statuses in Wave 2 data producers.
        Muted,
        Accent,
        Success,
        Warning,
        Error,
    }

    pub(in crate::tui) fn short_task_id(id: Uuid) -> String {
        id.to_string().chars().take(8).collect()
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(in crate::tui) struct SubtaskDetailRow {
        #[allow(dead_code)] // Exposed for Wave 2 data producers and subtask navigation.
        pub(in crate::tui) task_id: Uuid,
        pub(in crate::tui) short_id: String,
        pub(in crate::tui) index: usize,
        pub(in crate::tui) status: &'static str,
        pub(in crate::tui) title: String,
        pub(in crate::tui) selected: bool,
    }

    impl SubtaskDetailRow {
        pub(in crate::tui) fn format_line(&self) -> String {
            format!(
                "{}{}. {}  {}  {}",
                if self.selected { "> " } else { "" },
                self.index,
                self.status,
                self.title,
                self.short_id,
            )
        }
    }

    pub(in crate::tui) fn resolve_subtask_detail_rows(
        run: &RecentTask,
        recent_tasks: &[RecentTask],
        selected_plan_child: Option<(Uuid, usize)>,
    ) -> Option<Vec<SubtaskDetailRow>> {
        let subtasks = run.metadata.subtasks.as_ref()?;
        Some(
            subtasks
                .children
                .iter()
                .map(|child| {
                    let (status, title) = recent_tasks
                        .iter()
                        .find(|candidate| candidate.metadata.id == child.task_id)
                        .map_or_else(
                            || ("missing", child.title.clone()),
                            |child_run| {
                                (
                                    task_status_label(child_run.metadata.status),
                                    child_run
                                        .metadata
                                        .parent_subtask
                                        .as_ref()
                                        .map(|parent| parent.title.clone())
                                        .unwrap_or_else(|| child.title.clone()),
                                )
                            },
                        );
                    SubtaskDetailRow {
                        task_id: child.task_id,
                        short_id: short_task_id(child.task_id),
                        index: child.index,
                        status,
                        title,
                        selected: selected_plan_child
                            == Some((run.metadata.id, child.index.saturating_sub(1))),
                    }
                })
                .collect(),
        )
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(in crate::tui) enum TaskDeliveryQueuePresentation {
        GitQueued,
        Applying,
        QueueBlocked,
    }

    pub(in crate::tui) fn task_delivery_queue_item_matches(
        item: &QueueItem,
        task_id: Uuid,
    ) -> bool {
        delivery_queue_item_matches(item, task_id)
    }

    pub(in crate::tui) fn task_delivery_queue_status_is_outstanding(
        status: QueueItemStatus,
    ) -> bool {
        delivery_queue_status_is_outstanding(status)
    }

    pub(in crate::tui::tasks) fn task_delivery_delivered_status_label(
        run: &RecentTask,
    ) -> Option<&'static str> {
        match DeliveryChannel::from_metadata(&run.metadata)? {
            DeliveryChannel::DirectCommit => Some("committed"),
            DeliveryChannel::PullRequest => Some("pr-created"),
            DeliveryChannel::TaskBranch => Some("task-branch"),
        }
    }

    impl TaskDeliveryQueuePresentation {
        pub(in crate::tui::tasks) fn from_status(status: QueueItemStatus) -> Option<Self> {
            match status {
                QueueItemStatus::Pending => Some(Self::GitQueued),
                QueueItemStatus::Running => Some(Self::Applying),
                QueueItemStatus::Failed
                | QueueItemStatus::Blocked
                | QueueItemStatus::Conflict
                | QueueItemStatus::ConfirmationRequired
                | QueueItemStatus::WaitingForUser
                | QueueItemStatus::Interrupted => Some(Self::QueueBlocked),
                QueueItemStatus::Succeeded
                | QueueItemStatus::Reworked
                | QueueItemStatus::Cancelled => None,
            }
        }

        pub(in crate::tui) fn label(self) -> &'static str {
            match self {
                Self::GitQueued => "git-queued",
                Self::Applying => "applying",
                Self::QueueBlocked => "queue-blocked",
            }
        }

        pub(in crate::tui) fn status_tone(self, run: Option<&RecentTask>) -> TaskStatusTone {
            match self {
                Self::GitQueued => completion_status_tone(run),
                Self::Applying => TaskStatusTone::Accent,
                Self::QueueBlocked => TaskStatusTone::Error,
            }
        }
    }

    pub(in crate::tui) fn task_has_retry_warning(run: &RecentTask) -> bool {
        run.metadata
            .steps
            .iter()
            .any(|step| step.status == StepStatus::Completed && step.attempts > 1)
    }

    pub(in crate::tui) fn completion_status_tone(run: Option<&RecentTask>) -> TaskStatusTone {
        if run.is_some_and(task_has_retry_warning) {
            TaskStatusTone::Warning
        } else {
            TaskStatusTone::Success
        }
    }

    struct TaskStatusPresentation {
        label: &'static str,
        tone: TaskStatusTone,
    }

    fn task_status_presentation(status: TaskStatus) -> TaskStatusPresentation {
        match status {
            TaskStatus::Backlog => TaskStatusPresentation {
                label: "backlog",
                tone: TaskStatusTone::Warning,
            },
            TaskStatus::Queued => TaskStatusPresentation {
                label: "queued",
                tone: TaskStatusTone::Success,
            },
            TaskStatus::Running => TaskStatusPresentation {
                label: "running",
                tone: TaskStatusTone::Accent,
            },
            TaskStatus::WaitingForUser => TaskStatusPresentation {
                label: "waiting-for-user",
                tone: TaskStatusTone::Warning,
            },
            TaskStatus::WaitingForDependencies => TaskStatusPresentation {
                label: "waiting-for-dependencies",
                tone: TaskStatusTone::Warning,
            },
            TaskStatus::Blocked => TaskStatusPresentation {
                label: "blocked",
                tone: TaskStatusTone::Error,
            },
            TaskStatus::Stopped => TaskStatusPresentation {
                label: "stopped",
                tone: TaskStatusTone::Error,
            },
            TaskStatus::Failed => TaskStatusPresentation {
                label: "failed",
                tone: TaskStatusTone::Error,
            },
            TaskStatus::CompletedPendingDelivery => TaskStatusPresentation {
                label: "delivery-pending",
                tone: TaskStatusTone::Warning,
            },
            TaskStatus::Completed => TaskStatusPresentation {
                label: "completed",
                tone: TaskStatusTone::Success,
            },
        }
    }

    pub(in crate::tui) fn task_status_label(status: TaskStatus) -> &'static str {
        task_status_presentation(status).label
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    #[allow(dead_code)] // Fields are consumed by Wave 2 data producers and pure status tests.
    pub(in crate::tui) struct TaskStatusViewModel {
        pub(in crate::tui) status: TaskStatus,
        pub(in crate::tui) label: &'static str,
        pub(in crate::tui) tone: TaskStatusTone,
        pub(in crate::tui) delivery_state: TaskDeliveryState,
        pub(in crate::tui) queue_presentation: Option<TaskDeliveryQueuePresentation>,
        pub(in crate::tui) delivered_label: Option<&'static str>,
        pub(in crate::tui) has_completion_status: bool,
        pub(in crate::tui) has_retry_warning: bool,
        pub(in crate::tui) commit_ready: bool,
    }

    fn queue_presentation_from_delivery_state(
        state: &TaskDeliveryState,
    ) -> Option<TaskDeliveryQueuePresentation> {
        match *state {
            TaskDeliveryState::InFlight { status, .. }
            | TaskDeliveryState::Blocked { status, .. } => {
                TaskDeliveryQueuePresentation::from_status(status)
            }
            TaskDeliveryState::Delivered { .. }
            | TaskDeliveryState::Ready
            | TaskDeliveryState::NotRequired
            | TaskDeliveryState::Problem(_) => None,
        }
    }

    #[allow(dead_code)] // Consumed by Wave 2 data producers and pure status tests.
    pub(in crate::tui) fn resolve_task_delivery_queue_presentation(
        run: &RecentTask,
        final_patch_ready: bool,
        queue_items: &[QueueItem],
    ) -> Option<TaskDeliveryQueuePresentation> {
        let delivery_state =
            classify_task_delivery_for_parts(&run.metadata, final_patch_ready, queue_items);
        queue_presentation_from_delivery_state(&delivery_state)
    }

    pub(in crate::tui) fn resolve_task_has_completion_status(
        run: &RecentTask,
        final_patch_ready: bool,
    ) -> bool {
        run.metadata.status == TaskStatus::Completed
            || (task_delivery_status_ready(run.metadata.status) && final_patch_ready)
            || task_delivery_delivered_status_label(run).is_some()
    }

    pub(in crate::tui) fn resolve_task_status_view_model(
        run: &RecentTask,
        final_patch_ready: bool,
        queue_items: &[QueueItem],
    ) -> TaskStatusViewModel {
        let status = run.metadata.status;
        let delivery_state =
            classify_task_delivery_for_parts(&run.metadata, final_patch_ready, queue_items);
        let queue_presentation = queue_presentation_from_delivery_state(&delivery_state);
        let delivered_label = task_delivery_delivered_status_label(run);
        let has_retry_warning = task_has_retry_warning(run);
        let has_completion_status = resolve_task_has_completion_status(run, final_patch_ready);
        let commit_ready = status != TaskStatus::Blocked
            && delivered_label.is_none()
            && queue_presentation.is_none()
            && task_delivery_status_ready(status)
            && final_patch_ready;

        let label = if status == TaskStatus::Blocked {
            "blocked"
        } else if let Some(delivered) = delivered_label {
            delivered
        } else if let Some(presentation) = queue_presentation {
            presentation.label()
        } else if commit_ready {
            "commit-ready"
        } else {
            task_status_label(status)
        };

        let tone = if status == TaskStatus::Blocked {
            TaskStatusTone::Error
        } else if let Some(presentation) = queue_presentation {
            presentation.status_tone(Some(run))
        } else if has_completion_status {
            completion_status_tone(Some(run))
        } else if status == TaskStatus::Running
            && run.metadata.steps.iter().any(|step| step.attempts > 1)
        {
            TaskStatusTone::Warning
        } else {
            task_status_presentation(status).tone
        };

        TaskStatusViewModel {
            status,
            label,
            tone,
            delivery_state,
            queue_presentation,
            delivered_label,
            has_completion_status,
            has_retry_warning,
            commit_ready,
        }
    }

    #[allow(dead_code)] // Consumed by Wave 2 data producers and pure status tests.
    pub(in crate::tui) fn resolve_task_status_label(
        run: &RecentTask,
        final_patch_ready: bool,
        queue_items: &[QueueItem],
    ) -> &'static str {
        resolve_task_status_view_model(run, final_patch_ready, queue_items).label
    }

    #[allow(dead_code)] // Consumed by Wave 2 data producers and pure status tests.
    pub(in crate::tui) fn resolve_task_status_tone(
        run: &RecentTask,
        final_patch_ready: bool,
        queue_items: &[QueueItem],
    ) -> TaskStatusTone {
        resolve_task_status_view_model(run, final_patch_ready, queue_items).tone
    }

    pub(in crate::tui) fn format_time(time: OffsetDateTime) -> String {
        const FORMAT: &[time::format_description::FormatItem<'static>] =
            time::macros::format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]");
        time.to_offset(time::UtcOffset::UTC)
            .format(FORMAT)
            .unwrap_or_else(|_| time.unix_timestamp().to_string())
    }

    pub(in crate::tui) fn format_execution_cost_details(
        usage: &AttemptUsage,
        ask_elapsed: Option<&str>,
    ) -> String {
        let mut details = attempt_cost_details(usage);
        if let Some(elapsed) = ask_elapsed {
            details.push_str(&format!("\nActive time: {elapsed}"));
        }
        details
    }

    pub(super) fn attempt_cost_details(usage: &AttemptUsage) -> String {
        let mut lines = vec![format!("Attempt cost: {}", usage.cost_text())];
        if !usage.unavailable {
            let cost = &usage.cost;
            let reasons: Vec<_> = cost
                .incomplete_reasons
                .iter()
                .filter(|reason| {
                    !matches!(
                        reason.as_str(),
                        "google_api_equivalent"
                            | "anthropic_api_equivalent"
                            | "requested_model_assumed"
                    )
                })
                .cloned()
                .collect();
            if !reasons.is_empty() {
                lines.push(format!("cost estimate incomplete: {}", reasons.join(", ")));
            }
            if !cost.unpriced_usage.is_empty() {
                lines.push(format!(
                    "unpriced usage: {}",
                    usage_summary_label(cost.unpriced_usage)
                ));
            }
        }
        lines.push(format!(
            "Tokens in: {}  Tokens out: {}  Cached: {}",
            usage.tokens_in_exact(),
            usage.tokens_out_exact(),
            usage.cached_exact()
        ));
        lines.join("\n")
    }

    fn usage_summary_label(usage: StepUsageMetrics) -> String {
        if usage.is_empty() {
            return "none recorded".to_owned();
        }
        let mut parts = Vec::new();
        if usage.tool_calls > 0 {
            parts.push(format!("tools {}", usage.tool_calls));
        }
        if usage.context_window_compactions > 0 {
            parts.push(format!("compactions {}", usage.context_window_compactions));
        }
        if usage.tokens_read > 0
            || usage.tokens_written > 0
            || usage.tokens_cached > 0
            || usage.tokens_cache_written > 0
        {
            parts.push(format!(
                "tokens read/written/cached/cache-write {}/{}/{}/{}",
                usage.tokens_read,
                usage.tokens_written,
                usage.tokens_cached,
                usage.tokens_cache_written
            ));
        }
        parts.join(", ")
    }
}

mod tui_adapter {
    use ratatui::style::Color;
    use ratatui::text::Line;
    use time::OffsetDateTime;

    use crate::artifacts::StepExecutionRecord;
    use crate::tui::app::TuiApp;
    use crate::tui::config::{FooterTone, ThemePalette};
    use crate::tui::dashboard::ask_elapsed_text;
    use crate::tui::state::RecentTask;

    use super::core::{
        TaskDeliveryQueuePresentation, TaskStatusTone, TaskStatusViewModel, completion_status_tone,
        format_execution_cost_details, resolve_subtask_detail_rows,
        resolve_task_has_completion_status, resolve_task_status_view_model,
    };

    impl From<TaskStatusTone> for FooterTone {
        fn from(tone: TaskStatusTone) -> Self {
            match tone {
                TaskStatusTone::Muted => Self::Muted,
                TaskStatusTone::Accent => Self::Accent,
                TaskStatusTone::Success => Self::Success,
                TaskStatusTone::Warning => Self::Warning,
                TaskStatusTone::Error => Self::Error,
            }
        }
    }

    impl TaskStatusTone {
        pub(in crate::tui) fn to_footer_tone(self) -> FooterTone {
            self.into()
        }

        #[allow(dead_code)] // Consumed by Wave 2 callers and adapter parity tests.
        pub(in crate::tui) fn to_color(self, palette: ThemePalette) -> Color {
            palette.tone_color(self.to_footer_tone())
        }
    }

    impl TaskStatusViewModel {
        #[allow(dead_code)] // Consumed by Wave 2 callers and adapter parity tests.
        pub(in crate::tui) fn footer_tone(&self) -> FooterTone {
            self.tone.to_footer_tone()
        }

        #[allow(dead_code)] // Consumed by Wave 2 callers and adapter parity tests.
        pub(in crate::tui) fn color(&self, palette: ThemePalette) -> Color {
            self.tone.to_color(palette)
        }
    }

    impl TaskDeliveryQueuePresentation {
        pub(in crate::tui) fn tone(self, run: Option<&RecentTask>) -> FooterTone {
            self.status_tone(run).to_footer_tone()
        }
    }

    pub(in crate::tui) fn completion_tone(run: Option<&RecentTask>) -> FooterTone {
        completion_status_tone(run).to_footer_tone()
    }

    impl TuiApp {
        pub(in crate::tui) fn task_status_view_model(
            &self,
            run: &RecentTask,
        ) -> TaskStatusViewModel {
            resolve_task_status_view_model(run, self.task_final_patch_ready(run), &self.queue_items)
        }

        pub(in crate::tui) fn task_has_completion_status(&self, run: &RecentTask) -> bool {
            resolve_task_has_completion_status(run, self.task_final_patch_ready(run))
        }

        pub(in crate::tui) fn task_status_tone_for_task(&self, run: &RecentTask) -> FooterTone {
            self.task_status_view_model(run).tone.to_footer_tone()
        }
    }

    pub(in crate::tui) fn subtask_detail_lines(
        app: &TuiApp,
        run: &RecentTask,
    ) -> Option<Vec<Line<'static>>> {
        let rows = resolve_subtask_detail_rows(run, &app.recent_tasks, app.selected_plan_child)?;
        if rows.is_empty() {
            return Some(vec![Line::from("none")]);
        }
        Some(
            rows.iter()
                .map(|row| Line::from(row.format_line()))
                .collect(),
        )
    }

    pub(in crate::tui::tasks) fn execution_cost_details(
        app: &TuiApp,
        run: &RecentTask,
        execution: &StepExecutionRecord,
    ) -> Option<String> {
        let usages = app.execution_usage_map(run.metadata.id);
        let usage = usages.get(&execution.sequence).cloned().unwrap_or_default();
        let ask_elapsed = app
            .ask_for_task(run.metadata.id)
            .map(|_| ask_elapsed_text(app, run, OffsetDateTime::now_utc()));
        Some(format_execution_cost_details(
            &usage,
            ask_elapsed.as_deref(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use camino::Utf8PathBuf;
    use time::OffsetDateTime;
    use uuid::Uuid;

    use crate::acp::live_usage::{LiveSegment, LiveUsage};
    use crate::acp::provider::Provider as AcpProvider;
    use crate::artifacts::{
        StepRetryState, StepStatus, StepTaskMetadata, StepUsageMetrics, TaskGitCommit, TaskKind,
        TaskMetadata, TaskParentSubtask, TaskPullRequest, TaskStatus, TaskSubtaskRef, TaskSubtasks,
    };
    use crate::queue::{
        QueueItem, QueueItemKind, QueueItemSource, QueueItemStatus, QueuePhase,
        QueueTaskDeliveryDestination,
    };
    use crate::task_delivery::{DeliveryChannel, TaskDeliveryState};
    use crate::tui::config::{FooterTone, default_theme_palette};
    use crate::tui::state::RecentTask;
    use crate::tui::task_cost::{AttemptUsage, PricingPeriod, estimate_live_acp_usage};
    use crate::workflows::types::StepMode;

    use super::core::attempt_cost_details;
    use super::{
        SubtaskDetailRow, TaskDeliveryQueuePresentation, TaskStatusTone, completion_tone,
        format_execution_cost_details, resolve_subtask_detail_rows,
        resolve_task_delivery_queue_presentation, resolve_task_status_label,
        resolve_task_status_tone, resolve_task_status_view_model, short_task_id,
    };

    fn recent_task(status: TaskStatus) -> RecentTask {
        let mut metadata = TaskMetadata::new(
            "plan_implement_review",
            Utf8PathBuf::from("."),
            None,
            TaskKind::Workflow,
            1,
        );
        metadata.status = status;
        let task_dir = Utf8PathBuf::from(format!(".forgra/tasks/{}", metadata.id));
        RecentTask { metadata, task_dir }
    }

    fn step_metadata(id: &str, status: StepStatus, attempts: u32) -> StepTaskMetadata {
        StepTaskMetadata {
            explanation_usage: Vec::new(),
            id: id.to_owned(),
            harness: None,
            mode: StepMode::Mutating,
            status,
            attempts,
            eta_threshold_reached: false,
            worktree: None,
            artifact: None,
            patch: None,
            pending_question: None,
            auxiliary_artifacts: Vec::new(),
            warnings: Vec::new(),
            latest_harness_invocation: None,
            usage: StepUsageMetrics::default(),
            request_usage: Vec::new(),
            retry_state: StepRetryState::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        }
    }

    fn delivery_queue_item(task_id: Uuid, status: QueueItemStatus) -> QueueItem {
        let now = OffsetDateTime::now_utc();
        QueueItem {
            id: Uuid::new_v4(),
            kind: QueueItemKind::TaskDelivery {
                task_id,
                step: "implement".to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
            },
            status,
            phase: QueuePhase::Queued,
            source: QueueItemSource::Task { task_id },
            created_at: now,
            updated_at: now,
            started_at: None,
            completed_at: None,
            warnings: Vec::new(),
            prompt_snapshot: None,
            generated_commit_message: None,
            task_delivery_rehearsal: None,
            conflict_resolution: None,
            cancelled_by_user: false,
            ai_conflict_recovery_attempted: false,
            ai_conflict_recovery_conflicted_paths: Vec::new(),
            error: None,
            confirmed: false,
        }
    }

    fn opencode_usage(
        segments: Vec<LiveSegment>,
        reported_usd: Option<f64>,
        reported_usd_final: bool,
    ) -> AttemptUsage {
        estimate_live_acp_usage(
            &LiveUsage {
                provider: AcpProvider::OpenCode,
                prompts: [(1, segments)].into(),
                reported_usd,
                reported_usd_final,
                ..Default::default()
            },
            PricingPeriod::Verified,
        )
    }

    fn catalog_segment() -> LiveSegment {
        LiveSegment {
            model: Some("GPT-6 Luna".into()),
            model_id: Some("opencode-go/gpt-6-luna".into()),
            input_chars: 4_000_000,
            output_chars: 400_000,
            ..Default::default()
        }
    }

    fn reported_tokens_segment() -> LiveSegment {
        // A final zero for OpenCode Go still displays the catalog estimate.
        LiveSegment {
            model: Some("GPT-6 Luna".into()),
            model_id: Some("openai/gpt-6-luna".into()),
            input_tokens: Some(10),
            output_tokens: Some(4),
            ..Default::default()
        }
    }

    fn assert_no_price_source_text(details: &str) {
        for forbidden in [
            "USD reported by provider",
            "confirmed final amount",
            "partial lower bound",
            "Model vendor API rates",
            "API-equivalent",
            "one token per four",
            "Google API rates",
            "Anthropic API rates",
            "Assumed the requested model",
            "price source",
            "price-source",
        ] {
            assert!(
                !details.contains(forbidden),
                "unexpected {forbidden:?} in {details:?}"
            );
        }
    }

    #[test]
    fn attempt_cost_details_omit_price_sources_and_keep_diagnostics() {
        let free = LiveSegment {
            model: Some("DeepSeek V4.1 Flash Free".into()),
            model_id: Some("opencode/deepseek-v4.1-flash-free".into()),
            ..reported_tokens_segment()
        };
        let reported = opencode_usage(vec![free], Some(0.0), true);
        let reported_details = attempt_cost_details(&reported);
        assert!(reported_details.contains("Attempt cost: $0.00"));
        assert!(reported_details.contains("Tokens in: 10"));
        assert_no_price_source_text(&reported_details);

        let catalog_and_text = opencode_usage(vec![catalog_segment()], None, false);
        let catalog_details = attempt_cost_details(&catalog_and_text);
        assert!(catalog_details.contains("Attempt cost: ≈$0.15"));
        assert!(
            catalog_details.contains("cost estimate incomplete:"),
            "{catalog_details:?}"
        );
        assert!(
            catalog_details.contains("request_boundaries_unknown"),
            "{catalog_details:?}"
        );
        assert!(catalog_details.contains("Tokens in: ≈1000000"));
        assert_no_price_source_text(&catalog_details);

        let partial = opencode_usage(vec![reported_tokens_segment()], Some(0.03), false);
        let partial_details = attempt_cost_details(&partial);
        assert!(partial_details.contains("Attempt cost: $0.03+"));
        assert!(partial_details.contains("Tokens in: 10"));
        assert_no_price_source_text(&partial_details);

        let unpriced = opencode_usage(
            vec![LiveSegment {
                model: Some("Unlisted".into()),
                model_id: Some("other/unlisted".into()),
                input_chars: 4_000_000,
                ..Default::default()
            }],
            None,
            false,
        );
        let unpriced_details = attempt_cost_details(&unpriced);
        assert!(unpriced_details.contains("Attempt cost: —"));
        assert!(
            unpriced_details
                .contains("unpriced usage: tokens read/written/cached/cache-write 1000000/0/0/0")
        );
        assert!(unpriced_details.contains("Tokens in: ≈1000000"));
        assert_no_price_source_text(&unpriced_details);

        let mut summarized = catalog_and_text;
        summarized.merge(&partial);
        summarized.merge(&reported);
        summarized.merge(&unpriced);
        let details = attempt_cost_details(&summarized);
        assert!(details.contains("Attempt cost: ≈$0.18+"), "{details}");
        assert!(details.contains("cost estimate incomplete:"), "{details}");
        assert!(details.contains("request_boundaries_unknown"), "{details}");
        assert!(
            details
                .contains("unpriced usage: tokens read/written/cached/cache-write 1000000/0/0/0")
        );
        assert!(details.contains("Tokens in:"));
        assert!(details.contains("Tokens out:"));
        assert!(details.contains("Cached:"));
        assert_no_price_source_text(&details);
    }

    #[test]
    fn resolve_task_status_view_model_covers_base_statuses_and_running_retry_warning() {
        let cases = [
            (
                TaskStatus::Backlog,
                "backlog",
                TaskStatusTone::Warning,
                false,
            ),
            (TaskStatus::Queued, "queued", TaskStatusTone::Success, false),
            (
                TaskStatus::Running,
                "running",
                TaskStatusTone::Accent,
                false,
            ),
            (
                TaskStatus::WaitingForUser,
                "waiting-for-user",
                TaskStatusTone::Warning,
                false,
            ),
            (
                TaskStatus::WaitingForDependencies,
                "waiting-for-dependencies",
                TaskStatusTone::Warning,
                false,
            ),
            (TaskStatus::Blocked, "blocked", TaskStatusTone::Error, false),
            (TaskStatus::Stopped, "stopped", TaskStatusTone::Error, false),
            (TaskStatus::Failed, "failed", TaskStatusTone::Error, false),
            (
                TaskStatus::CompletedPendingDelivery,
                "delivery-pending",
                TaskStatusTone::Warning,
                false,
            ),
            (
                TaskStatus::Completed,
                "completed",
                TaskStatusTone::Success,
                true,
            ),
        ];

        for (status, expected_label, expected_tone, expected_completion) in cases {
            let run = recent_task(status);
            let vm = resolve_task_status_view_model(&run, false, &[]);
            assert_eq!(vm.status, status);
            assert_eq!(vm.label, expected_label);
            assert_eq!(vm.tone, expected_tone);
            assert_eq!(vm.has_completion_status, expected_completion);
            assert!(!vm.has_retry_warning);
            assert!(!vm.commit_ready);
            assert_eq!(vm.queue_presentation, None);
            assert_eq!(vm.delivered_label, None);
            assert_eq!(resolve_task_status_label(&run, false, &[]), expected_label);
            assert_eq!(resolve_task_status_tone(&run, false, &[]), expected_tone);
        }

        // Running task with a retried (still running) step gets Warning tone without completed retry warning.
        let mut running_retried = recent_task(TaskStatus::Running);
        running_retried
            .metadata
            .steps
            .push(step_metadata("implement", StepStatus::Running, 2));
        let running_vm = resolve_task_status_view_model(&running_retried, false, &[]);
        assert_eq!(running_vm.label, "running");
        assert_eq!(running_vm.tone, TaskStatusTone::Warning);
        assert!(!running_vm.has_retry_warning);
        assert!(!running_vm.has_completion_status);

        // Completed task with a completed retried step gets retry warning + Warning tone.
        let mut completed_retried = recent_task(TaskStatus::Completed);
        completed_retried
            .metadata
            .steps
            .push(step_metadata("implement", StepStatus::Completed, 2));
        let completed_vm = resolve_task_status_view_model(&completed_retried, false, &[]);
        assert_eq!(completed_vm.label, "completed");
        assert_eq!(completed_vm.tone, TaskStatusTone::Warning);
        assert!(completed_vm.has_retry_warning);
        assert!(completed_vm.has_completion_status);
    }

    #[test]
    fn resolve_task_status_view_model_covers_delivery_channels_queue_states_and_blocked_precedence()
    {
        let now = OffsetDateTime::now_utc();

        // Direct commit
        let mut committed = recent_task(TaskStatus::Completed);
        committed.metadata.git_commit = Some(TaskGitCommit {
            sha: "0123456789abcdef0123456789abcdef01234567".to_owned(),
            subject: Some("feat: done".to_owned()),
            branch: None,
            committed_at: now,
        });
        let vm = resolve_task_status_view_model(&committed, true, &[]);
        assert_eq!(vm.label, "committed");
        assert_eq!(vm.tone, TaskStatusTone::Success);
        assert_eq!(vm.delivered_label, Some("committed"));
        assert_eq!(
            vm.delivery_state,
            TaskDeliveryState::Delivered {
                channel: DeliveryChannel::DirectCommit
            }
        );
        assert!(vm.has_completion_status);
        assert!(!vm.commit_ready);

        // Direct commit with retry warning
        committed
            .metadata
            .steps
            .push(step_metadata("implement", StepStatus::Completed, 2));
        let vm = resolve_task_status_view_model(&committed, true, &[]);
        assert_eq!(vm.label, "committed");
        assert_eq!(vm.tone, TaskStatusTone::Warning);
        assert!(vm.has_retry_warning);

        // Task branch
        let mut task_branch = recent_task(TaskStatus::Completed);
        task_branch.metadata.git_commit = Some(TaskGitCommit {
            sha: "0123456789abcdef0123456789abcdef01234567".to_owned(),
            subject: None,
            branch: Some("forgra/task-1".to_owned()),
            committed_at: now,
        });
        let vm = resolve_task_status_view_model(&task_branch, false, &[]);
        assert_eq!(vm.label, "task-branch");
        assert_eq!(vm.tone, TaskStatusTone::Success);
        assert_eq!(vm.delivered_label, Some("task-branch"));
        assert_eq!(
            vm.delivery_state,
            TaskDeliveryState::Delivered {
                channel: DeliveryChannel::TaskBranch
            }
        );

        // Pull request (takes precedence over git_commit)
        let mut pr_task = task_branch.clone();
        pr_task.metadata.pull_request = Some(TaskPullRequest {
            url: "https://github.com/example/repo/pull/42".to_owned(),
            number: 42,
            branch: "forgra/task-1".to_owned(),
            base_branch: Some("main".to_owned()),
            created_at: now,
        });
        let vm = resolve_task_status_view_model(&pr_task, false, &[]);
        assert_eq!(vm.label, "pr-created");
        assert_eq!(vm.tone, TaskStatusTone::Success);
        assert_eq!(vm.delivered_label, Some("pr-created"));
        assert_eq!(
            vm.delivery_state,
            TaskDeliveryState::Delivered {
                channel: DeliveryChannel::PullRequest
            }
        );

        // Outstanding queue items: Pending -> GitQueued, Running -> Applying, Blocked variants -> QueueBlocked
        let pending_task = recent_task(TaskStatus::CompletedPendingDelivery);
        let pending_item = delivery_queue_item(pending_task.metadata.id, QueueItemStatus::Pending);
        let vm = resolve_task_status_view_model(
            &pending_task,
            true,
            std::slice::from_ref(&pending_item),
        );
        assert_eq!(vm.label, "git-queued");
        assert_eq!(vm.tone, TaskStatusTone::Success);
        assert_eq!(
            vm.queue_presentation,
            Some(TaskDeliveryQueuePresentation::GitQueued)
        );
        assert!(!vm.commit_ready);
        assert_eq!(
            resolve_task_delivery_queue_presentation(
                &pending_task,
                true,
                std::slice::from_ref(&pending_item),
            ),
            Some(TaskDeliveryQueuePresentation::GitQueued)
        );

        // GitQueued with retry warning switches tone to Warning.
        let mut pending_retried = pending_task.clone();
        pending_retried
            .metadata
            .steps
            .push(step_metadata("implement", StepStatus::Completed, 3));
        let vm = resolve_task_status_view_model(
            &pending_retried,
            true,
            std::slice::from_ref(&pending_item),
        );
        assert_eq!(vm.label, "git-queued");
        assert_eq!(vm.tone, TaskStatusTone::Warning);

        let running_item = delivery_queue_item(pending_task.metadata.id, QueueItemStatus::Running);
        let vm = resolve_task_status_view_model(&pending_task, true, &[running_item]);
        assert_eq!(vm.label, "applying");
        assert_eq!(vm.tone, TaskStatusTone::Accent);
        assert_eq!(
            vm.queue_presentation,
            Some(TaskDeliveryQueuePresentation::Applying)
        );

        for blocked_status in [
            QueueItemStatus::Failed,
            QueueItemStatus::Conflict,
            QueueItemStatus::Blocked,
            QueueItemStatus::ConfirmationRequired,
            QueueItemStatus::WaitingForUser,
            QueueItemStatus::Interrupted,
        ] {
            let item = delivery_queue_item(pending_task.metadata.id, blocked_status);
            let vm = resolve_task_status_view_model(&pending_task, true, &[item]);
            assert_eq!(vm.label, "queue-blocked", "status={blocked_status:?}");
            assert_eq!(vm.tone, TaskStatusTone::Error, "status={blocked_status:?}");
            assert_eq!(
                vm.queue_presentation,
                Some(TaskDeliveryQueuePresentation::QueueBlocked),
                "status={blocked_status:?}"
            );
            assert!(!vm.commit_ready, "status={blocked_status:?}");
        }

        // Historical queue statuses are ignored, leaving commit-ready when final_patch_ready is true.
        for historical_status in [QueueItemStatus::Cancelled, QueueItemStatus::Reworked] {
            let item = delivery_queue_item(pending_task.metadata.id, historical_status);
            let vm = resolve_task_status_view_model(&pending_task, true, &[item]);
            assert_eq!(vm.label, "commit-ready", "status={historical_status:?}");
            assert_eq!(
                vm.tone,
                TaskStatusTone::Success,
                "status={historical_status:?}"
            );
            assert_eq!(vm.queue_presentation, None);
            assert!(vm.commit_ready);
            assert!(vm.has_completion_status);
        }

        // Completed with final_patch_ready = true and no queue item is also commit-ready.
        let completed_patch = recent_task(TaskStatus::Completed);
        let vm = resolve_task_status_view_model(&completed_patch, true, &[]);
        assert_eq!(vm.label, "commit-ready");
        assert_eq!(vm.tone, TaskStatusTone::Success);
        assert!(vm.commit_ready);
        assert!(vm.has_completion_status);

        // TaskStatus::Blocked overrides delivered metadata and queue state.
        let mut blocked = pr_task;
        blocked.metadata.status = TaskStatus::Blocked;
        let blocked_queue_item = delivery_queue_item(blocked.metadata.id, QueueItemStatus::Running);
        let vm = resolve_task_status_view_model(&blocked, true, &[blocked_queue_item]);
        assert_eq!(vm.label, "blocked");
        assert_eq!(vm.tone, TaskStatusTone::Error);
        assert!(!vm.commit_ready);
    }

    #[test]
    fn task_status_tone_adapters_match_theme_palette_colors_and_footer_tones() {
        let palette = default_theme_palette();
        let mappings = [
            (TaskStatusTone::Muted, FooterTone::Muted),
            (TaskStatusTone::Accent, FooterTone::Accent),
            (TaskStatusTone::Success, FooterTone::Success),
            (TaskStatusTone::Warning, FooterTone::Warning),
            (TaskStatusTone::Error, FooterTone::Error),
        ];

        for (status_tone, footer_tone) in mappings {
            assert_eq!(status_tone.to_footer_tone(), footer_tone);
            assert_eq!(FooterTone::from(status_tone), footer_tone);
            assert_eq!(
                status_tone.to_color(palette),
                palette.tone_color(footer_tone)
            );
        }

        let clean = recent_task(TaskStatus::Completed);
        let clean_vm = resolve_task_status_view_model(&clean, false, &[]);
        assert_eq!(clean_vm.footer_tone(), FooterTone::Success);
        assert_eq!(
            clean_vm.color(palette),
            palette.tone_color(FooterTone::Success)
        );
        assert_eq!(completion_tone(None), FooterTone::Success);
        assert_eq!(completion_tone(Some(&clean)), FooterTone::Success);
        assert_eq!(
            TaskDeliveryQueuePresentation::GitQueued.tone(Some(&clean)),
            FooterTone::Success
        );
        assert_eq!(
            TaskDeliveryQueuePresentation::Applying.tone(Some(&clean)),
            FooterTone::Accent
        );
        assert_eq!(
            TaskDeliveryQueuePresentation::QueueBlocked.tone(Some(&clean)),
            FooterTone::Error
        );

        let mut retried = clean;
        retried
            .metadata
            .steps
            .push(step_metadata("implement", StepStatus::Completed, 2));
        let retried_vm = resolve_task_status_view_model(&retried, false, &[]);
        assert_eq!(retried_vm.footer_tone(), FooterTone::Warning);
        assert_eq!(
            retried_vm.color(palette),
            palette.tone_color(FooterTone::Warning)
        );
        assert_eq!(completion_tone(Some(&retried)), FooterTone::Warning);
        assert_eq!(
            TaskDeliveryQueuePresentation::GitQueued.tone(Some(&retried)),
            FooterTone::Warning
        );
    }

    #[test]
    fn resolve_subtask_detail_rows_handles_absent_empty_missing_and_selected_children() {
        let mut parent = recent_task(TaskStatus::Running);
        assert_eq!(resolve_subtask_detail_rows(&parent, &[], None), None);

        parent.metadata.subtasks = Some(TaskSubtasks {
            workflow: None,
            parallel: false,
            children: Vec::new(),
        });
        assert_eq!(
            resolve_subtask_detail_rows(&parent, &[], None),
            Some(Vec::new())
        );

        let missing_child_id = Uuid::new_v4();
        let mut present_child = recent_task(TaskStatus::Completed);
        present_child.metadata.parent_subtask = Some(TaskParentSubtask {
            workflow: None,
            parent_task_id: parent.metadata.id,
            index: 2,
            total: 2,
            title: "Resolved child title".to_owned(),
            previous_sibling_id: Some(missing_child_id),
        });
        let present_child_id = present_child.metadata.id;

        parent.metadata.subtasks = Some(TaskSubtasks {
            workflow: None,
            parallel: false,
            children: vec![
                TaskSubtaskRef {
                    task_id: missing_child_id,
                    index: 1,
                    title: "Missing child ref title".to_owned(),
                },
                TaskSubtaskRef {
                    task_id: present_child_id,
                    index: 2,
                    title: "Fallback ref title".to_owned(),
                },
            ],
        });

        let rows = resolve_subtask_detail_rows(
            &parent,
            std::slice::from_ref(&present_child),
            Some((parent.metadata.id, 1)),
        )
        .unwrap();

        assert_eq!(
            rows,
            vec![
                SubtaskDetailRow {
                    task_id: missing_child_id,
                    short_id: short_task_id(missing_child_id),
                    index: 1,
                    status: "missing",
                    title: "Missing child ref title".to_owned(),
                    selected: false,
                },
                SubtaskDetailRow {
                    task_id: present_child_id,
                    short_id: short_task_id(present_child_id),
                    index: 2,
                    status: "completed",
                    title: "Resolved child title".to_owned(),
                    selected: true,
                },
            ]
        );
        assert_eq!(
            rows[0].format_line(),
            format!(
                "1. missing  Missing child ref title  {}",
                short_task_id(missing_child_id)
            )
        );
        assert_eq!(
            rows[1].format_line(),
            format!(
                "> 2. completed  Resolved child title  {}",
                short_task_id(present_child_id)
            )
        );
    }

    #[test]
    fn format_execution_cost_details_appends_active_time_only_when_present() {
        let usage = opencode_usage(vec![reported_tokens_segment()], Some(0.03), false);
        let base = attempt_cost_details(&usage);
        assert_eq!(format_execution_cost_details(&usage, None), base);
        assert_eq!(
            format_execution_cost_details(&usage, Some("1m04s")),
            format!("{base}\nActive time: 1m04s")
        );
    }
}
