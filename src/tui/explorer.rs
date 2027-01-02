mod icons;
mod trace;
pub(in crate::tui) use trace::*;

use super::syntax::highlighted_file_text;
use super::*;
use crate::path_containment::ContainmentRoots;

pub(super) const FILE_SIZE_LIMIT: u64 = 2 * 1024 * 1024;
pub(super) const HIDDEN_EXPLORER_DIRS: &[&str] = &[".git", ".forgra", "target", "node_modules"];

#[derive(Debug, Clone)]
pub(super) struct ExplorerState {
    pub(super) root: Utf8PathBuf,
    pub(super) rows: Vec<ExplorerRow>,
    pub(super) expanded: std::collections::BTreeSet<Utf8PathBuf>,
    pub(super) selected: usize,
    pub(super) repository_index: Vec<RepositoryFileIndexEntry>,
    pub(super) pending_selected_path: Option<Utf8PathBuf>,
}

impl ExplorerState {
    pub fn new(root: Utf8PathBuf) -> Self {
        let mut expanded = std::collections::BTreeSet::new();
        expanded.insert(root.clone());
        Self {
            root,
            rows: Vec::new(),
            expanded,
            selected: 0,
            repository_index: Vec::new(),
            pending_selected_path: None,
        }
    }

    pub(super) fn refresh(&mut self) -> Result<()> {
        if self.repository_index.is_empty() && !self.rows.is_empty() {
            return Ok(());
        }
        let selected_path = self
            .pending_selected_path
            .clone()
            .or_else(|| self.selected_row().map(|row| row.path.clone()));
        self.rows =
            build_explorer_rows_from_index(&self.root, &self.expanded, &self.repository_index);
        self.clamp_selection_to_path(selected_path.as_ref());
        if self.pending_selected_path.as_ref().is_some_and(|path| {
            self.rows
                .get(self.selected)
                .is_some_and(|row| &row.path == path)
        }) {
            self.pending_selected_path = None;
        }
        Ok(())
    }

    pub(super) fn replace_repository_index(&mut self, index: Vec<RepositoryFileIndexEntry>) {
        self.repository_index = index;
        let _ = self.refresh();
    }

    pub(super) fn replace_rows(&mut self, rows: Vec<ExplorerRow>) {
        let selected_path = self.selected_row().map(|row| row.path.clone());
        self.rows = rows;
        self.clamp_selection_to_path(selected_path.as_ref());
    }

    fn clamp_selection_to_path(&mut self, selected_path: Option<&Utf8PathBuf>) {
        if let Some(selected_path) = selected_path
            && let Some(index) = self.rows.iter().position(|row| &row.path == selected_path)
        {
            self.selected = index;
        }
        if self.selected >= self.rows.len() {
            self.selected = self.rows.len().saturating_sub(1);
        }
    }

    pub(super) fn selected_row(&self) -> Option<&ExplorerRow> {
        self.rows.get(self.selected)
    }

    pub(super) fn select_next(&mut self) {
        self.selected = next_index(self.selected, self.rows.len());
    }

    pub(super) fn select_previous(&mut self) {
        self.selected = previous_index(self.selected, self.rows.len());
    }

    pub(super) fn toggle_selected_dir(&mut self) -> Result<()> {
        let Some(row) = self.selected_row() else {
            return Ok(());
        };
        if !row.is_dir {
            return Ok(());
        }
        let path = row.path.clone();
        if self.expanded.contains(&path) && path != self.root {
            self.expanded.remove(&path);
        } else {
            self.expanded.insert(path);
        }
        self.refresh()
    }
}

pub(super) fn load_explorer_rows(
    root: &Utf8Path,
    expanded: &std::collections::BTreeSet<Utf8PathBuf>,
) -> Result<Vec<ExplorerRow>> {
    build_explorer_rows(root, expanded)
}

