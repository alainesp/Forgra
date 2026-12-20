use crate::artifacts::{ArtifactStore, StepStatus, StepTaskMetadata, TaskMetadata, TaskStatus};
use crate::queue::{QueueItem, QueueItemKind, QueueItemStatus, QueueStore};
use crate::workflows::types::{HarnessRole, PermissionPosture, StepKind, StepMode};
use anyhow::{Result, ensure};
use camino::Utf8Path;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Origin {
    pub source: Uuid,
    pub blocker: Option<Uuid>,
    pub item: Option<Uuid>,
    sequence: Option<u32>,
    attempt_at: OffsetDateTime,
}

pub(crate) fn origin(m: &TaskMetadata) -> Option<Origin> {
    m.runtime_options.as_ref()?.diagnostic
}

pub(crate) fn validate_graph(m: &TaskMetadata) -> Result<()> {
    ensure!(
        m.is_user_ask()
            && m.input
                .as_ref()
                .is_some_and(|input| input.target == m.target)
            && m.graph.as_ref().is_some_and(|g| {
                let [s] = g.steps() else {
                    return false;
                };
                s.id == "ask"
                    && s.kind == StepKind::Harness
                    && s.harness_role == Some(HarnessRole::WorkflowAsk)
                    && s.prompt_catalog_id == "workflow.ask.ask"
                    && s.mode == StepMode::ReadOnly
                    && s.permission == PermissionPosture::ReadOnly
                    && !s.allow_read_only_mutations
            }),
        "Invalid diagnostic Ask graph or target"
    );
    Ok(())
}

pub(crate) fn owner(i: &QueueItem) -> Option<Uuid> {
    match i.kind {
        QueueItemKind::TaskDelivery { task_id, .. } | QueueItemKind::RemotePush { task_id, .. } => {
            Some(task_id)
        }
        _ => None,
    }
}

fn failed_step(m: &TaskMetadata) -> Option<&StepTaskMetadata> {
    m.steps
        .iter()
        .rev()
        .find(|s| matches!(s.status, StepStatus::Failed | StepStatus::Blocked))
}

impl Origin {
    pub fn workflow(m: &TaskMetadata) -> Option<Self> {
        if origin(m).is_some() || !matches!(m.status, TaskStatus::Failed | TaskStatus::Blocked) {
            return None;
        }
        let step = failed_step(m);
        let exec = m
            .step_executions
            .iter()
            .rev()
            .find(|e| step.is_none_or(|s| s.id == e.step_id));
        let blocker = m
            .dependency_blocker
            .as_ref()
            .and_then(|msg| {
                msg.strip_prefix("dependency ")?
                    .split_whitespace()
                    .next()?
                    .parse()
                    .ok()
            })
            .filter(|id| m.depends_on.contains(id));
        Some(Self {
            source: m.id,
            blocker,
            item: None,
            sequence: exec.map(|e| e.sequence),
            attempt_at: exec
                .map(|e| e.started_at)
                .or_else(|| step.and_then(|s| s.completed_at))
                .unwrap_or(m.created_at),
        })
    }

    pub fn delivery(m: &TaskMetadata, items: &[QueueItem]) -> Option<Self> {
        if origin(m).is_some()
            || !matches!(
                m.status,
                TaskStatus::Completed
                    | TaskStatus::CompletedPendingDelivery
                    | TaskStatus::Blocked
                    | TaskStatus::Failed
            )
        {
            return None;
        }
        let i = items
            .iter()
            .filter(|i| owner(i) == Some(m.id))
            .max_by_key(|i| i.completed_at.unwrap_or(i.updated_at))?;
        use QueueItemStatus::*;
        if i.cancelled_by_user || !matches!(i.status, Failed | Blocked | Conflict | Interrupted) {
            return None;
        }
        Some(Self {
            source: m.id,
            blocker: None,
            item: Some(i.id),
            sequence: None,
            attempt_at: i.completed_at.unwrap_or(i.updated_at),
        })
    }

