use super::*;

const BACKLOG_ITEM_CONTENT_ROWS: usize = 2;
const BACKLOG_ITEM_SEPARATOR_ROWS: usize = 1;

impl TuiApp {
    pub(in crate::tui) fn refresh_backlog(&mut self) {
        self.invalidate_pending_project_refresh();
        match load_backlog_items(&self.state_dir) {
            Ok(items) => {
                self.backlog_items = items;
                self.backlog_warning = None;
                self.clamp_backlog_selection();
            }
            Err(error) => {
                self.backlog_warning = Some(format!("Backlog load failed: {error:#}"));
                self.backlog_items.clear();
                self.backlog_selected_line = 0;
                self.backlog_scroll = 0;
            }
        }
    }

    pub(in crate::tui) fn render_backlog_panel(&mut self, frame: &mut Frame<'_>, area: Rect) {
        self.layout.backlog_row_hits.clear();
        self.layout.backlog_action_hits.clear();
        self.clamp_backlog_selection();

        let block =
            focused_panel_block("Backlog", self.focus_pane == FocusPane::Side, self.palette);
        frame.render_widget(Paragraph::new("").block(block), area);

        let inner = inner_panel_rect(area);
        let visible_rows = usize::from(inner.height);
        self.backlog_scroll = clamp_backlog_item_scroll(
            self.backlog_selected_line
                .min(self.backlog_items.len().saturating_sub(1)),
            self.backlog_scroll,
            visible_rows,
            &self.backlog_items,
        );

        let content_width = usize::from(inner.width);
        let queue_icon = backlog_queue_icon(self.icon_mode);
        let queue_label = backlog_queue_label(queue_icon);
        if inner.width == 0 || inner.height == 0 {
            return;
        }

        if self.backlog_items.is_empty() {
            let row = pad_display_width("No backlog items", content_width);
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(row, self.palette.muted_style()))),
                Rect {
                    x: inner.x,
                    y: inner.y,
                    width: inner.width,
                    height: 1,
                },
            );
            return;
        }

        let action_width = backlog_visible_action_width(&queue_label, content_width);
        let bottom = inner.y.saturating_add(inner.height);
        let mut y = inner.y;
        let item_count = self.backlog_items.len();
        let mut index = self.backlog_scroll;
        while index < item_count {
            if y >= bottom {
                break;
            }

            let selected = index == self.backlog_selected_line;
            let row_style = if selected {
                self.palette.selection_style()
            } else {
                self.palette.text_style()
            };
            let (title_row, metadata_row) = {
                let item = &self.backlog_items[index];
                (
                    backlog_title_row_display(item, content_width),
                    backlog_metadata_row_display(item, &queue_label, content_width),
                )
            };
            self.render_backlog_content_row(frame, inner, y, index, title_row, row_style);
            y = y.saturating_add(1);

            if y >= bottom {
                break;
            }
            self.render_backlog_content_row(frame, inner, y, index, metadata_row, row_style);
            if action_width > 0 {
                self.layout.backlog_action_hits.push(BacklogActionHit {
                    index,
                    x_start: inner.x,
                    x_end: inner.x.saturating_add(action_width).saturating_sub(1),
                    y,
                });
            }
            y = y.saturating_add(1);

            if index + 1 < self.backlog_items.len() {
                y = y.saturating_add(BACKLOG_ITEM_SEPARATOR_ROWS as u16);
            }
            index = index.saturating_add(1);
        }
    }

    fn render_backlog_content_row(
        &mut self,
        frame: &mut Frame<'_>,
        inner: Rect,
        y: u16,
        index: usize,
        row: String,
        style: Style,
    ) {
        self.layout.backlog_row_hits.push(RowHit { index, y });
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(row, style))),
            Rect {
                x: inner.x,
                y,
                width: inner.width,
                height: 1,
            },
        );
    }

    pub(in crate::tui) fn handle_backlog_key(
        &mut self,
        key: KeyEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        match key.code {
            KeyCode::Down => self.move_backlog_selection(1),
            KeyCode::Up => self.move_backlog_selection(-1),
            KeyCode::Enter => self.queue_selected_backlog_item(app_tx),
            KeyCode::Char('o') => self.open_selected_backlog_detail(),
            KeyCode::Char('g') => self.create_tracker_issue_for_selected_backlog_item(),
            KeyCode::Delete | KeyCode::Backspace => self.remove_selected_backlog_item(),
            _ => {}
        }
    }

    pub(in crate::tui) fn open_selected_backlog_detail(&mut self) {
        let Some(item) = self.backlog_items.get(self.backlog_selected_line).cloned() else {
            return;
        };
        self.open_backlog_detail_tab(&item);
    }

    fn open_backlog_detail_tab(&mut self, item: &BacklogItem) {
        if let Some(tab_id) = self
            .tabs
            .iter()
            .find(|tab| {
                matches!(
                    &tab.kind,
                    MainTabKind::BacklogDetail(detail) if detail.item_id == item.id
                )
            })
            .map(|tab| tab.id)
        {
            if let Some(MainTab {
                kind: MainTabKind::BacklogDetail(detail),
                ..
            }) = self.tab_mut_by_id(tab_id)
            {
                detail.title = item.title.clone();
            }
            self.activate_tab_by_id(tab_id);
        } else {
            self.push_tab(MainTabKind::BacklogDetail(BacklogDetailTab {
                item_id: item.id,
                title: item.title.clone(),
                scroll: 0,
                markdown_preview_cache: None,
            }));
        }
        self.reveal_side_panel(SidePanel::Backlog);
        self.focus_pane = FocusPane::Main;
    }

    pub(in crate::tui) fn move_backlog_selection(&mut self, delta: isize) {
        self.backlog_selected_line =
            move_index(self.backlog_selected_line, self.backlog_items.len(), delta);
        self.clamp_backlog_selection();
    }

    pub(in crate::tui) fn handle_backlog_row_click(&mut self, row: u16) {
        let Some(row_hit) = self
            .layout
            .backlog_row_hits
            .iter()
            .find(|hit| hit.y == row)
            .cloned()
        else {
            return;
        };
        self.backlog_selected_line = row_hit
            .index
            .min(self.backlog_items.len().saturating_sub(1));
        self.clamp_backlog_selection();
        self.open_selected_backlog_detail();
    }

    pub(in crate::tui) fn backlog_action_hit_at(
        &self,
        column: u16,
        row: u16,
    ) -> Option<BacklogActionHit> {
        self.layout
            .backlog_action_hits
            .iter()
            .find(|hit| hit.y == row && column >= hit.x_start && column <= hit.x_end)
            .copied()
    }

    pub(in crate::tui) fn run_backlog_action_hit(
        &mut self,
        hit: BacklogActionHit,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        self.backlog_selected_line = hit.index.min(self.backlog_items.len().saturating_sub(1));
        self.queue_selected_backlog_item(app_tx);
    }

    pub(in crate::tui) fn remove_selected_backlog_item(&mut self) {
        if !self.ensure_workspace_owner("remove backlog items") {
            return;
        }
        let Some(item) = self.backlog_items.get(self.backlog_selected_line).cloned() else {
            return;
        };
        match remove_backlog_item(&self.state_dir, item.id) {
            Ok(true) => {
                self.backlog_items.retain(|existing| existing.id != item.id);
                self.status_message = Some("removed backlog item".to_owned());
                self.backlog_warning = None;
                self.clamp_backlog_selection();
            }
            Ok(false) => {
                self.status_message = Some("backlog item was already removed".to_owned());
                self.refresh_backlog();
            }
            Err(error) => {
                self.backlog_warning = Some(format!("Backlog remove failed: {error:#}"));
            }
        }
    }

    pub(in crate::tui) fn create_tracker_issue_for_selected_backlog_item(&mut self) {
        if !self.ensure_workspace_owner("create tracker issues") {
            return;
        }
        let Some(item) = self.backlog_items.get(self.backlog_selected_line).cloned() else {
            return;
        };
        match crate::connectors::create_default_tracker_item_from_backlog_item(
            &self.state_dir,
            item.id,
        ) {
            Ok(link) => {
                self.status_message = Some(format!(
                    "linked {} issue {} {}",
                    link.provider.id(),
                    link.remote_key,
                    link.url
                ));
                self.refresh_backlog();
            }
            Err(error) => {
                self.error_message = Some(format!("tracker issue create failed: {error:#}"));
            }
        }
    }

    pub(in crate::tui) fn queue_selected_backlog_item(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        if !self.ensure_workspace_owner("queue backlog items") {
            return;
        }
        let Some(item_id) = self
            .backlog_items
            .get(self.backlog_selected_line)
            .map(|item| item.id)
        else {
            return;
        };
        self.queue_backlog_item_by_id(item_id, app_tx);
    }

    pub(in crate::tui) fn queue_backlog_item_by_id(
        &mut self,
        item_id: Uuid,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        let item = match self.load_backlog_item_by_id(item_id) {
            Ok(Some(item)) => item,
            Ok(None) => {
                self.status_message = Some("backlog item was already removed".to_owned());
                self.refresh_backlog();
                return;
            }
            Err(error) => {
                self.backlog_warning = Some(format!("Backlog reload failed: {error:#}"));
                return;
            }
        };
        self.queue_backlog_item(item, app_tx);
    }

    pub(in crate::tui::backlog) fn load_backlog_item_by_id(
        &self,
        item_id: Uuid,
    ) -> Result<Option<BacklogItem>> {
        Ok(load_backlog_items(&self.state_dir)?
            .into_iter()
            .find(|item| item.id == item_id))
    }

    fn queue_backlog_item(
        &mut self,
        item: BacklogItem,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        if !self.ensure_workspace_owner("queue backlog items") {
            return;
        }
        let workflow_id = item.workflow_id.clone();
        if !self
            .workflows
            .iter()
            .any(|workflow| workflow.id == workflow_id)
        {
            self.error_message = Some(format!("unknown workflow '{workflow_id}'"));
            return;
        }
        let target = Utf8PathBuf::from(self.target_input.trim());
        let input = WorkflowInput {
            user_prompt: item.prompt.clone(),
            target,
            input: None,
            image_attachments: item.image_attachments.clone(),
        };
        let mut options = self
            .workflow_options(&workflow_id)
            .without_composer_role_selections(&workflow_id)
            .with_depends_on(item.depends_on.clone())
            .with_labels(item.labels.clone());
        if let Some(source) = item.tracker_source() {
            options = options.with_tracker_source(source);
        }
        if let Some(github) = &item.github {
            options = options.with_github_source(crate::github::GitHubTaskSource {
                repo: github.repo.clone(),
                issue_id: github.issue_id,
                issue_number: github.issue_number,
                issue_url: github.issue_url.clone(),
                original_labels: github.original_labels.clone(),
                labels: item.labels.clone(),
            });
        }
        if workflow_id == "ask" {
            match self.ask_launch_consent(&input.target, &options) {
                Ok(Some(scope)) => {
                    self.confirm_ask_trust(scope, opencode::AskAction::Backlog(item.id));
                    return;
                }
                Err(error) => {
                    self.error_message = Some(format!("{error:#}"));
                    return;
                }
                Ok(None) => {}
            }
        }
        let (outcome, manifest_input, manifest_options, manifest_jobs) = match (|| -> Result<_> {
            let runner = TaskRunner::new(built_in_registry()?, HarnessAdapterMap::real());
            let outcome = runner.prepare_existing_workflow_task(
                &self.state_dir,
                item.id,
                &workflow_id,
                input.clone(),
                1,
                options,
            )?;
            let store = ArtifactStore::find_from(&self.state_dir, item.id)?;
            let metadata = store.read_metadata()?;
            Ok((
                outcome,
                metadata.input.clone().unwrap_or(input.clone()),
                self.workflow_options_for_metadata(&metadata),
                metadata.jobs,
            ))
        })() {
            Ok(result) => result,
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
                return;
            }
        };
        if outcome.status == TaskStatus::Blocked {
            self.refresh_tasks();
            self.status_message = Some(format!("task {} blocked", outcome.task_id));
            return;
        }
        let manifest = TuiLaunchManifest::start_workflow(
            workflow_id.clone(),
            manifest_input,
            manifest_jobs,
            manifest_options,
        );
        let task_id = outcome.task_id;
        if let Err(error) = self.enqueue_prepared_task(
            outcome,
            workflow_id,
            Some(item.prompt.clone()),
            None,
            false,
            true,
            &manifest,
            app_tx,
        ) {
            if let Ok(store) = ArtifactStore::find_from(&self.state_dir, item.id)
                && let Ok(mut metadata) = store.read_metadata()
            {
                metadata.set_status(TaskStatus::Backlog);
                let _ = store.write_runtime_metadata_preserving_user_fields(&mut metadata);
            }
            self.refresh_backlog();
            self.error_message = Some(format!("{error:#}"));
            return;
        }
        self.backlog_items.retain(|existing| existing.id != item.id);
        self.backlog_warning = remove_backlog_attachment_dir(&self.state_dir, item.id)
            .err()
            .map(|error| format!("Backlog attachment cleanup failed: {error:#}"));
        self.clamp_backlog_selection();
        self.status_message = Some(format!("queued backlog task {task_id}"));
    }

    pub(in crate::tui) fn clamp_backlog_selection(&mut self) {
        self.backlog_selected_line = self
            .backlog_selected_line
            .min(self.backlog_items.len().saturating_sub(1));
        self.backlog_scroll = self
            .backlog_scroll
            .min(self.backlog_items.len().saturating_sub(1));
    }

    pub(in crate::tui) fn render_backlog_detail_tab(
        frame: &mut Frame<'_>,
        area: Rect,
        tab: &mut BacklogDetailTab,
        item: Option<&BacklogItem>,
        pane_focused: bool,
        palette: ThemePalette,
        options: MarkdownPreviewOptions,
    ) {
        if let Some(item) = item {
            tab.title = item.title.clone();
        }
        let inner_width = area.width.saturating_sub(2);
        let text = backlog_detail_tab_text(tab, item, palette, options);
        let text = soft_wrap_text(&text, inner_width);
        tab.scroll = tab.scroll.min(text.lines.len().saturating_sub(1));
        frame.render_widget(
            Paragraph::new(text)
                .block(focused_panel_block(
                    "read-only backlog",
                    pane_focused,
                    palette,
                ))
                .scroll((tab.scroll.min(u16::MAX as usize) as u16, 0)),
            area,
        );
    }

    pub(in crate::tui) fn handle_backlog_detail_tab_key(&mut self, key: KeyEvent) {
        let Some(tab_id) = self.active_tab_id() else {
            return;
        };
        match key.code {
            KeyCode::Down => self.scroll_backlog_detail_tab_by_id(tab_id, 1, 1),
            KeyCode::Up => self.scroll_backlog_detail_tab_by_id(tab_id, -1, 1),
            KeyCode::PageDown => self.scroll_backlog_detail_tab_by_id(tab_id, 1, 10),
            KeyCode::PageUp => self.scroll_backlog_detail_tab_by_id(tab_id, -1, 10),
            KeyCode::Home => {
                if let Some(MainTab {
                    kind: MainTabKind::BacklogDetail(tab),
                    ..
                }) = self.tab_mut_by_id(tab_id)
                {
                    tab.scroll = 0;
                }
            }
            KeyCode::End => self.scroll_backlog_detail_tab_to_end(tab_id),
            _ => {}
        }
    }

    pub(in crate::tui) fn scroll_backlog_detail_tab_by_id(
        &mut self,
        tab_id: u64,
        delta: isize,
        amount: usize,
    ) {
        let item = self.backlog_detail_item_for_tab(tab_id);
        let options = self.markdown_preview_options_for_tab(tab_id);
        let palette = self.palette;
        let visible_width = self.backlog_detail_visible_width_for_tab(tab_id);
        let Some(MainTab {
            kind: MainTabKind::BacklogDetail(tab),
            ..
        }) = self.tab_mut_by_id(tab_id)
        else {
            return;
        };
        let max_scroll =
            backlog_detail_tab_max_scroll(tab, item.as_ref(), palette, options, visible_width);
        if delta > 0 {
            tab.scroll = tab.scroll.saturating_add(amount).min(max_scroll);
        } else {
            tab.scroll = tab.scroll.saturating_sub(amount);
        }
    }

    fn scroll_backlog_detail_tab_to_end(&mut self, tab_id: u64) {
        let item = self.backlog_detail_item_for_tab(tab_id);
        let options = self.markdown_preview_options_for_tab(tab_id);
        let palette = self.palette;
        let visible_width = self.backlog_detail_visible_width_for_tab(tab_id);
        let Some(MainTab {
            kind: MainTabKind::BacklogDetail(tab),
            ..
        }) = self.tab_mut_by_id(tab_id)
        else {
            return;
        };
        tab.scroll =
            backlog_detail_tab_max_scroll(tab, item.as_ref(), palette, options, visible_width);
    }

    fn backlog_detail_item_for_tab(&self, tab_id: u64) -> Option<BacklogItem> {
        let item_id = self.tab_by_id(tab_id).and_then(|tab| match &tab.kind {
            MainTabKind::BacklogDetail(detail) => Some(detail.item_id),
            _ => None,
        })?;
        self.backlog_items
            .iter()
            .find(|item| item.id == item_id)
            .cloned()
    }

    fn backlog_detail_visible_width_for_tab(&self, tab_id: u64) -> usize {
        self.layout
            .pane_hits
            .iter()
            .find(|pane| pane.tab_id == Some(tab_id))
            .map(|pane| pane.content.width.saturating_sub(2) as usize)
            .unwrap_or_default()
    }
}