#[derive(Debug, Clone)]
pub(super) struct ExplorerRow {
    pub(super) path: Utf8PathBuf,
    pub(super) name: String,
    pub(super) depth: usize,
    pub(super) is_dir: bool,
    pub(super) expanded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RepositoryFileIndexEntry {
    pub(super) path: Utf8PathBuf,
    pub(super) name: String,
    pub(super) depth: usize,
    pub(super) is_dir: bool,
}

pub(super) fn load_repository_file_index(root: &Utf8Path) -> Result<Vec<RepositoryFileIndexEntry>> {
    let mut entries = Vec::new();
    load_repository_file_index_dir(root, 0, &mut entries)?;
    Ok(entries)
}

fn load_repository_file_index_dir(
    dir: &Utf8Path,
    depth: usize,
    entries: &mut Vec<RepositoryFileIndexEntry>,
) -> Result<()> {
    for (path, name, is_dir) in sorted_explorer_children(dir)? {
        entries.push(RepositoryFileIndexEntry {
            path: path.clone(),
            name,
            depth,
            is_dir,
        });
        if is_dir {
            load_repository_file_index_dir(&path, depth.saturating_add(1), entries)?;
        }
    }
    Ok(())
}

fn build_explorer_rows_from_index(
    root: &Utf8Path,
    expanded: &BTreeSet<Utf8PathBuf>,
    index: &[RepositoryFileIndexEntry],
) -> Vec<ExplorerRow> {
    index
        .iter()
        .filter(|entry| explorer_index_entry_visible(root, &entry.path, expanded))
        .map(|entry| ExplorerRow {
            path: entry.path.clone(),
            name: entry.name.clone(),
            depth: entry.depth,
            is_dir: entry.is_dir,
            expanded: entry.is_dir && expanded.contains(&entry.path),
        })
        .collect()
}

fn explorer_index_entry_visible(
    root: &Utf8Path,
    path: &Utf8Path,
    expanded: &BTreeSet<Utf8PathBuf>,
) -> bool {
    let Some(parent) = path.parent() else {
        return true;
    };
    let mut ancestor = parent;
    while ancestor != root {
        if !expanded.contains(ancestor) {
            return false;
        }
        let Some(next) = ancestor.parent() else {
            return false;
        };
        ancestor = next;
    }
    expanded.contains(root)
}

impl TuiApp {
    pub(super) fn render_explorer_panel(&mut self, frame: &mut Frame<'_>, area: Rect) {
        self.layout.explorer_row_hits.clear();
        if !self.explorer_git_status_index.matches(&self.git_status) {
            self.explorer_git_status_index.rebuild(&self.git_status);
        }
        let visible_rows = area.height.saturating_sub(2) as usize;
        let total_rows = self.explorer.rows.len();
        let selected = self.explorer.selected.min(total_rows.saturating_sub(1));
        let start = if visible_rows == 0 || selected < visible_rows {
            0
        } else {
            selected + 1 - visible_rows
        };
        let end = start.saturating_add(visible_rows).min(total_rows);
        let git_base = self.git_base_dir();
        let items = self.explorer.rows[start..end]
            .iter()
            .map(|row| {
                let marker = explorer_marker(row, self.icon_mode);
                let icon = icons::span(
                    row,
                    &self.explorer.root,
                    self.icon_mode,
                    &self.theme_id,
                    self.palette,
                );
                let suffix = if row.is_dir { "/" } else { "" };
                let indent = "  ".repeat(row.depth);
                let status = self.explorer_git_status_index.status(git_base, row);
                ListItem::new(Line::from(vec![
                    Span::raw(format!("{indent}{marker}")),
                    icon,
                    Span::raw(format!("{}{suffix}", row.name)),
                ]))
                .style(git_status_style(status, self.palette))
            })
            .collect::<Vec<_>>();
        for (offset, index) in (start..end).enumerate() {
            self.layout.explorer_row_hits.push(RowHit {
                index,
                y: area.y.saturating_add(1 + offset as u16),
            });
        }
        let mut state = ListState::default();
        if !items.is_empty() {
            state.select(Some(selected.saturating_sub(start).min(items.len() - 1)));
        }
        let list = List::new(if items.is_empty() {
            vec![ListItem::new("No files found")]
        } else {
            items
        })
        .block(focused_panel_block(
            "Explorer",
            self.focus_pane == FocusPane::Side,
            self.palette,
        ))
        .highlight_style(self.palette.selection_style());
        frame.render_stateful_widget(list, area, &mut state);
    }

