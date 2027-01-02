use super::ids::{
    file_view_mode_id, git_commit_file_status_id, git_file_status_id, main_view_id,
    parse_file_view_mode_id, parse_git_commit_file_status_id, parse_git_file_status_id,
    parse_main_view_id, parse_task_output_focus_id, task_output_focus_id,
};
use super::paths::{path_for_state, restored_file_path_from_state};
use super::*;

use crate::path_containment::ContainmentRoots;
use camino::Utf8Path;

pub(super) fn workspace_tab_state(tab: &MainTab, app: &TuiApp) -> Option<WorkspaceTabState> {
    if tab.preview {
        return None;
    }
    let kind = match &tab.kind {
        MainTabKind::Core(view) => WorkspaceTabKindState::Core {
            view: main_view_id(*view).to_owned(),
        },
        MainTabKind::File(file) if file.link_origin.is_some() => return None,
        MainTabKind::File(file) => WorkspaceTabKindState::File {
            path: path_for_state(&file.path, &app.state_dir),
            view_mode: Some(file_view_mode_id(file.view_mode).to_owned()),
            scroll: file.scroll,
            horizontal_scroll: file.horizontal_scroll,
        },
        MainTabKind::BacklogDetail(detail) => WorkspaceTabKindState::BacklogDetail {
            item_id: detail.item_id,
            scroll: detail.scroll,
        },
        MainTabKind::GitDiff(diff) => {
            if matches!(
                diff.target,
                GitDiffTarget::AgentWorktree(_) | GitDiffTarget::Saved(_)
            ) || matches!(&diff.target,GitDiffTarget::Worktree(e) if e.path.ends_with('/'))
            {
                return None;
            }
            WorkspaceTabKindState::GitDiff {
                target: workspace_git_diff_target(&diff.target),
                layout_mode: diff.layout_mode.id().to_owned(),
                collapse_unchanged: diff.collapse_unchanged,
                cursor_anchor: diff.cursor_anchor.clone(),
                viewport_anchor: diff.viewport_anchor.clone(),
            }
        }
        MainTabKind::Task(run) => {
            let selected_output_key = run
                .output
                .selected_key
                .as_ref()
                .map(|key| match key {
                    TaskOutputSelectionKey::Folder { key } => {
                        WorkspaceTaskOutputSelectionKey::Folder { key: key.clone() }
                    }
                    TaskOutputSelectionKey::File { path } => {
                        WorkspaceTaskOutputSelectionKey::File { path: path.clone() }
                    }
                    TaskOutputSelectionKey::LiveTranscript { step_id } => {
                        WorkspaceTaskOutputSelectionKey::LiveTranscript {
                            step_id: step_id.clone(),
                        }
                    }
                })
                .or_else(|| {
                    app.task_dashboard_projection
                        .snapshot()
                        .tab_output_entries
                        .get(&tab.id)?
                        .get(run.output.selected)
                        .map(workspace_task_output_selection_key)
                });
            WorkspaceTabKindState::Task {
                task_id: run.task_id,
                scroll: run.output.transcript_scroll,
                output_scroll: run.output.content_scroll,
                output_focus: Some(task_output_focus_id(run.output.focus).to_owned()),
                selected_output: run.output.selected,
                selected_output_key,
                history: run.output.history,
                expanded_output_steps: run.output.expanded_folders.clone(),
            }
        }
        MainTabKind::CodexSession(chat) => {
            if chat.is_draft || app.pane_tree.pane_for_tab(tab.id).is_none() {
                return None;
            }
            let record = app
                .interactive_sessions
                .iter()
                .find(|r| r.id == chat.session_id)?;
            let (scroll, follow_tail, section) = if chat.follow_tail {
                (0, true, None)
            } else {
                (
                    chat.scroll,
                    false,
                    app.transcript_fold_states
                        .get(&tab.id)
                        .and_then(|state| state.section),
                )
            };
            if let Some(key) = chat.ask {
                WorkspaceTabKindState::Ask {
                    task_id: key.task,
                    sequence: key.sequence,
                    scroll,
                    follow_tail,
                    section,
                }
            } else {
                let saved_fork = record.harness == InteractiveHarness::OpenCode
                    && record.linked_session.is_some()
                    && chat.has_saved_thread();
                let provisional = !saved_fork
                    && record.turns.len() <= 1
                    && (chat.pending_first_send.is_some()
                        || (record.status == InteractiveSessionStatus::Running
                            && record
                                .turns
                                .first()
                                .and_then(|t| t.acp_launch.as_ref())
                                .and_then(|launch| launch.submitted)
                                == Some(false)));
                if record.empty_review || provisional {
                    return None;
                }
                WorkspaceTabKindState::Chat {
                    session_id: chat.session_id,
                    scroll,
                    follow_tail,
                    section,
                }
            }
        }
        MainTabKind::UiPreview(tab) => {
            if !matches!(tab.status, UiPreviewTabStatus::Ready(_)) {
                return None;
            }
            WorkspaceTabKindState::UiPreview {
                preview_id: tab.preview_id,
                selected_change: tab.selected_change,
                zoom: Some(tab.zoom.id().to_owned()),
            }
        }
        MainTabKind::ActiveTask(_) | MainTabKind::Process(_) => {
            return None;
        }
    };
    Some(WorkspaceTabState { id: tab.id, kind })
}