fn backlog_title_row_display(item: &BacklogItem, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    pad_display_width(&truncate_display_width(&item.title, width), width)
}

fn backlog_metadata_row_display(item: &BacklogItem, queue_label: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let metadata = backlog_metadata_display(item);
    let action_width = display_width(queue_label);
    if width <= action_width {
        return pad_display_width(&truncate_display_width(queue_label, width), width);
    }
    let separator = "  ";
    let separator_width = display_width(separator).min(width.saturating_sub(action_width));
    let metadata_width = width
        .saturating_sub(action_width)
        .saturating_sub(separator_width);
    let metadata = truncate_display_width(&metadata, metadata_width);
    pad_display_width(
        &format!("{queue_label}{}{}", " ".repeat(separator_width), metadata),
        width,
    )
}

fn backlog_metadata_display(item: &BacklogItem) -> String {
    let source = if let Some(source) = item.tracker_source() {
        format!(" {}", source.source_chip())
    } else {
        String::new()
    };
    let labels = if item.labels.is_empty() {
        String::new()
    } else {
        format!(
            " {}",
            item.labels
                .iter()
                .map(|label| display_label(label))
                .collect::<Vec<_>>()
                .join(" ")
        )
    };
    let attachments = if item.image_attachments.is_empty() {
        String::new()
    } else {
        format!(" img:{}", item.image_attachments.len())
    };
    format!("{}{}{}{}", item.workflow_id, source, labels, attachments)
}