    pub(super) fn render_file_tab(
        frame: &mut Frame<'_>,
        area: Rect,
        file: &mut FileTab,
        pane_focused: bool,
        palette: ThemePalette,
        options: MarkdownPreviewOptions,
    ) {
        let inner_width = area.width.saturating_sub(2);
        if matches!(file.content, FileContent::Large(_)) {
            if !file.layout.reloading {
                file.prepare_large((file.view_mode, palette, options, inner_width));
            }
            let label = if file.layout.job.failed {
                "Layout failed"
            } else if file.layout.reloading || file.layout.job.loading {
                "Loading preview..."
            } else if file.layout.heading_missing {
                "Heading unavailable"
            } else {
                "read-only"
            };
            let text = file.layout.rows.as_ref().map_or_else(
                || Text::from(label),
                |rows| {
                    let render_scroll = file.scroll.min(rows.lines.len().saturating_sub(1));
                    tasks::artifact_preview_viewport_text(
                        rows,
                        render_scroll,
                        area.height.saturating_sub(2),
                    )
                },
            );
            frame.render_widget(
                Paragraph::new(text).block(focused_panel_block(label, pane_focused, palette)),
                area,
            );
            return;
        }
        let text = if let Some(wrapped) = cached_inline_source_wrapped(file, palette, inner_width) {
            wrapped
        } else if let Some(wrapped) =
            cached_inline_markdown_wrapped(file, palette, options, inner_width)
        {
            wrapped
        } else {
            let render_text = file_tab_render_text(file, palette, options);
            std::sync::Arc::new(wrap_file_tab_text(&render_text, inner_width))
        };
        let max_scroll = text.lines.len().saturating_sub(1);
        if !file.layout.reloading && file.layout.nav.pending() {
            file.scroll = file.layout.nav.apply(file.scroll, max_scroll);
        }
        let render_scroll = file.scroll.min(max_scroll);
        file.horizontal_scroll = 0;
        frame.render_widget(
            Paragraph::new(tasks::artifact_preview_viewport_text(
                text.as_ref(),
                render_scroll,
                area.height.saturating_sub(2),
            ))
            .block(focused_panel_block("read-only", pane_focused, palette)),
            area,
        );
    }

    pub(super) fn markdown_preview_options_for_tab(&self, tab_id: u64) -> MarkdownPreviewOptions {
        MarkdownPreviewOptions {
            max_width: self
                .layout
                .pane_hits
                .iter()
                .find(|pane| pane.tab_id == Some(tab_id))
                .and_then(|pane| markdown_preview_width_for_area(pane.content)),
            ascii: self.icon_mode == IconMode::Ascii,
            color: true,
        }
    }

    pub(super) fn markdown_preview_options_for_area(
        area: Rect,
        icon_mode: IconMode,
    ) -> MarkdownPreviewOptions {
        MarkdownPreviewOptions {
            max_width: markdown_preview_width_for_area(area),
            ascii: icon_mode == IconMode::Ascii,
            color: true,
        }
    }

    pub(super) fn open_file_tab(&mut self, path: Utf8PathBuf) {
        self.open_file_with_mode(path, TabOpenMode::Permanent);
    }

    pub(super) fn open_file_with_mode(&mut self, path: Utf8PathBuf, mode: TabOpenMode) {
        if self.request_prompt_settings_continuation(PromptSettingsContinuation::OpenFile(
            path.clone(),
            mode,
        )) {
            self.focus_pane = FocusPane::Main;
            return;
        }
        if path.is_dir() {
            return;
        }
        let path = match self.resolve_live_file_tab_path(&path) {
            Ok(path) => path,
            Err(error) => {
                self.error_message = Some(format!("file open blocked: {error:#}"));
                return;
            }
        };
        if let Some(tab_id) = self.find_tab_in_active_pane(
            |tab| matches!(&tab.kind, MainTabKind::File(file) if file.link_origin.is_none() && file.path == path),
        ) {
            self.activate_document_tab(tab_id, mode);
            return;
        }
        let tab = read_only_file_tab(&self.base_dir, path, 0, 0);
        if mode == TabOpenMode::Preview
            && let FileContent::Unreadable(error) = &tab.content
        {
            self.error_message = Some(format!("file open failed: {error}"));
            return;
        }
        self.push_document_tab(MainTabKind::File(tab), mode);
    }

    fn resolve_live_file_tab_path(&self, path: &Utf8Path) -> Result<Utf8PathBuf> {
        let roots =
            ContainmentRoots::from_existing_dirs([(self.git_base_dir(), "workspace root")])?;
        roots.resolve_existing_file(&self.base_dir, path, "file tab")
    }