pub(super) fn main_tab_from_state(
    saved: &WorkspaceTabState,
    context: &WorkspaceRestoreContext<'_>,
) -> Option<MainTab> {
    let kind = match &saved.kind {
        WorkspaceTabKindState::Chat { .. } | WorkspaceTabKindState::Ask { .. } => return None,
        WorkspaceTabKindState::Core { view } => {
            MainTabKind::Core(parse_main_view_id(view.as_str())?)
        }
        WorkspaceTabKindState::File {
            path,
            view_mode,
            scroll,
            horizontal_scroll,
        } => {
            let path = restored_file_path_from_state(path, context.state_dir)?;
            let mut file = read_only_file_tab(context.base_dir, path, *scroll, *horizontal_scroll);
            if let Some(saved_view_mode) = view_mode.as_deref().and_then(parse_file_view_mode_id) {
                file.view_mode = saved_view_mode;
            }
            MainTabKind::File(file)
        }
        WorkspaceTabKindState::BacklogDetail { item_id, scroll } => {
            let item = context
                .backlog_items
                .iter()
                .find(|item| item.id == *item_id)?;
            MainTabKind::BacklogDetail(BacklogDetailTab::new(*item_id, item.title.clone(), *scroll))
        }
        WorkspaceTabKindState::UiPreview {
            preview_id,
            selected_change,
            zoom,
        } => {
            let mut tab = UiPreviewTab::restoring(
                *preview_id,
                crate::ui_preview_store::UiPreviewSourceSpec::CurrentChanges {
                    repo_root: context.git_base_dir.to_owned(),
                    custom_instructions: None,
                },
            );
            tab.selected_change = *selected_change;
            if let Some(zoom) = zoom.as_deref().and_then(UiPreviewZoom::from_id) {
                tab.zoom = zoom;
            }
            MainTabKind::UiPreview(Box::new(tab))
        }
        WorkspaceTabKindState::GitDiff {
            target,
            layout_mode,
            collapse_unchanged,
            cursor_anchor,
            viewport_anchor,
        } => {
            let target = git_diff_target_from_state(target, context.git_base_dir)?;
            let mut diff = build_git_diff_tab(target);
            restore_git_diff_tab_position(
                &mut diff,
                GitDiffLayoutMode::from_id(layout_mode)?,
                *collapse_unchanged,
                cursor_anchor.clone(),
                viewport_anchor.clone(),
            );
            MainTabKind::GitDiff(diff)
        }
        WorkspaceTabKindState::Task {
            task_id,
            scroll,
            output_scroll,
            output_focus,
            selected_output,
            selected_output_key,
            expanded_output_steps,
            history,
        } => {
            let mut expanded_output_steps = expanded_output_steps.clone();
            expanded_output_steps.retain(|key| key != "history" && !key.starts_with("model:"));
            let mut selected_output_key = selected_output_key.clone();
            let mut history = *history;
            if let Some(WorkspaceTaskOutputSelectionKey::Folder { key }) = &mut selected_output_key
                && let Some(sequence) = key.strip_prefix("model:")
            {
                history = sequence.parse().ok().map(|selected| HistoryPosition {
                    selected,
                    top: selected,
                    line: 0,
                    column: 0,
                });
                *key = "history".into();
            }
            let mut selected_output = *selected_output;
            if let Some(recent) = context
                .recent_tasks
                .iter()
                .find(|run| run.metadata.id == *task_id)
            {
                let entries = task_output_entries(recent, &expanded_output_steps);
                if let Some(key) = &selected_output_key {
                    selected_output =
                        selected_output_for_workspace_key(&entries, key).unwrap_or(selected_output);
                }
                selected_output = selected_output.min(entries.len().saturating_sub(1));
            } else if ArtifactStore::open(context.state_dir, *task_id)
                .is_err_and(|error| error.is::<crate::artifacts::UnsupportedRecord>())
            {
                return None;
            }
            MainTabKind::Task(TaskTab {
                task_id: *task_id,
                output: TaskOutputViewState {
                    focus: output_focus
                        .as_deref()
                        .and_then(parse_task_output_focus_id)
                        .unwrap_or(TaskOutputFocus::Content),
                    selected: selected_output,
                    selected_key: selected_output_key
                        .as_ref()
                        .map(task_output_selection_key_from_workspace),
                    content_scroll: *output_scroll,
                    transcript_scroll: *scroll,
                    expanded_folders: expanded_output_steps,
                    history,
                },
            })
        }
    };
    Some(MainTab::new(saved.id, kind))
}

