use super::*;
use crate::artifacts::{
    ReviewSessionSubmission, StepExecutionRecord, StepStatus, StepTaskMetadata,
};

pub(super) const REVIEW_REWORK: &str = "Review rework";

struct ReviewCycle<'a> {
    review: &'a str,
    implement: &'a str,
    origin: u32,
}

/// Execution IDs and runner step IDs remain authoritative for I/O. Only the
/// display owner changes, and only while editing do we isolate a single cycle.
pub(super) struct ReviewPresentation<'a> {
    metadata: &'a TaskMetadata,
    editing: Option<&'a ReviewSessionSubmission>,
    origins: BTreeMap<u32, ReviewCycle<'a>>,
}

impl<'a> ReviewPresentation<'a> {
    pub(super) fn new(metadata: &'a TaskMetadata) -> Self {
        let editing = metadata
            .review_submission
            .as_ref()
            .and_then(|submission| metadata.review_edit(&submission.implement_step));
        let mut origins = BTreeMap::new();
        for edit in &metadata.step_executions {
            let current = editing.filter(|s| {
                edit.step_id == s.implement_step && edit.sequence > s.session.execution
            });
            if current.is_none() && edit.display_label.as_deref() != Some(REVIEW_REWORK) {
                continue;
            }
            let cycle = current
                .map(|s| ReviewCycle {
                    review: &s.review_step,
                    implement: &s.implement_step,
                    origin: s.session.execution,
                })
                .or_else(|| {
                    let graph = metadata.graph.as_ref()?;
                    metadata.step_executions.iter().rev().find_map(|previous| {
                        if previous.sequence >= edit.sequence {
                            return None;
                        }
                        let step = graph.step(&previous.step_id)?;
                        (step.checkpoint_kind() == Some(StepCheckpointKind::ReviewResult)
                            && crate::task_runner::review_rework_implement_step(graph, step)
                                .is_ok_and(|id| id == edit.step_id))
                        .then_some(ReviewCycle {
                            review: &previous.step_id,
                            implement: &edit.step_id,
                            origin: previous.sequence,
                        })
                    })
                });
            if let Some(cycle) = cycle {
                origins.insert(edit.sequence, cycle);
            }
        }
        Self {
            metadata,
            editing,
            origins,
        }
    }

    pub(super) fn is_editing(&self, id: &str) -> bool {
        self.editing.is_some_and(|s| s.review_step == id)
    }

    pub(super) fn runner_label(id: &'a str, metadata: &TaskMetadata) -> &'a str {
        if metadata.review_edit(id).is_some() {
            REVIEW_REWORK
        } else {
            step_display_name(id)
        }
    }

    pub(super) fn split(&self, id: &str) -> bool {
        self.editing
            .is_some_and(|s| s.review_step == id || s.implement_step == id)
            || self
                .origins
                .values()
                .any(|cycle| cycle.review == id || cycle.implement == id)
    }

    pub(super) fn owner(&self, execution: &'a StepExecutionRecord) -> &'a str {
        self.origins
            .get(&execution.sequence)
            .map_or(&execution.step_id, |cycle| cycle.review)
    }

    pub(super) fn executions(
        &self,
        id: &str,
    ) -> impl DoubleEndedIterator<Item = &'a StepExecutionRecord> {
        self.metadata.step_executions.iter().filter(move |e| {
            self.owner(e) == id
                && self.editing.is_none_or(|s| {
                    s.review_step != id
                        || self
                            .origins
                            .get(&e.sequence)
                            .is_some_and(|cycle| cycle.origin == s.session.execution)
                })
        })
    }

    pub(super) fn metrics(
        &self,
        app: &TuiApp,
        id: &str,
        now: OffsetDateTime,
    ) -> (Option<u64>, Option<UsageCostResult>) {
        let task = self.metadata.id;
        let projection = app.dashboard_task_projections.get(&task);
        let mut elapsed = None;
        let mut cost = None;
        for execution in self.executions(id) {
            let detail = projection.and_then(|p| p.executions.get(&execution.sequence));
            let end = detail
                .and_then(|d| d.ended)
                .or(execution.completed_at)
                .unwrap_or(now);
            let ms = (end - execution.started_at).whole_milliseconds().max(0) as u64;
            elapsed = Some(elapsed.unwrap_or(0_u64).saturating_add(ms));
            let amount = app
                .live_execution_costs
                .get(&(task, execution.sequence))
                .or_else(|| detail.map(|d| &d.cost));
            cost.get_or_insert_with(UsageCostResult::default)
                .merge_invocation(amount.cloned());
        }
        (elapsed, cost)
    }

    pub(super) fn state(&self, step: &StepTaskMetadata) -> (StepStatus, u32) {
        if self.is_editing(&step.id) {
            let status = self
                .editing
                .and_then(|s| self.metadata.step(&s.implement_step))
                .map_or(StepStatus::Pending, |s| s.status);
            return (status, self.executions(&step.id).count() as u32);
        }
        let status = if self.editing.is_some_and(|s| s.implement_step == step.id) {
            StepStatus::Completed
        } else {
            step.status
        };
        let edits = self
            .origins
            .values()
            .filter(|cycle| cycle.implement == step.id)
            .count();
        (status, step.attempts.saturating_sub(edits as u32))
    }
}