fn backlog_detail_tab_text(
    tab: &mut BacklogDetailTab,
    item: Option<&BacklogItem>,
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
) -> Text<'static> {
    let lines = backlog_detail_markdown_lines(tab.item_id, item);
    let key = markdown_preview_cache_key(&lines, palette, options);
    if let Some(cache) = &tab.markdown_preview_cache
        && cache.key == key
    {
        return cache.preview.text.clone();
    }
    let preview = markdown_preview_text_with_source_map(&lines, palette, options);
    let text = preview.text.clone();
    tab.markdown_preview_cache = Some(MarkdownPreviewCache {
        preview: preview.into(),
        key,
    });
    text
}

fn backlog_detail_tab_max_scroll(
    tab: &mut BacklogDetailTab,
    item: Option<&BacklogItem>,
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
    visible_width: usize,
) -> usize {
    let text = backlog_detail_tab_text(tab, item, palette, options);
    soft_wrap_text(&text, visible_width.min(usize::from(u16::MAX)) as u16)
        .lines
        .len()
        .saturating_sub(1)
}

fn backlog_detail_markdown_lines(item_id: Uuid, item: Option<&BacklogItem>) -> Vec<String> {
    let Some(item) = item else {
        return vec![
            "# Backlog Item".to_owned(),
            String::new(),
            format!("Item `{item_id}` no longer exists."),
        ];
    };

    let mut lines = Vec::new();
    lines.push(format!("# {}", item.title));
    lines.push(String::new());
    lines.push("## Item".to_owned());
    push_backlog_detail_field(&mut lines, "id", item.id.to_string());
    push_backlog_detail_field(&mut lines, "created", format_time(item.created_at));
    push_backlog_detail_field(&mut lines, "title", item.title.clone());
    push_backlog_detail_field(&mut lines, "workflow", item.workflow_id.clone());
    push_backlog_detail_field(&mut lines, "labels", backlog_detail_labels(&item.labels));
    push_backlog_detail_field(
        &mut lines,
        "dependencies",
        backlog_detail_uuid_list(&item.depends_on),
    );
    lines.push(String::new());

    lines.push("## Prompt".to_owned());
    if item.prompt.trim().is_empty() {
        lines.push("_empty_".to_owned());
    } else {
        lines.extend(item.prompt.lines().map(str::to_owned));
    }
    lines.push(String::new());

    push_backlog_detail_sources(&mut lines, item);
    push_backlog_detail_images(&mut lines, item);
    push_backlog_detail_raw_json(&mut lines, item);
    lines
}

