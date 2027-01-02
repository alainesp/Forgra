use super::*;
use crate::labels::display_label;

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
        self.layout.backlog_sync_hit = None;
        self.clamp_backlog_selection();

        let mut block =
            focused_panel_block("Backlog", self.focus_pane == FocusPane::Side, self.palette);
        if area.height >= 2 {
            let available = usize::from(area.width).saturating_sub(display_width("Backlog") + 3);
            if self.github_sync_pending {
                let spinner = tui_running_status_icon(self.icon_mode, tui_running_status_frame());
                let ellipsis = if self.icon_mode == IconMode::Ascii {
                    "..."
                } else {
                    "…"
                };
                let candidates = [
                    format!(" Syncing{ellipsis}"),
                    format!(" Sync{ellipsis}"),
                    " Sync".to_owned(),
                    String::new(),
                ];
                let spinner_width = display_width(spinner);
                if let Some(suffix) = candidates
                    .into_iter()
                    .find(|suffix| spinner_width + display_width(suffix) <= available)
                {
                    let mut spans = vec![Span::styled(
                        spinner,
                        Style::default().fg(self.palette.accent),
                    )];
                    if !suffix.is_empty() {
                        spans.push(Span::styled(suffix, self.palette.muted_style()));
                    }
                    block = block.title_top(Line::from(spans).right_aligned());
                }
            } else if self.has_enabled_trackers()
                && let Some(label) = ["[Sync now]", "[Sync]"]
                    .into_iter()
                    .find(|label| display_width(label) <= available)
            {
                let width = display_width(label) as u16;
                block = block.title_top(
                    Line::from(Span::styled(
                        label,
                        Style::default().fg(self.palette.accent),
                    ))
                    .right_aligned(),
                );
                self.layout.backlog_sync_hit = Some(Rect::new(
                    area.right().saturating_sub(1).saturating_sub(width),
                    area.y,
                    width,
                    1,
                ));
            }
        }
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
        let checking_label = backlog_checking_label(self.icon_mode == IconMode::Ascii);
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
            let (title_row, metadata_row, action_width) = {
                let item = &self.backlog_items[index];
                let checking = self.pending_backlog_starts.contains(&item.id);
                let action_label = if checking {
                    checking_label
                } else {
                    queue_label.as_str()
                };
                let action_width = if checking {
                    0
                } else {
                    backlog_visible_action_width(action_label, content_width)
                };
                (
                    backlog_title_row_display(item, content_width),
                    backlog_metadata_row_display(item, action_label, content_width),
                    action_width,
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

    pub(in crate::tui::backlog) fn open_backlog_detail_tab(&mut self, item: &BacklogItem) {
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
            self.push_tab(MainTabKind::BacklogDetail(BacklogDetailTab::new(
                item.id,
                item.title.clone(),
                0,
            )));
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

    pub(in crate::tui) fn backlog_sync_hit_at(&self, column: u16, row: u16) -> bool {
        self.layout
            .backlog_sync_hit
            .is_some_and(|hit| point_in_area(Some(hit), column, row))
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
        let Some(item_id) = self
            .backlog_items
            .get(self.backlog_selected_line)
            .map(|item| item.id)
        else {
            return;
        };
        self.remove_backlog_item_by_id(item_id, None);
    }

    pub(in crate::tui) fn remove_backlog_item_by_id(
        &mut self,
        item_id: Uuid,
        close_tab_id: Option<u64>,
    ) {
        if !self.ensure_workspace_owner("remove backlog items") {
            return;
        }
        match remove_backlog_item(&self.state_dir, item_id) {
            Ok(true) => {
                self.pending_backlog_starts.remove(&item_id);
                self.deferred_backlog_starts.remove(&item_id);
                self.backlog_items.retain(|existing| existing.id != item_id);
                self.status_message = Some("removed backlog item".to_owned());
                self.backlog_warning = None;
                self.clamp_backlog_selection();
                if let Some(tab_id) = close_tab_id {
                    self.close_backlog_detail_tab_for_item(tab_id, item_id);
                }
            }
            Ok(false) => {
                self.pending_backlog_starts.remove(&item_id);
                self.deferred_backlog_starts.remove(&item_id);
                self.status_message = Some("backlog item was already removed".to_owned());
                self.refresh_backlog();
                if let Some(tab_id) = close_tab_id {
                    self.close_backlog_detail_tab_for_item(tab_id, item_id);
                }
            }
            Err(error) => {
                self.backlog_warning = Some(format!("Backlog remove failed: {error:#}"));
            }
        }
    }

    pub(in crate::tui) fn close_backlog_detail_tab(&mut self, tab_id: u64) {
        if let Some(index) = self.tab_index_by_id(tab_id)
            && matches!(&self.tabs[index].kind, MainTabKind::BacklogDetail(_))
        {
            self.remove_tab_by_index(index);
        }
    }

    fn close_backlog_detail_tab_for_item(&mut self, tab_id: u64, item_id: Uuid) -> bool {
        if let Some(index) = self.tab_index_by_id(tab_id)
            && matches!(
                &self.tabs[index].kind,
                MainTabKind::BacklogDetail(detail) if detail.item_id == item_id
            )
        {
            self.remove_tab_by_index(index);
            return true;
        }
        false
    }

    pub(in crate::tui) fn create_tracker_issue_for_selected_backlog_item(&mut self) {
        let Some(item_id) = self
            .backlog_items
            .get(self.backlog_selected_line)
            .map(|item| item.id)
        else {
            return;
        };
        self.create_tracker_issue_for_backlog_item(item_id);
    }

    pub(in crate::tui) fn create_tracker_issue_for_backlog_item(&mut self, item_id: Uuid) {
        if !self.ensure_workspace_owner("create tracker issues") {
            return;
        }
        if self.pending_tracker_creations.contains(&item_id) {
            let ellipsis = if self.icon_mode == IconMode::Ascii {
                "..."
            } else {
                "…"
            };
            self.status_message = Some(format!("already creating tracker issue{ellipsis}"));
            return;
        }
        match crate::connectors::create_default_tracker_item_from_backlog_item(
            &self.state_dir,
            item_id,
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
        self.queue_backlog_item_by_id_with_open(item_id, None, app_tx);
    }

    pub(in crate::tui) fn queue_backlog_item_from_detail_tab(
        &mut self,
        tab_id: u64,
        item_id: Uuid,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        self.queue_backlog_item_by_id_with_open(item_id, Some(tab_id), app_tx);
    }

    pub(in crate::tui) fn queue_backlog_item_by_id_with_open(
        &mut self,
        item_id: Uuid,
        open_started_tab: Option<u64>,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        if !self.ensure_workspace_owner("queue backlog items") {
            return;
        }
        let ellipsis = if self.icon_mode == IconMode::Ascii {
            "..."
        } else {
            "…"
        };
        if self.pending_tracker_creations.contains(&item_id) {
            self.deferred_backlog_starts
                .entry(item_id)
                .or_insert(open_started_tab);
            self.pending_backlog_starts.insert(item_id);
            self.status_message = Some(format!("waiting for tracker issue creation{ellipsis}"));
            return;
        }
        if self.pending_backlog_starts.contains(&item_id) {
            let chip = self
                .backlog_items
                .iter()
                .find(|item| item.id == item_id)
                .and_then(|item| item.source.as_ref())
                .map(|source| sanitize_plain_text(&source.source_chip()))
                .unwrap_or_else(|| "item".to_owned());
            self.status_message = Some(format!("already checking {chip}{ellipsis}"));
            return;
        }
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
        if !self
            .workflows
            .iter()
            .any(|workflow| workflow.id == item.workflow_id)
        {
            self.error_message = Some(format!("unknown workflow '{}'", item.workflow_id));
            return;
        }
        let Some(source) = item.tracker_source() else {
            let _ = self.queue_backlog_item_local_only(item, open_started_tab, true, app_tx);
            return;
        };
        self.pending_backlog_starts.insert(item.id);
        self.status_message = Some(format!(
            "checking {}{ellipsis}",
            sanitize_plain_text(&source.source_chip())
        ));
        let base = self.state_dir.clone();
        let fallback_github = item.github_task_source();
        let clients = self.tracker_claim_clients();
        if tokio::runtime::Handle::try_current().is_ok() {
            let tx = app_tx.clone();
            tokio::spawn(async move {
                let (result, still_in_backlog) = match tokio::task::spawn_blocking(move || {
                    run_backlog_start_check(&base, item_id, &source, fallback_github, &clients)
                })
                .await
                {
                    Ok(outcome) => outcome,
                    Err(error) => (Err(format!("{error:#}")), true),
                };
                let _ = tx.send(TuiMessage::Backlog(TuiBacklogMessage::StartCheckFinished {
                    item_id,
                    open_started_tab,
                    still_in_backlog,
                    result,
                }));
            });
        } else {
            let (result, still_in_backlog) =
                run_backlog_start_check(&base, item_id, &source, fallback_github, &clients);
            self.handle_backlog_message(
                TuiBacklogMessage::StartCheckFinished {
                    item_id,
                    open_started_tab,
                    still_in_backlog,
                    result,
                },
                Some(app_tx),
            );
        }
    }

    pub(in crate::tui) fn queue_backlog_item_local_only_by_id(
        &mut self,
        item_id: Uuid,
        open_started_tab: Option<u64>,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Option<Uuid> {
        self.queue_backlog_item_local_only_by_id_with_auto_create(
            item_id,
            open_started_tab,
            false,
            app_tx,
        )
    }

    pub(in crate::tui) fn queue_backlog_item_local_only_by_id_with_auto_create(
        &mut self,
        item_id: Uuid,
        open_started_tab: Option<u64>,
        auto_create_if_unlinked: bool,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Option<Uuid> {
        if !self.ensure_workspace_owner("queue backlog items") {
            return None;
        }
        let item = match self.load_backlog_item_by_id(item_id) {
            Ok(Some(item)) => item,
            Ok(None) => {
                self.status_message = Some("backlog item was already removed".to_owned());
                self.refresh_backlog();
                return None;
            }
            Err(error) => {
                self.backlog_warning = Some(format!("Backlog reload failed: {error:#}"));
                return None;
            }
        };
        self.queue_backlog_item_local_only(item, open_started_tab, auto_create_if_unlinked, app_tx)
    }

    pub(in crate::tui) fn spawn_local_tracker_issue_create(
        &mut self,
        task_id: Uuid,
        workflow_id: &str,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        if workflow_id != crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
            || !self.has_auto_create_tracker()
        {
            return;
        }
        #[cfg(test)]
        if self.tracker_claim_clients.is_none() {
            return;
        }
        if !self.pending_tracker_creations.insert(task_id) {
            return;
        }
        let base = self.state_dir.clone();
        let clients = self.tracker_claim_clients();
        if tokio::runtime::Handle::try_current().is_ok()
            && let Some(tx) = app_tx.cloned().or_else(|| self.runtime_tx.clone())
        {
            let semaphore = Arc::clone(&self.local_tracker_create_semaphore);
            tokio::spawn(async move {
                let _permit = semaphore.acquire_owned().await.ok();
                let result = match tokio::task::spawn_blocking(move || {
                    crate::connectors::create_tracker_issue_for_local_task(&base, task_id, &clients)
                        .map(Box::new)
                        .map_err(|error| format!("{error:#}"))
                })
                .await
                {
                    Ok(outcome) => outcome,
                    Err(error) => Err(format!("{error:#}")),
                };
                let _ = tx.send(TuiMessage::Backlog(
                    TuiBacklogMessage::LocalIssueCreateFinished { task_id, result },
                ));
            });
        } else {
            let result =
                crate::connectors::create_tracker_issue_for_local_task(&base, task_id, &clients)
                    .map(Box::new)
                    .map_err(|error| format!("{error:#}"));
            self.handle_backlog_message(
                TuiBacklogMessage::LocalIssueCreateFinished { task_id, result },
                app_tx,
            );
        }
    }

    pub(in crate::tui) fn spawn_newly_created_tracker_claim(
        &mut self,
        task_id: Uuid,
        source_chip: String,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        let base = self.state_dir.clone();
        let clients = self.tracker_claim_clients();
        if tokio::runtime::Handle::try_current().is_ok()
            && let Some(tx) = app_tx.cloned().or_else(|| self.runtime_tx.clone())
        {
            tokio::spawn(async move {
                let outcome = tokio::task::spawn_blocking(move || {
                    crate::connectors::claim_newly_created_tracker_issue(&base, task_id, &clients)
                        .map_err(|error| format!("{error:#}"))
                })
                .await
                .map_err(|error| format!("{error:#}"))
                .and_then(|res| res);
                match outcome {
                    Ok(Some(report)) => {
                        let _ = tx.send(TuiMessage::Backlog(TuiBacklogMessage::ClaimFinished {
                            source_chip,
                            result: Ok(report),
                        }));
                    }
                    Ok(None) => {}
                    Err(error) => {
                        let _ = tx.send(TuiMessage::Backlog(TuiBacklogMessage::ClaimFinished {
                            source_chip,
                            result: Err(error),
                        }));
                    }
                }
            });
        } else {
            match crate::connectors::claim_newly_created_tracker_issue(&base, task_id, &clients) {
                Ok(Some(report)) => self.handle_backlog_message(
                    TuiBacklogMessage::ClaimFinished {
                        source_chip,
                        result: Ok(report),
                    },
                    app_tx,
                ),
                Ok(None) => {}
                Err(error) => self.handle_backlog_message(
                    TuiBacklogMessage::ClaimFinished {
                        source_chip,
                        result: Err(format!("{error:#}")),
                    },
                    app_tx,
                ),
            }
        }
    }

    pub(in crate::tui) fn spawn_tracker_claim(
        &mut self,
        task_id: Uuid,
        source_chip: String,
        verified: crate::connectors::VerifiedTrackerClaim,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        let base = self.state_dir.clone();
        let clients = self.tracker_claim_clients();
        if tokio::runtime::Handle::try_current().is_ok()
            && let Some(tx) = app_tx.cloned().or_else(|| self.runtime_tx.clone())
        {
            tokio::spawn(async move {
                let result = tokio::task::spawn_blocking(move || {
                    crate::connectors::claim_verified_remote_issue(
                        &base, task_id, verified, &clients,
                    )
                })
                .await
                .map_err(|error| format!("{error:#}"));
                let _ = tx.send(TuiMessage::Backlog(TuiBacklogMessage::ClaimFinished {
                    source_chip,
                    result,
                }));
            });
        } else {
            let report =
                crate::connectors::claim_verified_remote_issue(&base, task_id, verified, &clients);
            self.handle_backlog_message(
                TuiBacklogMessage::ClaimFinished {
                    source_chip,
                    result: Ok(report),
                },
                app_tx,
            );
        }
    }

    pub(in crate::tui) fn tracker_plan_sync_clients(
        &self,
    ) -> Option<crate::connectors::TrackerClaimClients> {
        #[cfg(test)]
        {
            self.tracker_claim_clients.clone()
        }
        #[cfg(not(test))]
        {
            Some(self.tracker_claim_clients())
        }
    }

    pub(in crate::tui) fn run_tracker_plan_sync_message(
        base: &Utf8Path,
        task_id: Uuid,
        clients: &crate::connectors::TrackerClaimClients,
    ) -> Option<TuiBacklogMessage> {
        let warnings =
            crate::connectors::sync_approved_plan_to_remote_tracker(base, task_id, clients);
        let source_chip = crate::connectors::task_tracker_source_chip(base, task_id);
        if warnings.is_empty() && source_chip.is_none() {
            None
        } else {
            Some(TuiBacklogMessage::PlanSyncFinished {
                task_id,
                source_chip,
                warnings,
            })
        }
    }

    pub(in crate::tui) fn spawn_tracker_plan_sync(
        &mut self,
        task_id: Uuid,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        let Some(clients) = self.tracker_plan_sync_clients() else {
            return;
        };
        let base = self.state_dir.clone();
        if tokio::runtime::Handle::try_current().is_ok()
            && let Some(tx) = app_tx.cloned().or_else(|| self.runtime_tx.clone())
        {
            tokio::spawn(async move {
                let message = match tokio::task::spawn_blocking(move || {
                    Self::run_tracker_plan_sync_message(&base, task_id, &clients)
                })
                .await
                {
                    Ok(message) => message,
                    Err(error) => Some(TuiBacklogMessage::PlanSyncFinished {
                        task_id,
                        source_chip: None,
                        warnings: vec![crate::log_redaction::redact_secrets(&format!(
                            "Tracker plan sync worker failed: {error:#}"
                        ))],
                    }),
                };
                if let Some(message) = message {
                    let _ = tx.send(TuiMessage::Backlog(message));
                }
            });
        } else if let Some(message) = Self::run_tracker_plan_sync_message(&base, task_id, &clients)
        {
            self.handle_backlog_message(message, app_tx);
        }
    }

    pub(in crate::tui) fn tracker_claim_clients(&self) -> crate::connectors::TrackerClaimClients {
        #[cfg(test)]
        if let Some(clients) = &self.tracker_claim_clients {
            return clients.clone();
        }
        crate::connectors::TrackerClaimClients::default()
    }

    pub(in crate::tui::backlog) fn load_backlog_item_by_id(
        &self,
        item_id: Uuid,
    ) -> Result<Option<BacklogItem>> {
        Ok(load_backlog_items(&self.state_dir)?
            .into_iter()
            .find(|item| item.id == item_id))
    }

    fn queue_backlog_item_local_only(
        &mut self,
        item: BacklogItem,
        open_started_tab: Option<u64>,
        auto_create_if_unlinked: bool,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Option<Uuid> {
        if !self.ensure_workspace_owner("queue backlog items") {
            return None;
        }
        let workflow_id = item.workflow_id.clone();
        if !self
            .workflows
            .iter()
            .any(|workflow| workflow.id == workflow_id)
        {
            self.error_message = Some(format!("unknown workflow '{workflow_id}'"));
            return None;
        }
        let open_started_tab = open_started_tab.filter(|&tab_id| {
            self.tab_by_id(tab_id).is_some_and(|tab| {
                matches!(
                    &tab.kind,
                    MainTabKind::BacklogDetail(detail) if detail.item_id == item.id
                )
            })
        });
        let target = Utf8PathBuf::from(self.target_input.trim());
        let input = WorkflowInput {
            user_prompt: item.prompt.clone(),
            target,
            input: None,
            image_attachments: item.image_attachments.clone(),
        };
        let user_labels = match item.source.as_ref() {
            Some(source) if source.locally_created => item
                .labels
                .iter()
                .filter(|label| {
                    !source
                        .labels
                        .iter()
                        .any(|remote| remote.eq_ignore_ascii_case(label))
                })
                .cloned()
                .collect(),
            _ => item.labels.clone(),
        };
        let mut options = self
            .workflow_options(&workflow_id)
            .without_composer_role_selections(&workflow_id)
            .with_depends_on(item.depends_on.clone())
            .with_labels(user_labels);
        if let Some(source) = item.tracker_source() {
            options = options.with_tracker_source(source);
        }
        if let Some(github) = item.github_task_source() {
            options = options.with_github_source(github);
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
                return None;
            }
        };
        let skip_tracker_creation = manifest_options.skip_tracker_creation();
        if outcome.status == TaskStatus::Blocked {
            self.pending_backlog_starts.remove(&item.id);
            self.refresh_tasks();
            self.backlog_items.retain(|existing| existing.id != item.id);
            self.clamp_backlog_selection();
            if auto_create_if_unlinked
                && item.tracker_source().is_none()
                && item.github.is_none()
                && !skip_tracker_creation
            {
                self.spawn_local_tracker_issue_create(outcome.task_id, &workflow_id, Some(app_tx));
            }
            self.status_message = Some(format!("task {} blocked", outcome.task_id));
            if let Some(tab_id) = open_started_tab
                && self.close_backlog_detail_tab_for_item(tab_id, item.id)
            {
                self.open_backlog_target_task_tab(outcome.task_id);
            }
            return None;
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
            workflow_id.clone(),
            Some(item.prompt.clone()),
            open_started_tab,
            open_started_tab.is_some(),
            open_started_tab.is_none(),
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
            return None;
        }
        self.pending_backlog_starts.remove(&item.id);
        self.backlog_items.retain(|existing| existing.id != item.id);
        self.backlog_warning = remove_backlog_attachment_dir(&self.state_dir, item.id)
            .err()
            .map(|error| format!("Backlog attachment cleanup failed: {error:#}"));
        self.clamp_backlog_selection();
        self.status_message = Some(format!("queued backlog task {task_id}"));
        if auto_create_if_unlinked
            && item.tracker_source().is_none()
            && item.github.is_none()
            && !skip_tracker_creation
        {
            self.spawn_local_tracker_issue_create(task_id, &workflow_id, Some(app_tx));
        }
        if let Some(tab_id) = open_started_tab
            && self.close_backlog_detail_tab_for_item(tab_id, item.id)
        {
            self.open_backlog_target_task_tab(task_id);
        }
        Some(task_id)
    }

    pub(in crate::tui) fn clamp_backlog_selection(&mut self) {
        self.backlog_selected_line = self
            .backlog_selected_line
            .min(self.backlog_items.len().saturating_sub(1));
        self.backlog_scroll = self
            .backlog_scroll
            .min(self.backlog_items.len().saturating_sub(1));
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

fn run_backlog_start_check(
    base: &Utf8Path,
    item_id: Uuid,
    source: &crate::connectors::TrackerItemSource,
    fallback_github: Option<crate::github::GitHubTaskSource>,
    clients: &crate::connectors::TrackerClaimClients,
) -> (
    std::result::Result<crate::connectors::BacklogCheckOutcome, String>,
    bool,
) {
    let github_source = if source.provider == crate::connectors::TrackerProvider::GitHub {
        ArtifactStore::open(base, item_id)
            .ok()
            .and_then(|store| store.read_metadata().ok())
            .and_then(|metadata| metadata.github_source)
            .or(fallback_github)
    } else {
        None
    };
    let result = crate::connectors::verify_tracker_issue_in_backlog(
        base,
        source,
        github_source.as_ref(),
        clients,
    )
    .map_err(|error| format!("{error:#}"));
    if let Ok(crate::connectors::BacklogCheckOutcome::Ineligible { ref snapshot, .. }) = result {
        let _ = crate::connectors::update_backlog_item_remote_snapshot(base, item_id, snapshot);
    }
    let still_in_backlog = ArtifactStore::open(base, item_id)
        .and_then(|store| store.read_metadata())
        .is_ok_and(|metadata| metadata.status == TaskStatus::Backlog);
    (result, still_in_backlog)
}

fn backlog_metadata_display(item: &BacklogItem) -> String {
    let source = if let Some(source) = item.tracker_source() {
        let mut parts = vec![sanitize_plain_text(&source.source_chip())];
        if let Some(status) = source
            .remote_status
            .as_deref()
            .map(sanitize_plain_text)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
        {
            parts.push(format!("[{status}]"));
        }
        let assignees = source
            .remote_assignees
            .iter()
            .filter_map(|assignee| backlog_assignee_tag(assignee))
            .collect::<Vec<_>>();
        if let Some(first) = assignees.first() {
            if assignees.len() > 1 {
                parts.push(format!("{first} +{}", assignees.len() - 1));
            } else {
                parts.push(first.clone());
            }
        }
        format!(" {}", parts.join(" "))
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
