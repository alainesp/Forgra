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

#[allow(dead_code)]
pub(super) fn terminal_title_counts(tasks: &[RecentTask]) -> TerminalTitleCounts {
    terminal_title_counts_with_live(tasks, &BTreeSet::new(), 0, 0)
}

#[allow(dead_code)]
pub(super) fn terminal_title_counts_with_starting(
    tasks: &[RecentTask],
    starting_task_ids: &BTreeSet<Uuid>,
    unprojected_starting: usize,
) -> TerminalTitleCounts {
    terminal_title_counts_with_live(tasks, starting_task_ids, unprojected_starting, 0)
}

pub(super) fn terminal_title_counts_with_live(
    tasks: &[RecentTask],
    live_running_task_ids: &BTreeSet<Uuid>,
    unprojected_running: usize,
    running_chats: usize,
) -> TerminalTitleCounts {
    let mut counts = TerminalTitleCounts::default();
    for task in tasks {
        if !matches!(task.metadata.kind, TaskKind::Workflow) {
            continue;
        }
        if live_running_task_ids.contains(&task.metadata.id) {
            counts.running += 1;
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
    counts.running += unprojected_running + running_chats;
    counts
}

pub(super) fn write_terminal_title(writer: &mut impl Write, title: &str) -> Result<()> {
    execute!(writer, SetTitle(title)).context("set terminal title")
}

#[derive(Debug, Default)]
pub(super) struct TerminalTitleEmitter {
    last_attempted: Option<TerminalTitleCounts>,
}

impl TerminalTitleEmitter {
    pub(super) fn sync(
        &mut self,
        counts: TerminalTitleCounts,
        mut write: impl FnMut(&str) -> Result<()>,
    ) -> Result<()> {
        if self.last_attempted == Some(counts) {
            return Ok(());
        }
        self.last_attempted = Some(counts);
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
    fn starting_tasks_count_as_running_and_keep_blocked_restore_visible() {
        use crate::artifacts::BlockedWorktreeRecovery;
        let queued = recent_task(TaskStatus::Queued, TaskKind::Workflow);
        let waiting = recent_task(TaskStatus::WaitingForDependencies, TaskKind::Workflow);
        let blocked = recent_task(TaskStatus::Blocked, TaskKind::Workflow);
        let mut restoring = recent_task(TaskStatus::Blocked, TaskKind::Workflow);
        restoring.metadata.worktree_recovery = Some(BlockedWorktreeRecovery {
            folder: Utf8PathBuf::from("/tmp/recovery"),
            steps: Vec::new(),
            pending_release: None,
            release_step: None,
            restore_step: None,
            restore_in_progress: true,
        });
        let tasks = vec![queued, waiting, blocked, restoring];

        assert_eq!(
            format_terminal_title(terminal_title_counts_with_starting(
                &tasks,
                &BTreeSet::new(),
                0,
            )),
            "Forgra \u{2014} 2 queued"
        );

        let starting = BTreeSet::from([tasks[0].metadata.id, tasks[3].metadata.id]);
        assert_eq!(
            format_terminal_title(terminal_title_counts_with_starting(&tasks, &starting, 1,)),
            "Forgra \u{2014} 3 running, 1 queued"
        );

        let restoring_only = BTreeSet::from([tasks[3].metadata.id]);
        assert_eq!(
            format_terminal_title(terminal_title_counts_with_starting(
                &tasks,
                &restoring_only,
                0,
            )),
            "Forgra \u{2014} 1 running, 2 queued"
        );
        assert_ne!(
            format_terminal_title(terminal_title_counts_with_starting(
                &tasks,
                &restoring_only,
                0,
            )),
            INITIAL_TERMINAL_TITLE
        );
    }

    #[test]
    fn live_counts_include_running_chats_without_affecting_queued() {
        assert_eq!(
            terminal_title_counts_with_live(&[], &BTreeSet::new(), 0, 2),
            counts(2, 0)
        );
        assert_eq!(
            format_terminal_title(terminal_title_counts_with_live(&[], &BTreeSet::new(), 0, 2)),
            "Forgra \u{2014} 2 running"
        );

        let running_wf = recent_task(TaskStatus::Running, TaskKind::Workflow);
        let starting_wf = recent_task(TaskStatus::Queued, TaskKind::Workflow);
        let queued_wf = recent_task(TaskStatus::Queued, TaskKind::Workflow);
        let waiting_wf = recent_task(TaskStatus::WaitingForDependencies, TaskKind::Workflow);
        let group_running = recent_task(
            TaskStatus::Running,
            TaskKind::SubtaskGroup {
                title: "group".to_owned(),
            },
        );
        let group_queued = recent_task(
            TaskStatus::Queued,
            TaskKind::SubtaskGroup {
                title: "queued group".to_owned(),
            },
        );
        let live_ids = BTreeSet::from([starting_wf.metadata.id, group_running.metadata.id]);
        let tasks = vec![
            running_wf,
            starting_wf,
            queued_wf,
            waiting_wf,
            group_running,
            group_queued,
        ];

        assert_eq!(
            terminal_title_counts_with_live(&tasks, &live_ids, 1, 3),
            counts(6, 2)
        );
        assert_eq!(
            format_terminal_title(terminal_title_counts_with_live(&tasks, &live_ids, 1, 3)),
            "Forgra \u{2014} 6 running, 2 queued"
        );
    }

    #[test]
    fn fresh_emitter_writes_initial_idle_title_once() {
        let mut emitter = TerminalTitleEmitter::default();
        let mut written = Vec::new();
        let mut write = |title: &str| -> Result<()> {
            written.push(title.to_owned());
            Ok(())
        };

        emitter.sync(counts(0, 0), &mut write).unwrap();
        emitter.sync(counts(0, 0), &mut write).unwrap();

        assert_eq!(written, vec!["Forgra"]);
    }

    #[test]
    fn fresh_emitter_writes_nonzero_title_without_intermediate_idle_title() {
        let mut emitter = TerminalTitleEmitter::default();
        let mut written = Vec::new();

        emitter
            .sync(counts(2, 0), |title| {
                written.push(title.to_owned());
                Ok(())
            })
            .unwrap();

        assert_eq!(written, vec!["Forgra \u{2014} 2 running"]);
    }

    #[test]
    fn emitter_skips_duplicates_and_writes_count_transitions() {
        let mut emitter = TerminalTitleEmitter::default();
        let mut written = Vec::new();
        let mut write = |title: &str| -> Result<()> {
            written.push(title.to_owned());
            Ok(())
        };

        for next_counts in [
            counts(0, 0),
            counts(0, 0),
            counts(2, 0),
            counts(2, 0),
            counts(2, 3),
            counts(2, 3),
            counts(0, 3),
            counts(0, 3),
            counts(0, 0),
            counts(0, 0),
        ] {
            emitter.sync(next_counts, &mut write).unwrap();
        }

        assert_eq!(
            written,
            vec![
                "Forgra",
                "Forgra \u{2014} 2 running",
                "Forgra \u{2014} 2 running, 3 queued",
                "Forgra \u{2014} 3 queued",
                "Forgra",
            ]
        );
    }

    #[test]
    fn emitter_caches_failed_attempts_until_counts_change() {
        let idle = counts(0, 0);
        let running = counts(1, 0);
        for (initial, changed) in [(idle, running), (running, idle)] {
            let mut emitter = TerminalTitleEmitter::default();
            let mut attempts = 0;
            let result = emitter.sync(initial, |_| {
                attempts += 1;
                Err(anyhow!("terminal title unsupported"))
            });
            assert!(result.is_err());
            emitter
                .sync(initial, |_| panic!("must not retry identical counts"))
                .unwrap();
            emitter
                .sync(changed, |_| {
                    attempts += 1;
                    Ok(())
                })
                .unwrap();
            assert_eq!(attempts, 2);
        }
    }
}