fn push_backlog_detail_sources(lines: &mut Vec<String>, item: &BacklogItem) {
    lines.push("## Source".to_owned());
    if let Some(source) = &item.source {
        push_backlog_detail_field(lines, "tracker", source.source_chip());
        push_backlog_detail_field(lines, "provider", source.provider.id());
        push_backlog_detail_field(
            lines,
            "connector",
            source.connector_id.as_deref().unwrap_or("none"),
        );
        push_backlog_detail_field(lines, "remote id", &source.remote_id);
        push_backlog_detail_field(lines, "remote key", &source.remote_key);
        push_backlog_detail_field(lines, "url", &source.url);
        push_backlog_detail_field(
            lines,
            "original labels",
            backlog_detail_labels(&source.original_labels),
        );
        push_backlog_detail_field(lines, "labels", backlog_detail_labels(&source.labels));
    } else {
        push_backlog_detail_field(lines, "tracker", "none");
    }
    if let Some(github) = &item.github {
        push_backlog_detail_field(lines, "github repo", github.repo.slug());
        push_backlog_detail_field(lines, "github issue id", github.issue_id.to_string());
        push_backlog_detail_field(
            lines,
            "github issue number",
            github.issue_number.to_string(),
        );
        push_backlog_detail_field(lines, "github issue url", &github.issue_url);
        push_backlog_detail_field(
            lines,
            "github original labels",
            backlog_detail_labels(&github.original_labels),
        );
        push_backlog_detail_field(lines, "github synced", format_time(github.synced_at));
    } else {
        push_backlog_detail_field(lines, "github", "none");
    }
    lines.push(String::new());
}

