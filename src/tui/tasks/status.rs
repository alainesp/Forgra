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
                    "{}{}. {}  {}  {}",
                    if app.selected_plan_child
                        == Some((run.metadata.id, child.index.saturating_sub(1)))
                    {
                        "> "
                    } else {
                        ""
                    },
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
    let usages = app.execution_usage_map(run.metadata.id);
    let usage = usages.get(&execution.sequence).cloned().unwrap_or_default();
    let mut details = attempt_cost_details(&usage);
    if app.ask_for_task(run.metadata.id).is_some() {
        let elapsed = crate::tui::dashboard::ask_elapsed_text(app, run, OffsetDateTime::now_utc());
        details.push_str(&format!("\nActive time: {elapsed}"));
    }
    Some(details)
}

fn attempt_cost_details(usage: &task_cost::AttemptUsage) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::live_usage::{LiveSegment, LiveUsage};
    use crate::acp::provider::Provider as AcpProvider;
    use task_cost::{PricingPeriod, estimate_live_acp_usage};

    fn opencode_usage(
        segments: Vec<LiveSegment>,
        reported_usd: Option<f64>,
        reported_usd_final: bool,
    ) -> task_cost::AttemptUsage {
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
}