pub(super) fn restored_main_view(tabs: &[MainTab], active_tab: usize) -> MainView {
    match tabs.get(active_tab).map(|tab| &tab.kind) {
        Some(MainTabKind::Core(view)) => *view,
        Some(MainTabKind::Task(_) | MainTabKind::ActiveTask(_)) => MainView::Dashboard,
        _ => MainView::Dashboard,
    }
}

fn workspace_git_diff_target(target: &GitDiffTarget) -> WorkspaceGitDiffTargetState {
    match target {
        GitDiffTarget::Worktree(entry) => WorkspaceGitDiffTargetState::Worktree {
            path: entry.path.clone(),
            old_path: entry.old_path.clone(),
            status: git_file_status_id(entry.status).to_owned(),
        },
        GitDiffTarget::CommitFile(file) => WorkspaceGitDiffTargetState::CommitFile {
            commit: file.commit.clone(),
            short_commit: file.short_commit.clone(),
            parent: file.parent.clone(),
            parent_short: file.parent_short.clone(),
            path: file.path.clone(),
            old_path: file.old_path.clone(),
            status: git_commit_file_status_id(file.status).to_owned(),
        },
        GitDiffTarget::Saved(_) | GitDiffTarget::AgentWorktree(_) => {
            unreachable!("agent worktree diff tabs are transient and not persisted")
        }
    }
}

fn git_diff_target_from_state(
    state: &WorkspaceGitDiffTargetState,
    git_base_dir: &Utf8Path,
) -> Option<GitDiffTarget> {
    let roots = ContainmentRoots::from_existing_dirs([(git_base_dir, "git repository")]).ok()?;
    match state {
        WorkspaceGitDiffTargetState::Worktree {
            path,
            old_path,
            status,
        } => Some(GitDiffTarget::Worktree(GitChangeEntry {
            path: restored_git_diff_path_from_state(&roots, git_base_dir, path, "git diff path")?,
            old_path: restored_git_diff_optional_path_from_state(
                &roots,
                git_base_dir,
                old_path.as_deref(),
                "git diff old path",
            )?,
            status: parse_git_file_status_id(status)?,
        })),
        WorkspaceGitDiffTargetState::CommitFile {
            commit,
            short_commit,
            parent,
            parent_short,
            path,
            old_path,
            status,
        } => Some(GitDiffTarget::CommitFile(Box::new(GitCommitFile {
            commit: commit.clone(),
            short_commit: short_commit.clone(),
            parent: parent.clone(),
            parent_short: parent_short.clone(),
            path: restored_git_diff_path_from_state(&roots, git_base_dir, path, "git diff path")?,
            old_path: restored_git_diff_optional_path_from_state(
                &roots,
                git_base_dir,
                old_path.as_deref(),
                "git diff old path",
            )?,
            status: parse_git_commit_file_status_id(status)?,
        }))),
    }
}

fn restored_git_diff_optional_path_from_state(
    roots: &ContainmentRoots,
    git_base_dir: &Utf8Path,
    path: Option<&str>,
    label: &str,
) -> Option<Option<String>> {
    match path {
        Some(path) => Some(Some(restored_git_diff_path_from_state(
            roots,
            git_base_dir,
            path,
            label,
        )?)),
        None => Some(None),
    }
}

fn restored_git_diff_path_from_state(
    roots: &ContainmentRoots,
    git_base_dir: &Utf8Path,
    path: &str,
    label: &str,
) -> Option<String> {
    let normalized = normalized_git_object_path(path).ok()?;
    roots
        .resolve_exact_relative_or_missing(git_base_dir, Utf8Path::new(&normalized), label)
        .ok()?;
    Some(normalized)
}