fn push_backlog_detail_images(lines: &mut Vec<String>, item: &BacklogItem) {
    lines.push("## Image Attachments".to_owned());
    if item.image_attachments.is_empty() {
        lines.push("- none".to_owned());
    } else {
        for image in &item.image_attachments {
            lines.push(format!(
                "- {}: {}x{}, {}, {} bytes, `{}`",
                image.name,
                image.width,
                image.height,
                image.mime_type,
                image.size_bytes,
                image.path
            ));
        }
    }
    lines.push(String::new());
}

fn push_backlog_detail_raw_json(lines: &mut Vec<String>, item: &BacklogItem) {
    lines.push("## Raw JSON".to_owned());
    lines.push("~~~json".to_owned());
    match serde_json::to_string_pretty(item) {
        Ok(json) => lines.extend(json.lines().map(str::to_owned)),
        Err(error) => lines.push(format!("{{\"error\":\"{error}\"}}")),
    }
    lines.push("~~~".to_owned());
}

fn push_backlog_detail_field(
    lines: &mut Vec<String>,
    label: impl AsRef<str>,
    value: impl AsRef<str>,
) {
    lines.push(format!("- {}: {}", label.as_ref(), value.as_ref()));
}

fn backlog_detail_labels(labels: &[String]) -> String {
    if labels.is_empty() {
        "none".to_owned()
    } else {
        labels
            .iter()
            .map(|label| display_label(label))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn backlog_detail_uuid_list(ids: &[Uuid]) -> String {
    if ids.is_empty() {
        "none".to_owned()
    } else {
        ids.iter()
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn backlog_queue_label(queue_icon: &str) -> String {
    format!("{queue_icon} Run")
}

fn backlog_visible_action_width(queue_label: &str, content_width: usize) -> u16 {
    if content_width == 0 {
        return 0;
    }
    let visible_label = truncate_display_width(queue_label, content_width);
    display_width(&visible_label)
        .min(content_width)
        .min(usize::from(u16::MAX)) as u16
}

fn clamp_backlog_item_scroll(
    selected: usize,
    scroll: usize,
    visible_rows: usize,
    items: &[BacklogItem],
) -> usize {
    let item_count = items.len();
    if item_count == 0 || visible_rows == 0 {
        return 0;
    }
    let selected = selected.min(item_count - 1);
    let max_scroll = backlog_max_scroll(items, selected, visible_rows);
    let mut scroll = scroll.min(max_scroll);
    if selected < scroll {
        return selected.min(max_scroll);
    }
    while !backlog_item_visible_from_scroll(selected, scroll, visible_rows, items)
        && scroll < selected
    {
        scroll = scroll.saturating_add(1).min(max_scroll);
        if scroll == max_scroll {
            break;
        }
    }
    scroll.min(max_scroll)
}

fn backlog_item_visible_from_scroll(
    selected: usize,
    scroll: usize,
    visible_rows: usize,
    items: &[BacklogItem],
) -> bool {
    if visible_rows == 0 || selected < scroll {
        return false;
    }
    let item_top = (scroll..selected)
        .map(|index| backlog_item_rendered_height(items, index, selected))
        .sum::<usize>()
        + selected.saturating_sub(scroll) * BACKLOG_ITEM_SEPARATOR_ROWS;
    if visible_rows >= BACKLOG_ITEM_CONTENT_ROWS {
        item_top.saturating_add(BACKLOG_ITEM_CONTENT_ROWS) <= visible_rows
    } else {
        item_top < visible_rows
    }
}

fn backlog_max_scroll(items: &[BacklogItem], selected: usize, visible_rows: usize) -> usize {
    let item_count = items.len();
    if item_count == 0 || visible_rows == 0 {
        return 0;
    }
    (0..item_count)
        .find(|start| backlog_rendered_height_from(*start, items, selected) <= visible_rows)
        .unwrap_or(item_count - 1)
}

fn backlog_rendered_height_from(start: usize, items: &[BacklogItem], selected: usize) -> usize {
    let item_count = items.len();
    let visible_items = item_count.saturating_sub(start);
    if visible_items == 0 {
        0
    } else {
        (start..item_count)
            .map(|index| backlog_item_rendered_height(items, index, selected))
            .sum::<usize>()
            + visible_items.saturating_sub(1) * BACKLOG_ITEM_SEPARATOR_ROWS
    }
}

fn backlog_item_rendered_height(items: &[BacklogItem], index: usize, _selected: usize) -> usize {
    if items.get(index).is_none() {
        return 0;
    }
    BACKLOG_ITEM_CONTENT_ROWS
}