    pub(super) fn handle_explorer_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Down => self.explorer.select_next(),
            KeyCode::Up => self.explorer.select_previous(),
            KeyCode::Enter => {
                self.activate_selected_explorer_row();
            }
            KeyCode::Char('t') => self.set_target_from_selected_explorer(),
            _ => {}
        }
    }

    pub(super) fn activate_selected_explorer_row(&mut self) {
        let Some(row) = self.explorer.selected_row().cloned() else {
            return;
        };
        if row.is_dir {
            if let Err(error) = self.explorer.toggle_selected_dir() {
                self.project_warning = Some(format!("Explorer refresh failed: {error:#}"));
            }
            if self.explorer.repository_index.is_empty() {
                self.ensure_explorer_index_hydration();
            }
        } else {
            self.open_file_tab(row.path);
        }
    }

    pub(super) fn transcript_layout_pending(&self, tab: u64) -> bool {
        self.runtime_tx.is_some()
            && (self.artifact_jobs.get(&tab).is_some_and(|job| job.loading)
                || self
                    .task_artifact_preview_cache
                    .get(&tab)
                    .is_none_or(|cache| matches!(cache.key.file, FileSignature::Session(0))))
    }

    pub(super) fn handle_file_tab_key(&mut self, key: KeyEvent) {
        let Some(active_tab) = self.active_tab_id() else {
            return;
        };
        let Some(index) = self.tab_index_by_id(active_tab) else {
            return;
        };
        let options = self.markdown_preview_options_for_tab(active_tab);
        let transcript_pending = self.transcript_layout_pending(active_tab);
        let Some(MainTab {
            kind: MainTabKind::File(file),
            ..
        }) = self.tabs.get_mut(index)
        else {
            return;
        };
        let visible_width = self
            .layout
            .pane_hits
            .iter()
            .find(|pane| pane.tab_id == Some(active_tab))
            .map(|pane| pane.content.width.saturating_sub(2) as usize)
            .unwrap_or_default();
        if file.transcript_max_scroll.is_some() {
            if matches!(key.code, KeyCode::Home | KeyCode::End)
                && let Some(view) = self
                    .task_artifact_views
                    .get_mut(&active_tab)
                    .and_then(|v| v.get_mut(&file.path))
            {
                view.folds.section = (key.code == KeyCode::Home).then_some(0);
                view.folds.page_jump = None;
            }
            let delta = match key.code {
                KeyCode::Up => -1,
                KeyCode::Down => 1,
                KeyCode::PageUp => -10,
                KeyCode::PageDown => 10,
                _ => 0,
            };
            if transcript_pending {
                if matches!(key.code, KeyCode::Home | KeyCode::End) {
                    file.layout.nav.edge(key.code == KeyCode::End);
                    return;
                }
                if delta != 0 {
                    file.layout.nav.shift(delta, delta.unsigned_abs());
                    return;
                }
            }
            if delta != 0
                && let Some(cache) = self.task_artifact_preview_cache.get(&active_tab)
                && let Some(view) = self
                    .task_artifact_views
                    .get_mut(&active_tab)
                    .and_then(|v| v.get_mut(&file.path))
                && view.change_page(
                    cache,
                    file.scroll.min(file.transcript_max_scroll.unwrap_or(0)),
                    cache
                        .line_count
                        .saturating_sub(file.transcript_max_scroll.unwrap_or(0)),
                    delta,
                )
            {
                return;
            }
            let direction = match key.code {
                KeyCode::Left => Some(-1),
                KeyCode::Right => Some(1),
                KeyCode::Enter | KeyCode::Char(' ') => Some(0),
                KeyCode::Char('v' | 'V') => return,
                _ => None,
            };
            if let Some(direction) = direction {
                let Some(cache) = self.task_artifact_preview_cache.get(&active_tab) else {
                    return;
                };
                if cache.semantic_header_lines.is_empty() {
                    return;
                }
                file.scroll = file.scroll.min(file.transcript_max_scroll.unwrap_or(0));
                let height = cache
                    .line_count
                    .saturating_sub(file.transcript_max_scroll.unwrap_or(0));
                let view = self
                    .task_artifact_views
                    .entry(active_tab)
                    .or_default()
                    .entry(file.path.clone())
                    .or_default();
                if let Some((top, id)) = view.folds.navigate(
                    &visible_call_headers(
                        &cache.semantic_header_lines,
                        &cache.call_rows,
                        file.scroll,
                    ),
                    file.scroll,
                    height,
                    direction,
                ) {
                    file.scroll = top;
                    if direction == 0 {
                        if let Some(range) =
                            cache.call_rows.iter().find(|r| r.contains(&file.scroll))
                            && cache.semantic_header_lines.contains(&(range.start, id))
                        {
                            file.scroll = range.start;
                        }
                        view.toggle(id);
                    }
                }
                return;
            }
        }
        if file.defer_navigation() && matches!(key.code, KeyCode::Home | KeyCode::End) {
            file.layout.nav.edge(key.code == KeyCode::End);
            return;
        }
        let max_scroll = file_tab_max_scroll(file, self.palette, options, visible_width);
        match key.code {
            KeyCode::Down => scroll_file_tab(file, 1, 1, self.palette, options, visible_width),
            KeyCode::Up => scroll_file_tab(file, -1, 1, self.palette, options, visible_width),
            KeyCode::PageDown => scroll_file_tab(file, 1, 10, self.palette, options, visible_width),
            KeyCode::PageUp => scroll_file_tab(file, -1, 10, self.palette, options, visible_width),
            KeyCode::Right | KeyCode::Left => file.horizontal_scroll = 0,
            KeyCode::Home => file.scroll = 0,
            KeyCode::End => {
                file.scroll = if file.transcript_max_scroll.is_some() {
                    usize::MAX
                } else {
                    max_scroll
                }
            }
            KeyCode::Char('v' | 'V') => toggle_file_preview(file),
            _ => {}
        }
    }

    pub(super) fn set_target_from_selected_explorer(&mut self) {
        let Some(row) = self.explorer.selected_row() else {
            return;
        };
        if row.is_dir {
            self.target_input = row.path.to_string();
            self.workflow_target_git_root = GitRepo::discover(&row.path)
                .ok()
                .flatten()
                .map(|repo| repo.root);
            self.workflow_target_settings_cache = load_workflow_target_settings(
                &self.state_dir,
                self.workflow_target_git_root.as_deref(),
            );
            self.status_message = Some(format!("target set to {}", row.path));
        } else {
            self.error_message = Some("select a directory to set the task target".to_owned());
        }
    }
}

