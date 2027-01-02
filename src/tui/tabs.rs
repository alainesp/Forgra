use super::*;

const BACKLOG_DETAIL_TITLE_DISPLAY_WIDTH: usize = 60;

pub(super) const UI_PREVIEW_TAB_TITLE: &str = "UI Preview";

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
    UiPreview(Box<UiPreviewTab>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UiPreviewFocus {
    List,
    Sources,
    Images,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum UiPreviewZoom {
    #[default]
    SideBySide,
    BeforeOnly,
    AfterOnly,
}

impl UiPreviewZoom {
    pub(super) fn id(self) -> &'static str {
        match self {
            Self::SideBySide => "side_by_side",
            Self::BeforeOnly => "before",
            Self::AfterOnly => "after",
        }
    }
    pub(super) fn from_id(id: &str) -> Option<Self> {
        match id {
            "side_by_side" => Some(Self::SideBySide),
            "before" => Some(Self::BeforeOnly),
            "after" => Some(Self::AfterOnly),
            _ => None,
        }
    }
    pub(super) fn next(self) -> Self {
        match self {
            Self::SideBySide => Self::BeforeOnly,
            Self::BeforeOnly => Self::AfterOnly,
            Self::AfterOnly => Self::SideBySide,
        }
    }
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::SideBySide => "Side-by-side",
            Self::BeforeOnly => "Before only",
            Self::AfterOnly => "After only",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct UiPreviewRunProfile {
    pub(super) harness: HarnessKind,
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
}

impl UiPreviewRunProfile {
    pub(super) fn from_profile(profile: &HarnessProfile) -> Self {
        Self {
            harness: profile.harness,
            model: profile.model.clone(),
            effort: profile.effort.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) enum UiPreviewTabStatus {
    Loading {
        started_at: Instant,
        progress: String,
        profile: UiPreviewRunProfile,
    },
    Restoring,
    Ready(std::sync::Arc<crate::ui_preview_store::UiPreviewRecord>),
    Failed {
        message: String,
        profile: Option<UiPreviewRunProfile>,
        elapsed_ms: Option<u64>,
    },
    Cancelled {
        profile: Option<UiPreviewRunProfile>,
        elapsed_ms: Option<u64>,
    },
}

#[derive(Debug, Clone)]
pub(super) struct UiPreviewTab {
    pub(super) preview_id: Uuid,
    pub(super) source: crate::ui_preview_store::UiPreviewSourceSpec,
    pub(super) status: UiPreviewTabStatus,
    pub(super) selected_change: usize,
    pub(super) selected_source: usize,
    pub(super) list_scroll: usize,
    pub(super) detail_scroll: usize,
    pub(super) detail_max_scroll: Option<usize>,
    pub(super) focus: UiPreviewFocus,
    pub(super) zoom: UiPreviewZoom,
    pub(super) show_sidebar: bool,
    pub(super) destination: Option<Box<ImplementReturn>>,
    pub(super) list_hits: Vec<(Rect, usize)>,
    pub(super) source_hits: Vec<(Rect, usize)>,
    pub(super) list_area: Option<Rect>,
    pub(super) meta_area: Option<Rect>,
    pub(super) zoom_rect: Option<Rect>,
    pub(super) rerun_rect: Option<Rect>,
    pub(super) cancel_rect: Option<Rect>,
    pub(super) close_rect: Option<Rect>,
    pub(super) last_width: u16,
}

impl UiPreviewTab {
    pub(super) fn new(
        preview_id: Uuid,
        source: crate::ui_preview_store::UiPreviewSourceSpec,
        destination: Option<Box<ImplementReturn>>,
        profile: UiPreviewRunProfile,
    ) -> Self {
        Self::fresh(
            preview_id,
            source,
            destination,
            UiPreviewTabStatus::Loading {
                started_at: Instant::now(),
                progress: "Preparing isolated worktrees…".into(),
                profile,
            },
        )
    }

    pub(super) fn restoring(
        preview_id: Uuid,
        source: crate::ui_preview_store::UiPreviewSourceSpec,
    ) -> Self {
        Self::fresh(preview_id, source, None, UiPreviewTabStatus::Restoring)
    }

    fn fresh(
        preview_id: Uuid,
        source: crate::ui_preview_store::UiPreviewSourceSpec,
        destination: Option<Box<ImplementReturn>>,
        status: UiPreviewTabStatus,
    ) -> Self {
        Self {
            preview_id,
            source,
            status,
            selected_change: 0,
            selected_source: 0,
            list_scroll: 0,
            detail_scroll: 0,
            detail_max_scroll: None,
            focus: UiPreviewFocus::List,
            zoom: UiPreviewZoom::SideBySide,
            show_sidebar: true,
            destination,
            list_hits: Vec::new(),
            source_hits: Vec::new(),
            list_area: None,
            meta_area: None,
            zoom_rect: None,
            rerun_rect: None,
            cancel_rect: None,
            close_rect: None,
            last_width: 0,
        }
    }

    pub(super) fn record(&self) -> Option<&crate::ui_preview_store::UiPreviewRecord> {
        match &self.status {
            UiPreviewTabStatus::Ready(record) => Some(record),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct FileTab {
    pub(super) link_scope: Option<Box<(markdown::navigation::Scope, Utf8PathBuf)>>,
    pub(super) link_origin: Option<u64>,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum BacklogDetailFocus {
    #[default]
    Prompt,
    Dependencies,
    Attachments,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BacklogDetailAction {
    PrevItem,
    NextItem,
    Run,
    OpenTracker,
    LinkTracker,
    Copy,
    ToggleRawPrompt,
    Delete,
    JumpDependencies,
    JumpAttachments,
    OpenStartedTask,
    CloseTab,
}

#[derive(Debug, Clone, Default)]
pub(super) struct BacklogDetailLayout {
    pub(super) body_area: Option<Rect>,
    pub(super) prompt_line_count: usize,
    pub(super) dependencies_row: Option<usize>,
    pub(super) attachments_row: Option<usize>,
    pub(super) total_lines: usize,
    pub(super) action_hits: Vec<(Rect, BacklogDetailAction)>,
    pub(super) dependency_hits: Vec<(Rect, usize)>,
    pub(super) attachment_hits: Vec<(Rect, usize)>,
}

#[derive(Debug, Clone)]
pub(super) struct BacklogDetailTab {
    pub(super) item_id: Uuid,
    pub(super) title: String,
    pub(super) scroll: usize,
    pub(super) markdown_preview_cache: Option<MarkdownPreviewCache>,
    pub(super) focus: BacklogDetailFocus,
    pub(super) selected_dependency: usize,
    pub(super) selected_attachment: usize,
    pub(super) show_raw_prompt: bool,
    pub(super) layout: BacklogDetailLayout,
}

impl BacklogDetailTab {
    pub(super) fn new(item_id: Uuid, title: String, scroll: usize) -> Self {
        Self {
            item_id,
            title,
            scroll,
            markdown_preview_cache: None,
            focus: BacklogDetailFocus::Prompt,
            selected_dependency: 0,
            selected_attachment: 0,
            show_raw_prompt: false,
            layout: BacklogDetailLayout::default(),
        }
    }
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
            MainTabKind::UiPreview(_) => UI_PREVIEW_TAB_TITLE.to_owned(),
        }
    }
}

pub(super) fn backlog_detail_tab_label(title: &str) -> String {
    format!(
        "Backlog: {}",
        truncate_display_width(title, BACKLOG_DETAIL_TITLE_DISPLAY_WIDTH)
    )
}