fn workspace_task_output_selection_key(entry: &TaskOutputEntry) -> WorkspaceTaskOutputSelectionKey {
    match entry {
        TaskOutputEntry::History => WorkspaceTaskOutputSelectionKey::Folder {
            key: "history".into(),
        },
        TaskOutputEntry::Folder { key, .. } => {
            WorkspaceTaskOutputSelectionKey::Folder { key: key.clone() }
        }
        TaskOutputEntry::File { path, .. } => {
            WorkspaceTaskOutputSelectionKey::File { path: path.clone() }
        }
        TaskOutputEntry::LiveTranscript { step_id, .. } => {
            WorkspaceTaskOutputSelectionKey::LiveTranscript {
                step_id: step_id.clone(),
            }
        }
    }
}

fn selected_output_for_workspace_key(
    entries: &[TaskOutputEntry],
    key: &WorkspaceTaskOutputSelectionKey,
) -> Option<usize> {
    entries
        .iter()
        .position(|entry| workspace_task_output_selection_key_matches(entry, key))
}

fn task_output_selection_key_from_workspace(
    key: &WorkspaceTaskOutputSelectionKey,
) -> TaskOutputSelectionKey {
    match key {
        WorkspaceTaskOutputSelectionKey::Folder { key } => {
            TaskOutputSelectionKey::Folder { key: key.clone() }
        }
        WorkspaceTaskOutputSelectionKey::File { path } => {
            TaskOutputSelectionKey::File { path: path.clone() }
        }
        WorkspaceTaskOutputSelectionKey::LiveTranscript { step_id } => {
            TaskOutputSelectionKey::LiveTranscript {
                step_id: step_id.clone(),
            }
        }
    }
}

fn workspace_task_output_selection_key_matches(
    entry: &TaskOutputEntry,
    key: &WorkspaceTaskOutputSelectionKey,
) -> bool {
    match (entry, key) {
        (TaskOutputEntry::History, WorkspaceTaskOutputSelectionKey::Folder { key }) => {
            key == "history"
        }
        (
            TaskOutputEntry::Folder { key: entry_key, .. },
            WorkspaceTaskOutputSelectionKey::Folder { key },
        ) => entry_key == key,
        (
            TaskOutputEntry::File { path, .. },
            WorkspaceTaskOutputSelectionKey::File { path: key },
        ) => path == key,
        (
            TaskOutputEntry::LiveTranscript { step_id, .. },
            WorkspaceTaskOutputSelectionKey::LiveTranscript { step_id: key },
        ) => step_id == key,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::json;
    use uuid::Uuid;

    use super::*;

    #[test]
    fn workspace_state_rejects_legacy_task_tabs() {
        let task_id = Uuid::new_v4();
        assert!(
            serde_json::from_value::<WorkspaceTabState>(json!({
                "id": 1,
                "kind": "run",
                "run_id": task_id,
                "scroll": 12,
                "output_scroll": 3
            }))
            .is_err()
        );
    }

    #[test]
    fn workspace_state_serializes_task_tabs_and_output_keys() {
        let task_id = Uuid::new_v4();
        let tab = WorkspaceTabState {
            id: 1,
            kind: WorkspaceTabKindState::Task {
                task_id,
                scroll: 12,
                output_scroll: 3,
                output_focus: None,
                selected_output: 0,
                selected_output_key: Some(WorkspaceTaskOutputSelectionKey::Folder {
                    key: "tests".to_owned(),
                }),
                history: None,
                expanded_output_steps: BTreeSet::new(),
            },
        };

        let value = serde_json::to_value(tab).expect("task tab json");
        assert_eq!(value["kind"], "task");
        assert_eq!(value["task_id"], json!(task_id));
        assert!(value.get("run_id").is_none());
        assert_eq!(value["selected_output_key"]["kind"], "folder");
        assert_eq!(value["selected_output_key"]["key"], "tests");

        let live_transcript =
            serde_json::to_value(WorkspaceTaskOutputSelectionKey::LiveTranscript {
                step_id: "review".to_owned(),
            })
            .expect("live transcript output key json");
        assert_eq!(live_transcript["kind"], "live_transcript");
    }

    #[test]
    fn step_folder_output_selection_keys_do_not_deserialize() {
        assert!(
            serde_json::from_value::<WorkspaceTaskOutputSelectionKey>(json!({
                "kind": "step_folder",
                "step_id": "checks"
            }))
            .is_err()
        );
    }
}