pub(super) fn read_only_file_tab(
    base: &Utf8Path,
    path: Utf8PathBuf,
    scroll: usize,
    horizontal_scroll: usize,
) -> FileTab {
    let indexed = tasks::artifact_name_is_transcript(path.as_str()) && {
        use std::io::Read;
        let mut prefix = [0; b"<!-- forgra:transcript-".len()];
        fs::File::open(&path)
            .and_then(|mut f| f.read_exact(&mut prefix))
            .is_ok()
            && &prefix == b"<!-- forgra:transcript-"
    };
    FileTab {
        title: relative_path_label(base, &path),
        layout: Default::default(),
        content: if indexed {
            FileContent::Text(Vec::new())
        } else {
            load_file_content(&path)
        },
        session_preview: None,
        transcript_max_scroll: indexed.then_some(0),
        view_mode: initial_file_view_mode(&path),
        path,
        scroll,
        horizontal_scroll,
        link_origin: None,
        link_scope: None,
        markdown_preview_cache: None,
    }
}

fn markdown_preview_width_for_area(area: Rect) -> Option<usize> {
    let width = area.width.saturating_sub(2);
    (width > 0).then_some(usize::from(width))
}

impl FileContent {
    pub(super) fn lines(&self) -> Option<&[String]> {
        match self {
            Self::Text(lines) => Some(lines),
            Self::Large(lines) => Some(lines),
            _ => None,
        }
    }
}

type FileKey = (FileViewMode, ThemePalette, MarkdownPreviewOptions, u16);
type FileRows = (
    std::sync::Arc<Text<'static>>,
    Option<MarkdownPreviewCache>,
    Option<usize>,
);

#[derive(Debug, Clone)]
pub(super) enum FileTarget {
    Source(usize),
    Heading(String),
}

#[derive(Debug, Clone)]
pub(super) struct InlineSourceCache {
    pub(super) palette: ThemePalette,
    pub(super) highlighted: std::sync::Arc<Text<'static>>,
    pub(super) gutter_width: usize,
    pub(super) wrapped: Option<(u16, std::sync::Arc<Text<'static>>)>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct FileLayout {
    pub job: preview_layout::Job<FileKey, FileRows>,
    ready: Option<FileKey>,
    rows: Option<std::sync::Arc<Text<'static>>>,
    pub(super) inline_source: Option<InlineSourceCache>,
    pub nav: preview_layout::Navigation,
    pub reloading: bool,
    pub target: Option<FileTarget>,
    heading_missing: bool,
}

impl FileTab {
    fn defer_navigation(&self) -> bool {
        self.transcript_max_scroll.is_none()
            && (self.layout.reloading
                || self.layout.nav.pending()
                || (matches!(self.content, FileContent::Large(_))
                    && (self.layout.ready.is_none() || self.layout.job.loading)))
    }

    pub(super) fn begin_branch_reload(&mut self) {
        self.evict_layout();
        self.layout.reloading = true;
        self.layout.nav = Default::default();
        self.layout.target = None;
        self.layout.heading_missing = false;
    }

