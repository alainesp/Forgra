use super::*;
use crossterm::terminal::SetTitle;

pub(super) const INITIAL_TERMINAL_TITLE: &str = "Forgra";
pub(super) const EMPTY_TERMINAL_TITLE: &str = "";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct TerminalTitleCounts {
    pub(super) running: usize,
    pub(super) queued: usize,
}

pub(super) fn format_terminal_title(counts: TerminalTitleCounts) -> String {
    match (counts.running, counts.queued) {
        (0, 0) => INITIAL_TERMINAL_TITLE.to_owned(),
        (running, 0) => format!("{INITIAL_TERMINAL_TITLE} \u{2014} {running} running"),
        (0, queued) => format!("{INITIAL_TERMINAL_TITLE} \u{2014} {queued} queued"),
        (running, queued) => {
            format!("{INITIAL_TERMINAL_TITLE} \u{2014} {running} running, {queued} queued")
        }
    }
}

pub(super) fn terminal_title_counts(tasks: &[RecentTask]) -> TerminalTitleCounts {
    let mut counts = TerminalTitleCounts::default();
    for task in tasks {
        if !matches!(task.metadata.kind, TaskKind::Workflow) {
            continue;
        }
        match task.metadata.status {
            TaskStatus::Running => counts.running += 1,
            TaskStatus::Queued | TaskStatus::WaitingForDependencies => counts.queued += 1,
            TaskStatus::Backlog
            | TaskStatus::WaitingForUser
            | TaskStatus::Blocked
            | TaskStatus::Stopped
            | TaskStatus::Failed
            | TaskStatus::CompletedPendingDelivery
            | TaskStatus::Completed => {}
        }
    }
    counts
}

pub(super) fn write_terminal_title(writer: &mut impl Write, title: &str) -> Result<()> {
    execute!(writer, SetTitle(title)).context("set terminal title")
}

#[derive(Debug)]
pub(super) struct TerminalTitleEmitter {
    last_attempted: TerminalTitleCounts,
}

impl TerminalTitleEmitter {
    pub(super) fn new(last_attempted: TerminalTitleCounts) -> Self {
        Self { last_attempted }
    }

    pub(super) fn sync(
        &mut self,
        counts: TerminalTitleCounts,
        mut write: impl FnMut(&str) -> Result<()>,
    ) -> Result<()> {
        if self.last_attempted == counts {
            return Ok(());
        }
        self.last_attempted = counts;
        let title = format_terminal_title(counts);
        write(&title)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recent_task(status: TaskStatus, kind: TaskKind) -> RecentTask {
        let root = Utf8PathBuf::from("/tmp/forgra-terminal-title");
        let mut metadata = TaskMetadata::new("default", root.clone(), None, kind, 1);
        metadata.status = status;
        RecentTask {
            metadata,
            task_dir: root,
        }
    }

    fn counts(running: usize, queued: usize) -> TerminalTitleCounts {
        TerminalTitleCounts { running, queued }
    }

    #[test]
    fn formats_idle_title() {
        assert_eq!(format_terminal_title(counts(0, 0)), "Forgra");
    }

    #[test]
    fn formats_running_only_title() {
        assert_eq!(
            format_terminal_title(counts(2, 0)),
            "Forgra \u{2014} 2 running"
        );
    }

    #[test]
    fn formats_queued_only_title() {
        assert_eq!(
            format_terminal_title(counts(0, 3)),
            "Forgra \u{2014} 3 queued"
        );
    }

    #[test]
    fn formats_running_and_queued_title() {
        assert_eq!(
            format_terminal_title(counts(2, 3)),
            "Forgra \u{2014} 2 running, 3 queued"
        );
    }

    #[test]
    fn counts_only_eligible_workflow_tasks() {
        let tasks = vec![
            recent_task(TaskStatus::Running, TaskKind::Workflow),
            recent_task(TaskStatus::Queued, TaskKind::Workflow),
            recent_task(TaskStatus::WaitingForDependencies, TaskKind::Workflow),
            recent_task(TaskStatus::Blocked, TaskKind::Workflow),
            recent_task(TaskStatus::WaitingForUser, TaskKind::Workflow),
            recent_task(TaskStatus::Backlog, TaskKind::Workflow),
            recent_task(TaskStatus::CompletedPendingDelivery, TaskKind::Workflow),
            recent_task(TaskStatus::Completed, TaskKind::Workflow),
            recent_task(TaskStatus::Stopped, TaskKind::Workflow),
            recent_task(TaskStatus::Failed, TaskKind::Workflow),
            // Aggregate parents never count, while their child workflow records do.
            recent_task(
                TaskStatus::Running,
                TaskKind::SubtaskGroup {
                    title: "parallel group".to_owned(),
                },
            ),
            recent_task(
                TaskStatus::Queued,
                TaskKind::SubtaskGroup {
                    title: "serial group".to_owned(),
                },
            ),
            recent_task(TaskStatus::Completed, TaskKind::Workflow),
        ];

        assert_eq!(
            format_terminal_title(terminal_title_counts(&tasks)),
            "Forgra \u{2014} 1 running, 2 queued"
        );
    }

    #[test]
    fn emitter_skips_duplicates_and_writes_count_transitions() {
        let mut emitter = TerminalTitleEmitter::new(counts(0, 0));
        let mut written = Vec::new();
        let mut write = |title: &str| -> Result<()> {
            written.push(title.to_owned());
            Ok(())
        };

        emitter.sync(counts(0, 0), &mut write).unwrap();
        emitter.sync(counts(2, 0), &mut write).unwrap();
        emitter.sync(counts(2, 0), &mut write).unwrap();
        emitter.sync(counts(2, 3), &mut write).unwrap();
        emitter.sync(counts(2, 3), &mut write).unwrap();
        emitter.sync(counts(0, 0), &mut write).unwrap();

        assert_eq!(
            written,
            vec![
                "Forgra \u{2014} 2 running",
                "Forgra \u{2014} 2 running, 3 queued",
                "Forgra",
            ]
        );
    }

    #[test]
    fn emitter_caches_failed_write_attempts() {
        let mut emitter = TerminalTitleEmitter::new(counts(0, 0));
        let mut attempts = 0;

        let result = emitter.sync(counts(1, 0), |_| {
            attempts += 1;
            Err(anyhow!("terminal title unsupported"))
        });
        assert!(result.is_err());
        emitter
            .sync(counts(1, 0), |_| {
                attempts += 1;
                Ok(())
            })
            .unwrap();

        assert_eq!(attempts, 1);
    }
}