    pub fn validate(
        self,
        base: &Utf8Path,
        target: &Utf8Path,
    ) -> Result<(TaskMetadata, Option<QueueItem>)> {
        let mut m = ArtifactStore::open(base, self.source)?.read_metadata()?;
        ensure!(
            m.id == self.source && m.target == target,
            "Source task or target changed"
        );
        let item = if let Some(id) = self.item {
            let item = QueueStore::new(base.to_owned()).read_item(id)?;
            ensure!(
                Self::delivery(&m, std::slice::from_ref(&item)) == Some(self),
                "Delivery failure changed"
            );
            Some(item)
        } else {
            crate::task_dependencies::populate_dependency_blocker(base, &mut m);
            ensure!(Self::workflow(&m) == Some(self), "Workflow failure changed");
            None
        };
        Ok((m, item))
    }

    pub fn pending(self, base: &Utf8Path) -> Result<Option<Uuid>> {
        for entry in std::fs::read_dir(crate::artifacts::tasks_root(base))? {
            let entry = entry?;
            let Ok(id) = entry.file_name().to_string_lossy().parse::<Uuid>() else {
                continue;
            };
            let Ok(m) = crate::artifacts::read_json::<TaskMetadata>(
                crate::artifacts::task_metadata_path(&crate::artifacts::task_root(base, id)),
            ) else {
                continue;
            };
            if origin(&m) == Some(self)
                && (matches!(
                    m.status,
                    TaskStatus::Queued
                        | TaskStatus::Running
                        | TaskStatus::WaitingForUser
                        | TaskStatus::WaitingForDependencies
                ) || crate::task_runner::fix::repair_pending(&crate::artifacts::task_root(
                    base, id,
                )))
            {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }
}

fn excerpt(text: &str, max: usize) -> String {
    let redacted = crate::log_redaction::redact_secrets(text);
    if redacted.trim().is_empty() {
        return "[unavailable]".into();
    }
    if let Some((end, _)) = redacted.char_indices().nth(max - 12) {
        return format!("{} [truncated]", &redacted[..end]);
    }
    redacted
}

pub(crate) fn log_excerpt(text: &str) -> String {
    // Provider deltas can concatenate command output and patches without separators.
    if [
        "diff --git ",
        "@@ ",
        "--- ",
        "+++ ",
        "*** Begin Patch",
        "GIT binary patch",
    ]
    .iter()
    .any(|marker| text.contains(marker))
    {
        return "[unavailable: patch content omitted]".into();
    }
    let safe = crate::log_redaction::redact_secrets(text);
    if let Some((start, _)) = safe.char_indices().rev().nth(4999) {
        format!("[truncated] {}", &safe[start..])
    } else {
        excerpt(&safe, 5012)
    }
}

pub(crate) fn evidence(base: &Utf8Path, m: &TaskMetadata, item: Option<&QueueItem>) -> String {
    use std::fmt::Write;
    let mut out = format!(
        "Task {} / {} / {:?}\nTitle {}\n",
        m.id,
        m.workflow_id,
        m.status,
        excerpt(&m.title, 500)
    );
    if let Some(i) = item {
        let error = i.error.as_deref().unwrap_or_default();
        let stage = if matches!(i.kind, QueueItemKind::RemotePush { .. })
            || i.phase == crate::queue::QueuePhase::Pushing
            || (i.phase == crate::queue::QueuePhase::RunningGit
                && error.starts_with("git push failed"))
        {
            "Automatic push failed after commit. The commit did not fail."
        } else if i.phase == crate::queue::QueuePhase::Committing
            && error.contains("git commit failed")
        {
            "Commit failed during task delivery."
        } else {
            "Task delivery failure"
        };
        let _ = writeln!(
            out,
            "{stage} {} {:?} phase {:?} destination {:?}\nError {}\nConflicts {:?}\nRehearsal {:?} Resolution {:?}",
            i.id,
            i.status,
            i.phase,
            i.kind,
            i.error.as_deref().unwrap_or("[unavailable]"),
            i.ai_conflict_recovery_conflicted_paths,
            i.task_delivery_rehearsal
                .as_ref()
                .and_then(|r| r.failure_reason.as_ref()),
            i.conflict_resolution
                .as_ref()
                .and_then(|r| r.failure_reason.as_ref())
        );
    }
    let _ = writeln!(
        out,
        "Recovery {}\nDependency {}",
        m.worktree_recovery_error
            .as_deref()
            .unwrap_or("[unavailable]"),
        m.dependency_blocker.as_deref().unwrap_or("[unavailable]")
    );
    if let Some(id) = Origin::workflow(m).and_then(|o| o.blocker) {
        match ArtifactStore::open(base, id).and_then(|s| s.read_metadata()) {
            Ok(b) if b.id == id && b.target == m.target => {
                let _ = writeln!(
                    out,
                    "Direct blocker {id} {:?} error {}",
                    b.status,
                    failed_step(&b)
                        .and_then(|s| s.error.as_ref())
                        .or(b.worktree_recovery_error.as_ref())
                        .map_or("[unavailable]", String::as_str)
                );
                if let Ok(items) = QueueStore::new(base.to_owned()).list_items()
                    && let Some(q) = items
                        .iter()
                        .filter(|i| owner(i) == Some(id))
                        .max_by_key(|i| i.completed_at.unwrap_or(i.updated_at))
                {
                    let _ = writeln!(
                        out,
                        "Blocker delivery {:?} {}",
                        q.status,
                        q.error.as_deref().unwrap_or("[unavailable]")
                    );
                }
            }
            _ => out.push_str("Direct blocker [unavailable]\n"),
        }
    }
    let _ = writeln!(out, "Goal {}", excerpt(&m.prompt, 4000));
    if let Some(s) = failed_step(m).or_else(|| m.steps.iter().rev().find(|s| s.attempts > 0)) {
        let e = m.step_executions.iter().rev().find(|e| e.step_id == s.id);
        let _ = writeln!(
            out,
            "Step {} {:?} execution {:?} attempt {} harness {:?} model {:?}\nError {}",
            s.id,
            s.status,
            e.map(|e| e.sequence),
            e.map_or(s.attempts, |e| e.attempt),
            s.harness,
            s.latest_harness_invocation
                .as_ref()
                .and_then(|i| i.requested_model.as_ref()),
            s.error.as_deref().unwrap_or("[unavailable]")
        );
        if let Ok(store) = ArtifactStore::open(base, m.id) {
            if let Ok(value) = store.read_artifact(&s.id)
                && let Ok(tests) =
                    serde_json::from_value::<crate::workflows::types::RunTestsResult>(value)
            {
                for c in tests.commands.iter().filter(|c| !c.success) {
                    let _ = writeln!(
                        out,
                        "Failed command {:?} exit code {:?} {}",
                        crate::log_redaction::redact_command_args(&c.command),
                        c.status_code,
                        excerpt(&c.stderr, 1000)
                    );
                }
            }
            let (stdout, stderr) = store.read_log_tails(&s.id).unwrap_or_default();
            let _ = writeln!(
                out,
                "stderr tail {}\nstdout tail {}",
                log_excerpt(&stderr),
                log_excerpt(&stdout)
            );
        }
    } else {
        out.push_str("Step and logs [unavailable]\n");
    }
    if let Some(i) = item {
        let path = QueueStore::new(base.to_owned()).log_path(i.id);
        let logs =
            crate::harness_output::read_utf8_lossy_tail(&path, 64 * 1024).unwrap_or_default();
        let _ = writeln!(out, "Queue log {}", log_excerpt(&logs));
    }
    excerpt(&out, 24000)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn why_omits_patch_output() {
        for patch in [
            "diff --git a/a b/a",
            "--- a/a",
            "@@ -1 +1 @@",
            "*** Begin Patch",
        ] {
            assert!(!log_excerpt(&format!("output{patch}\n-old\n+new")).contains("+new"));
        }
        assert_eq!(log_excerpt("compiler error"), "compiler error");
    }

    #[test]
    fn why_unicode_budget_and_log_tail() {
        let text = format!("{} token=verysecretvalue end", "界".repeat(25000));
        let snapshot = excerpt(&text, 24000);
        assert_eq!(snapshot.chars().count(), 24000);
        assert!(snapshot.ends_with("[truncated]"));
        let tail = log_excerpt(&text);
        assert!(tail.ends_with("end"));
        assert!(!tail.contains("verysecretvalue"));
    }
}
