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

    pub(in crate::tui) fn tone(self, run: Option<&RecentTask>) -> FooterTone {
        match self {
            Self::GitQueued => completion_tone(run),
            Self::Applying => FooterTone::Accent,
            Self::QueueBlocked => FooterTone::Error,
        }
    }
}

pub(in crate::tui) fn task_has_retry_warning(run: &RecentTask) -> bool {
    run.metadata
        .steps
        .iter()
        .any(|step| step.status == crate::artifacts::StepStatus::Completed && step.attempts > 1)
}

pub(in crate::tui) fn completion_tone(run: Option<&RecentTask>) -> FooterTone {
    if run.is_some_and(task_has_retry_warning) {
        FooterTone::Warning
    } else {
        FooterTone::Success
    }
}

struct TaskStatusPresentation {
    label: &'static str,
    tone: FooterTone,
}

fn task_status_presentation(status: TaskStatus) -> TaskStatusPresentation {
    match status {
        TaskStatus::Backlog => TaskStatusPresentation {
            label: "backlog",
            tone: FooterTone::Warning,
        },
        TaskStatus::Queued => TaskStatusPresentation {
            label: "queued",
            tone: FooterTone::Success,
        },
        TaskStatus::Running => TaskStatusPresentation {
            label: "running",
            tone: FooterTone::Accent,
        },
        TaskStatus::WaitingForUser => TaskStatusPresentation {
            label: "waiting-for-user",
            tone: FooterTone::Warning,
        },
        TaskStatus::WaitingForDependencies => TaskStatusPresentation {
            label: "waiting-for-dependencies",
            tone: FooterTone::Warning,
        },
        TaskStatus::Blocked => TaskStatusPresentation {
            label: "blocked",
            tone: FooterTone::Error,
        },
        TaskStatus::Stopped => TaskStatusPresentation {
            label: "stopped",
            tone: FooterTone::Error,
        },
        TaskStatus::Failed => TaskStatusPresentation {
            label: "failed",
            tone: FooterTone::Error,
        },
        TaskStatus::CompletedPendingDelivery => TaskStatusPresentation {
            label: "delivery-pending",
            tone: FooterTone::Warning,
        },
        TaskStatus::Completed => TaskStatusPresentation {
            label: "completed",
            tone: FooterTone::Success,
        },
    }
}

pub(in crate::tui) fn task_status_label(status: TaskStatus) -> &'static str {
    task_status_presentation(status).label
}

impl TuiApp {
    pub(in crate::tui) fn task_has_completion_status(&self, run: &RecentTask) -> bool {
        run.metadata.status == TaskStatus::Completed
            || (task_delivery_status_ready(run.metadata.status) && self.task_final_patch_ready(run))
            || task_delivery_delivered_status_label(run).is_some()
    }

    pub(in crate::tui) fn task_status_tone_for_task(&self, run: &RecentTask) -> FooterTone {
        let status = run.metadata.status;
        if status == TaskStatus::Blocked {
            return FooterTone::Error;
        }
        if let Some(presentation) = self.task_delivery_queue_presentation_for_run(run) {
            return presentation.tone(Some(run));
        }
        if self.task_has_completion_status(run) {
            return completion_tone(Some(run));
        }
        if status == TaskStatus::Running && run.metadata.steps.iter().any(|step| step.attempts > 1)
        {
            return FooterTone::Warning;
        }
        task_status_presentation(status).tone
    }
}

pub(in crate::tui) fn format_time(time: OffsetDateTime) -> String {
    const FORMAT: &[time::format_description::FormatItem<'static>] =
        time::macros::format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]");
    time.to_offset(time::UtcOffset::UTC)
        .format(FORMAT)
        .unwrap_or_else(|_| time.unix_timestamp().to_string())
}

pub(super) fn execution_cost_details(
    app: &TuiApp,
    run: &RecentTask,
    execution: &crate::artifacts::StepExecutionRecord,
) -> Option<String> {
    let id = run.metadata.id;
    if app.ask_for_task(id).is_some() {
        let step = run.metadata.step("ask")?;
        let mut cost = UsageCostResult::default();
        cost.merge_invocation(estimate_step_cost_result(step));
        let mut usage = step_token_usage(step).unwrap_or_default();
        for chat in app.asks_for_task(id) {
            for turn in chat.turns.iter().filter(|t| !t.status.is_pending()) {
                cost.merge_invocation(estimate_interactive_turn_cost(
                    chat,
                    turn,
                    PricingPeriod::current(),
                ));
                usage.saturating_add_assign(turn_tokens(turn));
            }
        }
        let elapsed = crate::tui::dashboard::ask_elapsed_text(app, run, OffsetDateTime::now_utc());
        return Some(format!(
            "{}\nActive time: {elapsed}\nTokens read: {}  written: {}  cached: {}",
            step_cost_result_details(&cost),
            usage.tokens_read,
            usage.tokens_written,
            usage.tokens_cached
        ));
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

fn step_cost_details(step: &crate::artifacts::StepTaskMetadata) -> Option<String> {
    estimate_step_cost_result(step)
        .as_ref()
        .map(step_cost_result_details)
}

fn step_cost_result_details(cost: &UsageCostResult) -> String {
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
