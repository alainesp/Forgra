use super::*;

pub(super) fn main_view_id(view: MainView) -> &'static str {
    match view {
        MainView::Dashboard => "dashboard",
        MainView::ArchivedTasks => "archived_tasks",
        MainView::Charts => "charts",
        MainView::Queue => "queue",
        MainView::Doctor => "doctor",
        MainView::Settings => "settings",
    }
}

pub(super) fn parse_main_view_id(id: &str) -> Option<MainView> {
    match id {
        "dashboard" => Some(MainView::Dashboard),
        "archived_tasks" => Some(MainView::ArchivedTasks),
        "charts" => Some(MainView::Charts),
        "queue" => Some(MainView::Queue),
        "doctor" => Some(MainView::Doctor),
        "settings" => Some(MainView::Settings),
        _ => None,
    }
}

pub(super) fn side_panel_id(panel: SidePanel) -> &'static str {
    match panel {
        SidePanel::Explorer => "explorer",
        SidePanel::Git => "git",
        SidePanel::Backlog => "backlog",
    }
}

pub(super) fn parse_side_panel_id(id: &str) -> Option<SidePanel> {
    match id {
        "explorer" => Some(SidePanel::Explorer),
        "git" => Some(SidePanel::Git),
        "backlog" => Some(SidePanel::Backlog),
        _ => None,
    }
}

pub(super) fn focus_pane_id(focus: FocusPane) -> &'static str {
    match focus {
        FocusPane::Side => "side",
        FocusPane::Main => "main",
        FocusPane::Composer => "composer",
    }
}

pub(super) fn parse_focus_pane_id(id: &str) -> Option<FocusPane> {
    match id {
        "side" => Some(FocusPane::Side),
        "main" => Some(FocusPane::Main),
        "composer" => Some(FocusPane::Composer),
        _ => None,
    }
}

pub(super) fn file_view_mode_id(mode: FileViewMode) -> &'static str {
    match mode {
        FileViewMode::Source => "source",
        FileViewMode::Preview => "preview",
    }
}

pub(super) fn parse_file_view_mode_id(id: &str) -> Option<FileViewMode> {
    match id {
        "source" => Some(FileViewMode::Source),
        "preview" => Some(FileViewMode::Preview),
        _ => None,
    }
}

pub(super) fn task_output_focus_id(focus: TaskOutputFocus) -> &'static str {
    match focus {
        TaskOutputFocus::List => "list",
        TaskOutputFocus::Content => "content",
    }
}

pub(super) fn parse_task_output_focus_id(id: &str) -> Option<TaskOutputFocus> {
    match id {
        "list" => Some(TaskOutputFocus::List),
        "content" => Some(TaskOutputFocus::Content),
        _ => None,
    }
}

pub(super) fn pane_axis_id(axis: PaneAxis) -> &'static str {
    match axis {
        PaneAxis::Horizontal => "horizontal",
        PaneAxis::Vertical => "vertical",
    }
}

pub(super) fn parse_pane_axis_id(id: &str) -> Option<PaneAxis> {
    match id {
        "horizontal" => Some(PaneAxis::Horizontal),
        "vertical" => Some(PaneAxis::Vertical),
        _ => None,
    }
}

pub(super) fn git_panel_focus_id(focus: GitPanelFocus) -> &'static str {
    match focus {
        GitPanelFocus::Status => "status",
        GitPanelFocus::History => "history",
    }
}

pub(super) fn parse_git_panel_focus_id(id: &str) -> Option<GitPanelFocus> {
    match id {
        "status" => Some(GitPanelFocus::Status),
        "history" => Some(GitPanelFocus::History),
        _ => None,
    }
}

pub(super) fn git_file_status_id(status: GitFileStatus) -> &'static str {
    match status {
        GitFileStatus::Staged => "staged",
        GitFileStatus::Unstaged => "unstaged",
        GitFileStatus::Untracked => "untracked",
        GitFileStatus::Renamed => "renamed",
        GitFileStatus::Deleted => "deleted",
        GitFileStatus::Conflict => "conflict",
    }
}

pub(super) fn parse_git_file_status_id(id: &str) -> Option<GitFileStatus> {
    match id {
        "staged" => Some(GitFileStatus::Staged),
        "unstaged" => Some(GitFileStatus::Unstaged),
        "untracked" => Some(GitFileStatus::Untracked),
        "renamed" => Some(GitFileStatus::Renamed),
        "deleted" => Some(GitFileStatus::Deleted),
        "conflict" => Some(GitFileStatus::Conflict),
        _ => None,
    }
}

pub(super) fn git_commit_file_status_id(status: GitCommitFileStatus) -> &'static str {
    match status {
        GitCommitFileStatus::Added => "added",
        GitCommitFileStatus::Modified => "modified",
        GitCommitFileStatus::Deleted => "deleted",
        GitCommitFileStatus::Renamed => "renamed",
    }
}

pub(super) fn parse_git_commit_file_status_id(id: &str) -> Option<GitCommitFileStatus> {
    match id {
        "added" => Some(GitCommitFileStatus::Added),
        "modified" => Some(GitCommitFileStatus::Modified),
        "deleted" => Some(GitCommitFileStatus::Deleted),
        "renamed" => Some(GitCommitFileStatus::Renamed),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_view_and_status_ids_round_trip() {
        assert_eq!(main_view_id(MainView::ArchivedTasks), "archived_tasks");
        assert_eq!(
            parse_main_view_id("archived_tasks"),
            Some(MainView::ArchivedTasks)
        );
        assert_eq!(git_file_status_id(GitFileStatus::Conflict), "conflict");
        assert_eq!(
            parse_git_file_status_id("conflict"),
            Some(GitFileStatus::Conflict)
        );
    }

    #[test]
    fn pruned_workspace_state_aliases_do_not_parse() {
        assert_eq!(parse_main_view_id("archived"), None);
        assert_eq!(parse_main_view_id("archived_runs"), None);
        assert_eq!(parse_main_view_id("recent_runs"), None);
        assert_eq!(parse_git_file_status_id("conflicts"), None);
    }
}