    fn prepare_large(&mut self, key: FileKey) {
        if self.layout.ready == Some(key) {
            if self.layout.job.loading || self.layout.job.failed {
                self.layout.job.use_cached();
                if let Some(rows) = &self.layout.rows
                    && self.layout.nav.pending()
                {
                    self.scroll = self
                        .layout
                        .nav
                        .apply(self.scroll, rows.lines.len().saturating_sub(1));
                }
            }
            return;
        }
        let mut snapshot = self.clone();
        let target = snapshot.layout.target.take();
        *snapshot.layout = Default::default();
        snapshot.markdown_preview_cache = None;
        let Some((rows, markdown, top)) = self.layout.job.request(key, move || {
            let mut render = file_tab_render_text(&mut snapshot, key.1, key.2);
            let rows = wrap_file_tab_text(&render, key.3);
            let top = match target {
                Some(FileTarget::Heading(anchor)) => snapshot
                    .markdown_preview_cache
                    .as_ref()
                    .and_then(|cache| cache.preview.heading_row(&anchor)),
                Some(FileTarget::Source(n)) => {
                    render.text.lines.truncate(n - 1);
                    Some(wrap_file_tab_text(&render, key.3).lines.len())
                }
                None => None,
            };
            (rows.into(), snapshot.markdown_preview_cache, top)
        }) else {
            return;
        };
        if top.is_some() || self.layout.nav.pending() {
            self.scroll = self.layout.nav.apply(
                top.unwrap_or(self.scroll),
                rows.lines.len().saturating_sub(1),
            );
        }
        if self.layout.target.take().is_some() {
            self.layout.heading_missing = top.is_none();
        }
        self.layout.ready = Some(key);
        self.layout.rows = Some(rows);
        self.markdown_preview_cache = markdown;
    }

    pub(super) fn evict_layout(&mut self) {
        self.layout.ready = None;
        self.layout.rows = None;
        self.layout.inline_source = None;
        self.layout.job.use_cached();
        self.markdown_preview_cache = None;
    }

    pub(super) fn clear_inline_source_cache(&mut self) {
        self.layout.inline_source = None;
    }

    pub(super) fn replace_content(&mut self, content: FileContent) {
        self.content = content;
        self.clear_inline_source_cache();
        self.markdown_preview_cache = None;
    }
}

pub(super) struct FileTabRenderText {
    text: Text<'static>,
    line_number_gutter_width: Option<usize>,
}

pub(super) fn file_tab_render_text(
    file: &mut FileTab,
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
) -> FileTabRenderText {
    if file_tab_preview_lines(file).is_some() {
        return FileTabRenderText {
            text: cached_markdown_preview_text(file, palette, options),
            line_number_gutter_width: None,
        };
    }

    let (text, line_number_gutter_width) = match &file.content {
        FileContent::Large(lines) => (
            highlighted_file_text(&file.path, lines, palette),
            Some(file_line_number_gutter_width(lines)),
        ),
        FileContent::Text(lines) => (
            highlighted_file_text(&file.path, lines, palette),
            Some(file_line_number_gutter_width(lines)),
        ),
        FileContent::Binary => (Text::from("Binary file. Preview is unavailable."), None),
        FileContent::TooLarge(size) => (
            Text::from(format!(
                "File is too large to preview ({size} bytes, limit {FILE_SIZE_LIMIT} bytes)."
            )),
            None,
        ),
        FileContent::Unreadable(error) => {
            (Text::from(format!("Could not read file: {error}")), None)
        }
    };
    FileTabRenderText {
        text,
        line_number_gutter_width,
    }
}

pub(super) fn wrap_file_tab_text(render: &FileTabRenderText, width: u16) -> Text<'static> {
    if let Some(gutter_width) = render.line_number_gutter_width {
        soft_wrap_text_with_gutter(&render.text, width, gutter_width)
    } else {
        soft_wrap_text(&render.text, width)
    }
}

fn cached_inline_source_highlighted(
    file: &mut FileTab,
    palette: ThemePalette,
) -> Option<(std::sync::Arc<Text<'static>>, usize)> {
    if !matches!(file.content, FileContent::Text(_)) || file_tab_preview_lines(file).is_some() {
        return None;
    }
    if let Some(cache) = &file.layout.inline_source
        && cache.palette == palette
    {
        return Some((cache.highlighted.clone(), cache.gutter_width));
    }
    let (highlighted, gutter_width) = {
        let FileContent::Text(lines) = &file.content else {
            return None;
        };
        (
            std::sync::Arc::new(highlighted_file_text(&file.path, lines, palette)),
            file_line_number_gutter_width(lines),
        )
    };
    file.layout.inline_source = Some(InlineSourceCache {
        palette,
        highlighted: highlighted.clone(),
        gutter_width,
        wrapped: None,
    });
    Some((highlighted, gutter_width))
}

fn cached_inline_source_wrapped(
    file: &mut FileTab,
    palette: ThemePalette,
    width: u16,
) -> Option<std::sync::Arc<Text<'static>>> {
    let (highlighted, gutter_width) = cached_inline_source_highlighted(file, palette)?;
    let cache = file.layout.inline_source.as_mut()?;
    if let Some((cached_width, wrapped)) = &cache.wrapped
        && *cached_width == width
    {
        return Some(wrapped.clone());
    }
    let wrapped = std::sync::Arc::new(soft_wrap_text_with_gutter(
        &highlighted,
        width,
        gutter_width,
    ));
    cache.wrapped = Some((width, wrapped.clone()));
    Some(wrapped)
}

