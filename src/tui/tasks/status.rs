use super::*;

pub(in crate::tui) fn short_task_id(id: Uuid) -> String {
    id.to_string().chars().take(8).collect()
}

pub(in crate::tui) fn subtask_detail_lines(
    app: &TuiApp,
    run: &RecentTask,
) -> Option<Vec<Line<'static>>> {
    let subtasks = run.metadata.subtasks.as_ref()?;
    if subtasks.children.is_empty() {
        return Some(vec![Line::from("none")]);
    }
    Some(
        subtasks
            .children
            .iter()
            .map(|child| {
                let (status, title) = app.recent_task(child.task_id).map_or_else(
                    || ("missing".to_owned(), child.title.clone()),
                    |child_run| {
                        (
                            task_status_label(child_run.metadata.status).to_owned(),
                            child_run
                                .metadata
                                .parent_subtask
                                .as_ref()
                                .map(|parent| parent.title.clone())
                                .unwrap_or_else(|| child.title.clone()),
                        )
                    },
                );
                Line::from(format!(
                    "{}. {}  {}  {}",
                    child.index,
                    status,
                    title,
                    short_task_id(child.task_id)
                ))
            })
            .collect(),
    )
}

pub(in crate::tui::tasks) fn dependency_detail_lines(run: &RecentTask) -> Vec<Line<'static>> {
    if run.metadata.depends_on.is_empty() {
        return vec![Line::from("none")];
    }
    let Ok(base) = task_base_from_task_dir(&run.task_dir, run.metadata.id) else {
        return vec![Line::from("dependency state unavailable")];
    };
    evaluate_task_dependencies(&base, &run.metadata)
        .dependencies
        .into_iter()
        .map(|dependency| {
            Line::from(format!(
                "{}  {}  {}",
                short_task_id(dependency.task_id),
                dependency.state.label(),
                dependency.state.detail()
            ))
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum TaskDeliveryQueuePresentation {
    GitQueued,
    Applying,
    QueueBlocked,
}

pub(in crate::tui) fn task_delivery_queue_item_matches(item: &QueueItem, task_id: Uuid) -> bool {
    delivery_queue_item_matches(item, task_id)
}

pub(in crate::tui) fn task_delivery_queue_status_is_outstanding(status: QueueItemStatus) -> bool {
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
            QueueItemStatus::Succeeded | QueueItemStatus::Reworked | QueueItemStatus::Cancelled => {
                None
            }
        }
    }

    pub(in crate::tui) fn label(self) -> &'static str {
        match self {
            Self::GitQueued => "git-queued",
            Self::Applying => "applying",
            Self::QueueBlocked => "queue-blocked",
        }
    }

    pub(in crate::tui::tasks) fn tone(self) -> FooterTone {
        match self {
            Self::GitQueued | Self::Applying => FooterTone::Warning,
            Self::QueueBlocked => FooterTone::Error,
        }
    }

    pub(in crate::tui) fn color(self, palette: ThemePalette) -> Color {
        match self {
            Self::GitQueued | Self::Applying => palette.warning,
            Self::QueueBlocked => palette.error,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct TaskStatusPresentation {
    label: &'static str,
    tone: FooterTone,
    color: StatusColor,
}

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
enum StatusColor {
    Warning,
    Error,
    Success,
    Accent,
    Skipped,
}

impl StatusColor {
    fn resolve(self, palette: ThemePalette) -> Color {
        match self {
            Self::Warning => palette.warning,
            Self::Error => palette.error,
            Self::Success => palette.success,
            Self::Accent => palette.accent,
            Self::Skipped => palette.skipped,
        }
    }
}

fn task_status_presentation(status: TaskStatus) -> TaskStatusPresentation {
    match status {
        TaskStatus::Backlog => TaskStatusPresentation {
            label: "backlog",
            tone: FooterTone::Warning,
            color: StatusColor::Warning,
        },
        TaskStatus::Queued => TaskStatusPresentation {
            label: "queued",
            tone: FooterTone::Success,
            color: StatusColor::Success,
        },
        TaskStatus::Running => TaskStatusPresentation {
            label: "running",
            tone: FooterTone::Warning,
            color: StatusColor::Warning,
        },
        TaskStatus::WaitingForUser => TaskStatusPresentation {
            label: "waiting-for-user",
            tone: FooterTone::Warning,
            color: StatusColor::Warning,
        },
        TaskStatus::WaitingForDependencies => TaskStatusPresentation {
            label: "waiting-for-dependencies",
            tone: FooterTone::Warning,
            color: StatusColor::Warning,
        },
        TaskStatus::Blocked => TaskStatusPresentation {
            label: "blocked",
            tone: FooterTone::Error,
            color: StatusColor::Error,
        },
        TaskStatus::Stopped => TaskStatusPresentation {
            label: "stopped",
            tone: FooterTone::Error,
            color: StatusColor::Error,
        },
        TaskStatus::Failed => TaskStatusPresentation {
            label: "failed",
            tone: FooterTone::Error,
            color: StatusColor::Error,
        },
        TaskStatus::CompletedPendingDelivery => TaskStatusPresentation {
            label: "delivery-pending",
            tone: FooterTone::Warning,
            color: StatusColor::Warning,
        },
        TaskStatus::Completed => TaskStatusPresentation {
            label: "completed",
            tone: FooterTone::Success,
            color: StatusColor::Success,
        },
    }
}

pub(in crate::tui) fn task_status_label(status: TaskStatus) -> &'static str {
    task_status_presentation(status).label
}

pub(in crate::tui) fn task_status_tone(status: TaskStatus) -> FooterTone {
    task_status_presentation(status).tone
}

pub(in crate::tui) fn status_color(status: TaskStatus, palette: ThemePalette) -> Color {
    task_status_presentation(status).color.resolve(palette)
}

#[allow(dead_code)]
pub(in crate::tui) fn step_color(
    status: crate::artifacts::StepStatus,
    palette: ThemePalette,
) -> Color {
    step_status_color(status).resolve(palette)
}

#[allow(dead_code)]
fn step_status_color(status: crate::artifacts::StepStatus) -> StatusColor {
    match status {
        crate::artifacts::StepStatus::Pending
        | crate::artifacts::StepStatus::Running
        | crate::artifacts::StepStatus::WaitingForUser => StatusColor::Warning,
        crate::artifacts::StepStatus::Blocked | crate::artifacts::StepStatus::Failed => {
            StatusColor::Error
        }
        crate::artifacts::StepStatus::Completed => StatusColor::Success,
        crate::artifacts::StepStatus::Skipped => StatusColor::Skipped,
    }
}

pub(in crate::tui) fn format_time(time: OffsetDateTime) -> String {
    const FORMAT: &[time::format_description::FormatItem<'static>] =
        time::macros::format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]");
    time.to_offset(time::UtcOffset::UTC)
        .format(FORMAT)
        .unwrap_or_else(|_| time.unix_timestamp().to_string())
}

#[allow(dead_code)]
pub(in crate::tui) fn selected_step_artifact_text_for(
    run: &RecentTask,
    selected_step: usize,
    app: Option<&TuiApp>,
) -> String {
    let Some(step) = run.metadata.steps.get(selected_step) else {
        return "No step selected".to_owned();
    };
    let mut sections = Vec::new();
    if let Some(recovery) = &run.metadata.worktree_recovery {
        sections.push(format!("Recovery folder: {}", recovery.folder));
    }
    if let Some(error) = &run.metadata.worktree_recovery_error {
        sections.push(format!("Worktree recovery: {error}"));
    }
    let presentation = ReviewPresentation::new(&run.metadata);
    let mut artifact = step.artifact.clone();
    let mut patch = step.patch.clone();
    let mut error = step.error.as_deref();
    let mut invocation = step.latest_harness_invocation.as_ref();
    let mut label = None;
    let cost = if presentation.split(&step.id) {
        let execution = presentation.executions(&step.id).next_back();
        let files = execution
            .map(|e| execution_visible_files(run, e))
            .unwrap_or_default();
        artifact = files
            .iter()
            .find(|(name, _)| is_primary_output_label(name))
            .map(|(_, path)| path.clone());
        patch = files
            .into_iter()
            .find(|(name, _)| name == "patch.patch")
            .map(|(_, path)| path);
        invocation = execution.and_then(|e| {
            app?.dashboard_task_projections
                .get(&run.metadata.id)?
                .executions
                .get(&e.sequence)?
                .invocation
                .as_ref()
        });
        if presentation.is_editing(&step.id) || execution.is_some_and(|e| e.step_id != step.id) {
            label = Some(REVIEW_REWORK);
        }
        if presentation.is_editing(&step.id) {
            error = run
                .metadata
                .review_submission
                .as_ref()
                .and_then(|s| run.metadata.step(&s.implement_step))
                .and_then(|s| s.error.as_deref());
        } else if presentation.state(step).0 == crate::artifacts::StepStatus::Completed {
            error = None;
        }
        app.and_then(|app| {
            presentation
                .metrics(app, &step.id, run.metadata.updated_at)
                .1
        })
    } else {
        estimate_step_cost_result(step)
    };
    sections.push(step_harness_invocation_summary_text(
        invocation,
        label,
        cost.as_ref(),
    ));
    if let Some(worktree) = step_worktree_diagnostic_text_for(run, step) {
        sections.push(worktree);
    }
    if let Some(artifact) = artifact {
        let path = run.task_dir.join(&artifact);
        sections.push(format!(
            "artifact: {artifact}\n{}",
            preview_text_file(&path, FILE_SIZE_LIMIT)
        ));
    }
    if let Some(patch) = patch {
        let path = run.task_dir.join(patch);
        sections.push(format!(
            "patch: {path}\n{}",
            preview_text_file(&path, FILE_SIZE_LIMIT)
        ));
    }
    if let Some(error) = error {
        sections.push(format!("error:\n{}", sanitize_log_text(error)));
    }
    if sections.is_empty() {
        "No artifact, patch, or error for selected step".to_owned()
    } else {
        sections.join("\n\n")
    }
}

fn step_worktree_diagnostic_text_for(
    run: &RecentTask,
    step: &crate::artifacts::StepTaskMetadata,
) -> Option<String> {
    let worktree = step.worktree.as_ref()?;
    let label = if run.metadata.status.is_running() {
        "worktree"
    } else {
        "retained worktree"
    };
    let mut lines = vec![format!("{label}: {worktree}")];
    if let Some(owner) = pooled_worktree_lease_owner_for_path(worktree) {
        lines.push(format!("lease owner: {owner}"));
    }
    Some(lines.join("\n"))
}

#[derive(Debug, Deserialize)]
struct PooledWorktreeLeaseOwner {
    task_id: Uuid,
}

fn pooled_worktree_lease_owner_for_path(worktree: &Utf8Path) -> Option<Uuid> {
    let slot_id = worktree.file_name()?;
    let pool_root = worktree.parent()?;
    if pool_root.file_name() != Some("pool") {
        return None;
    }
    read_json::<PooledWorktreeLeaseOwner>(pool_root.join(format!("{slot_id}.lease")))
        .ok()
        .map(|owner| owner.task_id)
}

pub(super) fn execution_cost_details(
    app: &TuiApp,
    run: &RecentTask,
    execution: &crate::artifacts::StepExecutionRecord,
) -> Option<String> {
    let id = run.metadata.id;
    if ReviewPresentation::new(&run.metadata).split(&execution.step_id) {
        let cost = app
            .live_execution_costs
            .get(&(id, execution.sequence))
            .or_else(|| {
                app.dashboard_task_projections
                    .get(&id)?
                    .executions
                    .get(&execution.sequence)
                    .map(|d| &d.cost)
            });
        return cost.map(step_cost_result_details);
    }
    app.live_step_costs
        .get(&id)
        .and_then(|steps| steps.get(&execution.step_id))
        .map(step_cost_result_details)
        .or_else(|| {
            run.metadata
                .step(&execution.step_id)
                .and_then(step_cost_details)
        })
}

pub(in crate::tui::tasks) fn step_cost_details(
    step: &crate::artifacts::StepTaskMetadata,
) -> Option<String> {
    estimate_step_cost_result(step)
        .as_ref()
        .map(step_cost_result_details)
}

pub(in crate::tui::tasks) fn step_cost_result_details(cost: &UsageCostResult) -> String {
    let mut lines = vec![format!(
        "Step cost: {}",
        cost.text().unwrap_or_else(|| "$--".into())
    )];
    lines.extend(cost.price_sources().into_iter().map(str::to_owned));
    let reasons: Vec<_> = cost
        .incomplete_reasons
        .iter()
        .filter(|reason| {
            !matches!(
                reason.as_str(),
                "google_api_equivalent" | "anthropic_api_equivalent" | "requested_model_assumed"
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
    lines.join("\n")
}

fn step_harness_invocation_summary_text(
    invocation: Option<&crate::artifacts::StepHarnessInvocationSummary>,
    label: Option<&str>,
    cost: Option<&UsageCostResult>,
) -> String {
    let Some(summary) = invocation else {
        let mut text = "harness invocation:\naudit unavailable".to_owned();
        if let Some(cost) = cost {
            text.push('\n');
            text.push_str(&step_cost_result_details(cost));
        }
        return text;
    };
    let mut lines = vec![
        "harness invocation:".to_owned(),
        format!(
            "status: {}  step: {}  attempt: {}  invocation: {}",
            harness_invocation_status_label(summary.status),
            label.unwrap_or(&summary.step_id),
            summary.attempt,
            summary.invocation_index
        ),
    ];
    lines.push(format!("usage: {}", usage_summary_label(summary.usage)));
    if let Some(details) = cost.map(step_cost_result_details) {
        lines.push(details);
    }
    let mut requested = vec![format!("harness {}", summary.harness.harness_id())];
    if let Some(role) = summary.role {
        requested.push(format!("role {role:?}"));
    }
    let models = model_labels([
        summary.requested_model.as_deref().unwrap_or("default"),
        summary.actual_model.as_deref().unwrap_or_default(),
    ]);
    requested.push(format!("model {}", models[0]));
    if let Some(effort) = summary.requested_effort.as_deref() {
        requested.push(format!("effort {effort}"));
    }
    if summary.harness.real_kind() == crate::workflows::types::HarnessKind::Codex {
        requested.push(format!(
            "speed {}",
            summary
                .requested_service_tier
                .as_deref()
                .unwrap_or("unknown")
        ));
    }
    lines.push(format!("requested: {}", requested.join(", ")));

    let mut actual = Vec::new();
    if summary.actual_model.is_some() {
        actual.push(format!("model {}", models[1]));
    }
    if let Some(effort) = summary.actual_effort.as_deref() {
        actual.push(format!("effort {effort}"));
    }
    if summary.harness.real_kind() == crate::workflows::types::HarnessKind::Codex {
        actual.push(format!(
            "speed {}",
            summary.actual_service_tier.as_deref().unwrap_or("unknown")
        ));
    }
    if let Some(provider) = summary.actual_provider.as_deref() {
        actual.push(format!("provider {provider}"));
    }
    if !actual.is_empty() {
        lines.push(format!("actual: {}", actual.join(", ")));
    }
    if let Some(thread_id) = summary.actual_thread_id.as_deref() {
        lines.push(format!("thread: {thread_id}"));
    }
    if let Some(turn_id) = summary.actual_turn_id.as_deref() {
        lines.push(format!("turn: {turn_id}"));
    }
    lines.join("\n")
}

fn usage_summary_label(usage: crate::artifacts::StepUsageMetrics) -> String {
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

fn harness_invocation_status_label(
    status: crate::artifacts::HarnessInvocationStatus,
) -> &'static str {
    match status {
        crate::artifacts::HarnessInvocationStatus::Running => "running",
        crate::artifacts::HarnessInvocationStatus::Completed => "completed",
        crate::artifacts::HarnessInvocationStatus::WaitingForUser => "waiting for user",
        crate::artifacts::HarnessInvocationStatus::Failed => "failed",
    }
}
