use super::*;

const BACKLOG_DETAIL_TITLE_DISPLAY_WIDTH: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TabOpenMode {
    Preview,
    Permanent,
}

impl TabOpenMode {
    pub(super) fn sidebar(double_click: bool) -> Self {
        if double_click {
            Self::Permanent
        } else {
            Self::Preview
        }
    }
}

#[derive(Debug)]
pub(super) struct MainTab {
    pub(super) preview: bool,
    pub(super) id: u64,
    pub(super) kind: MainTabKind,
}

#[derive(Debug)]
pub(super) enum MainTabKind {
    Core(MainView),
    File(FileTab),
    BacklogDetail(BacklogDetailTab),
    GitDiff(GitDiffTab),
    Task(TaskTab),
    ActiveTask(ActiveTaskTab),
    CodexSession(Box<CodexSessionTab>),
    Process(Box<ProcessTab>),
}

#[derive(Debug, Clone)]
pub(super) struct FileTab {
    pub(super) link_origin: Option<u64>,
    // Task, step and document relative to its verified root, even after pool reuse.
    pub(super) link_task: Option<(Uuid, String, Utf8PathBuf)>,
    pub(super) path: Utf8PathBuf,
    pub(super) title: String,
    pub(super) content: FileContent,
    pub(super) layout: Box<FileLayout>,
    pub(super) session_preview: Option<std::sync::Arc<tasks::ArtifactPreviewSource>>,
    pub(super) transcript_max_scroll: Option<usize>,
    pub(super) view_mode: FileViewMode,
    pub(super) scroll: usize,
    pub(super) horizontal_scroll: usize,
    pub(super) markdown_preview_cache: Option<MarkdownPreviewCache>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FileViewMode {
    Source,
    Preview,
}

#[derive(Debug, Clone)]
pub(super) enum FileContent {
    Text(Vec<String>),
    Large(std::sync::Arc<Vec<String>>),
    Binary,
    TooLarge(u64),
    Unreadable(String),
}

#[derive(Debug, Clone)]
pub(super) struct BacklogDetailTab {
    pub(super) item_id: Uuid,
    pub(super) title: String,
    pub(super) scroll: usize,
    pub(super) markdown_preview_cache: Option<MarkdownPreviewCache>,
}

#[derive(Debug, Clone)]
pub(super) struct TaskTab {
    pub(super) task_id: Uuid,
    pub(super) output: TaskOutputViewState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TaskOutputFocus {
    List,
    Content,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TaskOutputSelectionKey {
    Folder { key: String },
    File { path: String },
    LiveTranscript { step_id: String },
}

#[derive(Debug, Clone)]
pub(super) struct TaskOutputViewState {
    pub(super) history: Option<HistoryPosition>,
    pub(super) focus: TaskOutputFocus,
    pub(super) selected: usize,
    pub(super) selected_key: Option<TaskOutputSelectionKey>,
    pub(super) content_scroll: usize,
    pub(super) transcript_scroll: usize,
    pub(super) expanded_folders: BTreeSet<String>,
}

impl TaskOutputViewState {
    pub(super) fn saved_default() -> Self {
        Self {
            focus: TaskOutputFocus::Content,
            selected: 0,
            history: None,
            selected_key: None,
            content_scroll: 0,
            transcript_scroll: 0,
            expanded_folders: BTreeSet::new(),
        }
    }

    pub(super) fn active_default() -> Self {
        Self {
            selected: 1,
            ..Self::saved_default()
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct ActiveTaskTab {
    pub(super) task_key: Option<TaskKey>,
    pub(super) workflow_id: String,
    pub(super) task_id: Option<Uuid>,
    pub(super) selected_step: usize,
    pub(super) output: TaskOutputViewState,
    pub(super) output_selection_locked: bool,
    pub(super) follow_tail: bool,
}

impl MainTab {
    pub(super) fn new(id: u64, kind: MainTabKind) -> Self {
        Self {
            id,
            kind,
            preview: false,
        }
    }

    pub(super) fn title(&self) -> String {
        match &self.kind {
            MainTabKind::Core(view) => view.title().to_owned(),
            MainTabKind::File(file) => file.title.clone(),
            MainTabKind::BacklogDetail(detail) => backlog_detail_tab_label(&detail.title),
            MainTabKind::GitDiff(diff) => diff.title.clone(),
            MainTabKind::Task(run) => format!("Artifacts: {}", short_task_id(run.task_id)),
            MainTabKind::ActiveTask(run) => run.task_id.map_or_else(
                || format!("Running: {}", task_title_display(&run.workflow_id)),
                |id| format!("Task: {}", short_task_id(id)),
            ),
            MainTabKind::CodexSession(tab) => tab.title.clone(),
            MainTabKind::Process(tab) => tab.title.clone(),
        }
    }
}

pub(super) fn backlog_detail_tab_label(title: &str) -> String {
    format!(
        "Backlog: {}",
        truncate_display_width(title, BACKLOG_DETAIL_TITLE_DISPLAY_WIDTH)
    )
}