pub(super) fn source_scroll_for_line(
    file: &mut FileTab,
    n: usize,
    width: u16,
    palette: ThemePalette,
) -> usize {
    if n <= 1 {
        return 0;
    }
    if matches!(file.content, FileContent::Large(_)) {
        file.layout.target = Some(FileTarget::Source(n));
        return 0;
    }
    if let Some((highlighted, gutter_width)) = cached_inline_source_highlighted(file, palette) {
        let mut truncated = (*highlighted).clone();
        truncated.lines.truncate(n - 1);
        return soft_wrap_text_with_gutter(&truncated, width, gutter_width)
            .lines
            .len();
    }
    let mut render = file_tab_render_text(file, palette, MarkdownPreviewOptions::default());
    render.text.lines.truncate(n - 1);
    wrap_file_tab_text(&render, width).lines.len()
}

fn file_line_number_gutter_width(lines: &[String]) -> usize {
    lines.len().max(1).to_string().len().saturating_add(1)
}

fn file_tab_preview_lines(file: &FileTab) -> Option<&[String]> {
    if file.view_mode == FileViewMode::Preview
        && is_markdown_path(&file.path)
        && let Some(lines) = file.content.lines()
    {
        return Some(lines);
    }
    None
}

fn ensure_markdown_preview_cache(
    file: &mut FileTab,
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
) -> Option<&mut MarkdownPreviewCache> {
    let lines = file_tab_preview_lines(file)?;
    let key = markdown_preview_cache_key(lines, palette, options);
    if !file
        .markdown_preview_cache
        .as_ref()
        .is_some_and(|cache| cache.key == key)
    {
        let preview = markdown_preview_text_with_source_map(lines, palette, options);
        file.markdown_preview_cache = Some(MarkdownPreviewCache {
            preview: preview.into(),
            key,
            wrapped: None,
        });
    }
    file.markdown_preview_cache.as_mut()
}

fn cached_inline_markdown_wrapped(
    file: &mut FileTab,
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
    width: u16,
) -> Option<std::sync::Arc<Text<'static>>> {
    Some(ensure_markdown_preview_cache(file, palette, options)?.wrapped_text(width))
}

fn cached_markdown_preview_text(
    file: &mut FileTab,
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
) -> Text<'static> {
    ensure_markdown_preview_cache(file, palette, options)
        .map_or_else(|| Text::from(""), |cache| cache.preview.text.clone())
}

pub(super) fn build_explorer_rows(
    root: &Utf8Path,
    expanded: &std::collections::BTreeSet<Utf8PathBuf>,
) -> Result<Vec<ExplorerRow>> {
    let mut rows = Vec::new();
    for (child, _, _) in sorted_explorer_children(root)? {
        push_explorer_row(&child, 0, expanded, &mut rows)?;
    }
    Ok(rows)
}

pub(super) fn push_explorer_row(
    path: &Utf8Path,
    depth: usize,
    expanded: &std::collections::BTreeSet<Utf8PathBuf>,
    rows: &mut Vec<ExplorerRow>,
) -> Result<()> {
    let is_dir = path.is_dir();
    let is_expanded = is_dir && expanded.contains(path);
    rows.push(ExplorerRow {
        path: path.to_path_buf(),
        name: explorer_name(path),
        depth,
        is_dir,
        expanded: is_expanded,
    });

    if !is_expanded {
        return Ok(());
    }

    let children = sorted_explorer_children(path)?;
    for (child, _, _) in children {
        push_explorer_row(&child, depth + 1, expanded, rows)?;
    }
    Ok(())
}

pub(super) fn sorted_explorer_children(
    path: &Utf8Path,
) -> Result<Vec<(Utf8PathBuf, String, bool)>> {
    let mut children = Vec::new();
    for entry in fs::read_dir(path).with_context(|| format!("reading {path}"))? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if file_type.is_dir() && HIDDEN_EXPLORER_DIRS.contains(&name.as_str()) {
            continue;
        }
        let child_path = match utf8_path_buf(entry.path(), "explorer child path") {
            Ok(path) => path,
            Err(_) => continue,
        };
        children.push((child_path, name, file_type.is_dir()));
    }

    children.sort_by(|left, right| {
        right
            .2
            .cmp(&left.2)
            .then_with(|| left.1.to_lowercase().cmp(&right.1.to_lowercase()))
            .then_with(|| left.1.cmp(&right.1))
    });
    Ok(children)
}

pub(super) fn explorer_name(path: &Utf8Path) -> String {
    path.file_name()
        .map_or_else(|| path.to_string(), str::to_owned)
}

pub(super) fn relative_path_label(base: &Utf8Path, path: &Utf8Path) -> String {
    path.strip_prefix(base)
        .unwrap_or(path)
        .to_string()
        .replace('\\', "/")
}

pub(super) fn explorer_marker(row: &ExplorerRow, mode: IconMode) -> &'static str {
    tree_expansion_marker(row.is_dir, row.expanded, mode)
}

pub(super) fn tree_expansion_marker(is_dir: bool, expanded: bool, mode: IconMode) -> &'static str {
    if !is_dir {
        return "  ";
    }
    match (mode, expanded) {
        (IconMode::Nerd | IconMode::Unicode, true) => "▾ ",
        (IconMode::Nerd | IconMode::Unicode, false) => "▸ ",
        (IconMode::Ascii, true) => "- ",
        (IconMode::Ascii, false) => "+ ",
    }
}

pub(super) fn load_file_content(path: &Utf8Path) -> FileContent {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) => return FileContent::Unreadable(error.to_string()),
    };
    if metadata.len() > FILE_SIZE_LIMIT {
        return FileContent::TooLarge(metadata.len());
    }
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => return FileContent::Unreadable(error.to_string()),
    };
    file_content_from_bytes(bytes)
}

pub(super) fn file_content_from_bytes(bytes: Vec<u8>) -> FileContent {
    if bytes.len() as u64 > FILE_SIZE_LIMIT {
        return FileContent::TooLarge(bytes.len() as u64);
    }
    if bytes.contains(&0) {
        return FileContent::Binary;
    }
    match String::from_utf8(bytes) {
        Ok(text) if text.len() as u64 > preview_layout::INLINE => FileContent::Large(
            std::sync::Arc::new(text.lines().map(str::to_owned).collect()),
        ),
        Ok(text) => FileContent::Text(text.lines().map(str::to_owned).collect()),
        Err(_) => FileContent::Binary,
    }
}

pub(super) fn initial_file_view_mode(path: &Utf8Path) -> FileViewMode {
    if is_markdown_path(path) {
        FileViewMode::Preview
    } else {
        FileViewMode::Source
    }
}

pub(super) fn toggle_file_preview(file: &mut FileTab) {
    if !is_markdown_path(&file.path) {
        return;
    }
    file.layout.nav = Default::default();
    file.layout.target = None;
    file.layout.heading_missing = false;
    if matches!(file.content, FileContent::Large(_)) {
        file.layout.ready = None;
        file.layout.job.use_cached();
    }
    file.view_mode = match file.view_mode {
        FileViewMode::Source => FileViewMode::Preview,
        FileViewMode::Preview => FileViewMode::Source,
    };
    file.scroll = 0;
    file.horizontal_scroll = 0;
}

pub(super) fn file_tab_max_scroll(
    file: &mut FileTab,
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
    visible_width: usize,
) -> usize {
    if let Some(max) = file.transcript_max_scroll {
        return max;
    }
    if matches!(file.content, FileContent::Large(_)) {
        return file
            .layout
            .rows
            .as_ref()
            .map_or(0, |rows| rows.lines.len().saturating_sub(1));
    }
    let width = visible_width.min(usize::from(u16::MAX)) as u16;
    if let Some(wrapped) = cached_inline_source_wrapped(file, palette, width) {
        return wrapped.lines.len().saturating_sub(1);
    }
    if let Some(wrapped) = cached_inline_markdown_wrapped(file, palette, options, width) {
        return wrapped.lines.len().saturating_sub(1);
    }
    let render_text = file_tab_render_text(file, palette, options);
    wrap_file_tab_text(&render_text, width)
        .lines
        .len()
        .saturating_sub(1)
}

pub(super) fn scroll_file_tab(
    file: &mut FileTab,
    delta: isize,
    amount: usize,
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
    visible_width: usize,
) {
    if file.defer_navigation() {
        file.layout.nav.shift(delta, amount);
        return;
    }
    let max_scroll = file_tab_max_scroll(file, palette, options, visible_width);
    file.scroll = shifted_scroll(file.scroll.min(max_scroll), delta, amount, max_scroll);
    file.horizontal_scroll = 0;
}

fn shifted_scroll(current: usize, delta: isize, amount: usize, max: usize) -> usize {
    if delta > 0 {
        current.saturating_add(amount).min(max)
    } else {
        current.saturating_sub(amount)
    }
}
