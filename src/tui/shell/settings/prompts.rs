use super::*;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

mod catalog_list;
mod editor;
mod inspector;
mod modal;
mod render;

#[cfg(test)]
mod tests;

const PROMPT_EXTERNAL_POLL_INTERVAL: Duration = Duration::from_millis(500);
const PROMPT_UNDO_LIMIT: usize = 100;
const PROMPT_VIEWPORT_WHEEL_ROWS: isize = 3;

fn prompt_file_signature_for_path(path: &Utf8Path) -> Option<(u64, u64)> {
    let metadata = fs::metadata(path).ok()?;
    let modified = metadata
        .modified()
        .ok()?
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?
        .as_nanos() as u64;
    Some((metadata.len(), modified))
}

#[derive(PartialEq, Eq)]
enum PromptSave {
    Normal,
    AcceptWarnings,
    OverwriteExternal,
}

fn scrolled_prompt_offset(offset: usize, max_scroll: usize, delta: isize) -> usize {
    if delta >= 0 {
        offset.saturating_add(delta as usize).min(max_scroll)
    } else {
        offset.saturating_sub(delta.saturating_abs() as usize)
    }
}

fn poll_external_prompt_change(
    path: &Utf8Path,
    owner_root: &Utf8Path,
    previous_signature: Option<(u64, u64)>,
    pending_family_draft: bool,
    selected_id: Option<&str>,
    current_catalog: Option<&PromptCatalog>,
) -> super::super::messages::PromptExternalPollOutcome {
    use super::super::messages::PromptExternalPollOutcome;

    let signature = prompt_file_signature_for_path(path);
    if signature == previous_signature {
        return PromptExternalPollOutcome::Unchanged;
    }
    if pending_family_draft {
        let Some(id) = selected_id else {
            return PromptExternalPollOutcome::Conflict;
        };
        let changed = current_catalog
            .ok_or_else(|| anyhow!("prompt catalog is not loaded"))
            .and_then(|catalog| catalog.family_changed_on_disk(id));
        match changed {
            Ok(true) => PromptExternalPollOutcome::Conflict,
            Ok(false) => match PromptCatalog::load_from_owner(owner_root) {
                Ok(reloaded) => PromptExternalPollOutcome::Reloaded {
                    catalog: Box::new(reloaded),
                    signature,
                    keep_draft: true,
                },
                Err(error) => PromptExternalPollOutcome::Error(format!(
                    "Reloading externally changed prompts failed: {error:#}"
                )),
            },
            Err(error) => PromptExternalPollOutcome::Error(format!(
                "Inspecting externally changed prompt failed: {error:#}"
            )),
        }
    } else {
        match PromptCatalog::load_from_owner(owner_root) {
            Ok(reloaded) => PromptExternalPollOutcome::Reloaded {
                signature: prompt_file_signature_for_path(&reloaded.path()),
                catalog: Box::new(reloaded),
                keep_draft: false,
            },
            Err(error) => PromptExternalPollOutcome::Error(format!(
                "Reloading externally changed prompts failed: {error:#}"
            )),
        }
    }
}

impl TuiApp {
    pub(in crate::tui) fn prompt_confirmation_open(&self) -> bool {
        self.settings.page == SettingsPage::Prompts && self.settings.prompts.confirmation.is_some()
    }

    pub(in crate::tui) fn open_prompt_settings(&mut self) {
        let entering_prompts = self.settings.page != SettingsPage::Prompts;
        self.settings.page = SettingsPage::Prompts;
        if self.settings.prompts.catalog.is_none() {
            if let Err(error) = self.reload_prompt_catalog(Some("shared.plan")) {
                self.error_message = Some(format!("Prompt catalog unavailable: {error:#}"));
            }
        } else if self.settings.prompts.selected_item.is_none() {
            let presentation = self.prompt_presentation();
            let initial = presentation
                .entry(&PromptFamilyRowId::Family("shared.plan".to_owned()))
                .map(|_| PromptListItem::Entry(PromptFamilyRowId::Family("shared.plan".to_owned())))
                .or_else(|| {
                    presentation
                        .first_visible_entry_row_id()
                        .map(PromptListItem::Entry)
                })
                .or_else(|| {
                    presentation
                        .visible_rows
                        .first()
                        .map(catalog_list::PromptVisibleRow::to_list_item)
                });
            let _ = self.load_selected_prompt_item(initial);
        } else if entering_prompts
            && !self.settings.prompts.dirty()
            && let Some(entry) = self.selected_prompt_family_entry()
        {
            self.settings.prompts.source_mixed = entry.mixed;
        }
    }

    pub(in crate::tui) fn handle_prompt_settings_key(&mut self, key: KeyEvent) {
        if key.kind != KeyEventKind::Press {
            return;
        }
        if self.handle_prompt_confirmation_key(key) {
            return;
        }
        if self.settings.prompts.external_conflict {
            match key.code {
                KeyCode::Char('l' | 'L') => {
                    let id = self.selected_prompt_id();
                    if let Err(error) = self.reload_prompt_catalog(id.as_deref()) {
                        self.error_message =
                            Some(format!("Reloading prompt catalog failed: {error:#}"));
                    }
                }
                KeyCode::Char('o' | 'O') => {
                    if let Err(error) = self.save_prompt_draft(PromptSave::OverwriteExternal) {
                        self.error_message = Some(format!("Saving prompt failed: {error:#}"));
                    }
                }
                _ => {}
            }
            return;
        }
        if self.settings.prompts.search_editing {
            match key.code {
                KeyCode::Esc | KeyCode::Enter => {
                    self.settings.prompts.search_editing = false;
                    self.sync_selection_after_filter_change();
                }
                KeyCode::Backspace => {
                    self.settings.prompts.filter.pop();
                    self.sync_selection_after_filter_change();
                }
                KeyCode::Char(ch) if composer_text_char(key).is_some() => {
                    self.settings.prompts.filter.push(ch);
                    self.sync_selection_after_filter_change();
                }
                _ => {}
            }
            return;
        }
        let ctrl_only = key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT);
        let alt_only = key.modifiers.contains(KeyModifiers::ALT)
            && !key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl_only {
            match key.code {
                KeyCode::Char('s' | 'S') => {
                    if let Err(error) = self.save_prompt_draft(PromptSave::Normal) {
                        self.error_message = Some(format!("Saving prompt failed: {error:#}"));
                    }
                    return;
                }
                KeyCode::Char('z' | 'Z') => {
                    self.undo_prompt_edit();
                    return;
                }
                KeyCode::Char('y' | 'Y') => {
                    self.redo_prompt_edit();
                    return;
                }
                KeyCode::Char('r' | 'R') => {
                    self.request_reset_current_prompt();
                    return;
                }
                KeyCode::Left | KeyCode::Right | KeyCode::Home | KeyCode::End
                    if self.settings.prompts.region == PromptSettingsRegion::Editor =>
                {
                    self.handle_prompt_editor_key(key);
                    return;
                }
                _ => return,
            }
        }
        if alt_only && matches!(key.code, KeyCode::Char('r' | 'R')) {
            self.request_reset_group_prompt();
            return;
        }
        match key.code {
            KeyCode::Char('R') if self.settings.prompts.region == PromptSettingsRegion::List => {
                self.request_reset_all_prompts();
            }
            KeyCode::Char('/') if self.settings.prompts.region == PromptSettingsRegion::List => {
                self.request_start_prompt_search();
            }
            KeyCode::Char('g' | 'h')
                if self.settings.prompts.region == PromptSettingsRegion::List
                    || self.settings.prompts.catalog.is_none() =>
            {
                self.request_leave_prompt_settings(if key.code == KeyCode::Char('h') {
                    SettingsPage::GitHub
                } else {
                    SettingsPage::General
                });
            }
            KeyCode::Tab => self.cycle_prompt_region(true),
            KeyCode::BackTab => self.cycle_prompt_region(false),
            _ => match self.settings.prompts.region {
                PromptSettingsRegion::List => self.handle_prompt_list_key(key),
                PromptSettingsRegion::Editor => self.handle_prompt_editor_key(key),
                PromptSettingsRegion::Reference => self.handle_prompt_reference_key(key),
            },
        }
    }

    pub(in crate::tui) fn handle_prompt_settings_paste(&mut self, text: &str) {
        if self.settings.page != SettingsPage::Prompts {
            return;
        }
        if self.settings.prompts.confirmation.is_some() || self.settings.prompts.external_conflict {
            return;
        }
        if self.settings.prompts.search_editing {
            self.settings
                .prompts
                .filter
                .push_str(&normalize_single_line_paste(text));
            self.sync_selection_after_filter_change();
            return;
        }
        if self.settings.prompts.region == PromptSettingsRegion::Editor
            && self.ensure_prompt_editable()
        {
            let normalized = normalize_multiline_paste(text);
            self.insert_prompt_text(&normalized);
            self.ensure_prompt_editor_cursor_visible();
        }
    }

    pub(in crate::tui) fn prompt_settings_service_deadline(&self, now: Instant) -> Option<Instant> {
        if !self.prompt_settings_visible() || self.settings.prompts.catalog.is_none() {
            return None;
        }
        (!self.settings.prompts.external_poll_in_flight).then(|| {
            self.settings
                .prompts
                .next_external_poll
                .unwrap_or(now + PROMPT_EXTERNAL_POLL_INTERVAL)
        })
    }

    pub(in crate::tui) fn service_prompt_settings(
        &mut self,
        now: Instant,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) -> bool {
        if !self.prompt_settings_visible() || self.settings.prompts.catalog.is_none() {
            return false;
        }
        if let Some(tx) = app_tx
            && tokio::runtime::Handle::try_current().is_ok()
        {
            self.spawn_prompt_external_poll_worker(now, tx);
            return false;
        }
        if self
            .settings
            .prompts
            .next_external_poll
            .is_none_or(|deadline| now >= deadline)
        {
            self.settings.prompts.next_external_poll = Some(now + PROMPT_EXTERNAL_POLL_INTERVAL);
            return self.detect_external_prompt_change();
        }
        false
    }

    pub(in crate::tui) fn handle_prompt_settings_message(
        &mut self,
        message: super::super::messages::PromptSettingsMessage,
    ) {
        use super::super::messages::PromptSettingsMessage;

        match message {
            PromptSettingsMessage::ExternalPoll {
                generation,
                outcome,
            } => {
                self.settings.prompts.external_poll_in_flight = false;
                if generation != self.settings.prompts.generation {
                    return;
                }
                self.apply_prompt_external_poll_outcome(outcome);
            }
        }
    }

    fn apply_prompt_external_poll_outcome(
        &mut self,
        outcome: super::super::messages::PromptExternalPollOutcome,
    ) -> bool {
        use super::super::messages::PromptExternalPollOutcome;

        match outcome {
            PromptExternalPollOutcome::Unchanged => false,
            PromptExternalPollOutcome::Conflict => {
                self.settings.prompts.external_conflict = true;
                true
            }
            PromptExternalPollOutcome::Reloaded {
                catalog,
                signature,
                keep_draft,
            } => {
                if keep_draft {
                    self.settings.prompts.catalog = Some(*catalog);
                    self.reset_prompt_reference_offsets();
                    self.settings.prompts.external_signature = signature;
                } else {
                    let preferred_id = self.selected_prompt_id();
                    self.apply_reloaded_prompt_catalog(
                        *catalog,
                        signature,
                        preferred_id.as_deref(),
                    );
                }
                true
            }
            PromptExternalPollOutcome::Error(error) => {
                self.error_message = Some(error);
                true
            }
        }
    }

    fn prompt_settings_visible(&self) -> bool {
        if self.settings.page != SettingsPage::Prompts {
            return false;
        }
        self.pane_tree.active_tab_ids().into_iter().any(|tab_id| {
            self.tab_by_id(tab_id)
                .is_some_and(|tab| matches!(tab.kind, MainTabKind::Core(MainView::Settings)))
        })
    }

    fn spawn_prompt_external_poll_worker(
        &mut self,
        now: Instant,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        use super::super::messages::{PromptExternalPollOutcome, PromptSettingsMessage};

        if self.settings.prompts.external_poll_in_flight
            || self
                .settings
                .prompts
                .next_external_poll
                .is_some_and(|deadline| now < deadline)
        {
            return;
        }
        let Some(catalog) = self.settings.prompts.catalog.as_ref() else {
            return;
        };
        self.settings.prompts.external_poll_in_flight = true;
        self.settings.prompts.next_external_poll = Some(now + PROMPT_EXTERNAL_POLL_INTERVAL);
        let generation = self.settings.prompts.generation;
        let path = catalog.path();
        let owner_root = catalog.owner_root().to_path_buf();
        let previous_signature = self.settings.prompts.external_signature;
        let pending_family_draft = self.settings.prompts.pending_family_draft();
        let selected_id = self.selected_prompt_id();
        let current_catalog = pending_family_draft.then(|| catalog.clone());
        let tx = app_tx.clone();
        tokio::spawn(async move {
            let outcome = tokio::task::spawn_blocking(move || {
                poll_external_prompt_change(
                    &path,
                    &owner_root,
                    previous_signature,
                    pending_family_draft,
                    selected_id.as_deref(),
                    current_catalog.as_ref(),
                )
            })
            .await
            .unwrap_or_else(|error| {
                PromptExternalPollOutcome::Error(format!(
                    "Checking prompt overrides failed: {error:#}"
                ))
            });
            let _ = tx.send(TuiMessage::PromptSettings(
                PromptSettingsMessage::ExternalPoll {
                    generation,
                    outcome,
                },
            ));
        });
    }

    pub(in crate::tui) fn prompt_modal_hit_at(&self, column: u16, row: u16) -> Option<PromptHit> {
        self.layout
            .prompt_hits
            .iter()
            .rev()
            .find(|hit| {
                matches!(
                    hit.kind,
                    PromptHitKind::ConfirmButton(_) | PromptHitKind::ConfirmBackdrop
                ) && point_in_rect(column, row, hit.area)
            })
            .copied()
    }

    pub(in crate::tui) fn handle_prompt_mouse_down(
        &mut self,
        hit: PromptHit,
        column: u16,
        row: u16,
    ) {
        if self.settings.prompts.confirmation.is_some() {
            if let PromptHitKind::ConfirmButton(index) = hit.kind {
                self.activate_prompt_confirmation_button(index);
            }
            return;
        }
        self.activate_tab_by_id(hit.tab_id);
        if self.settings.prompts.external_conflict {
            match hit.kind {
                PromptHitKind::HeaderAction(PromptHeaderAction::ReloadExternal) => {
                    let id = self.selected_prompt_id();
                    if let Err(error) = self.reload_prompt_catalog(id.as_deref()) {
                        self.error_message =
                            Some(format!("Reloading prompt catalog failed: {error:#}"));
                    }
                }
                PromptHitKind::HeaderAction(PromptHeaderAction::OverwriteExternal) => {
                    if let Err(error) = self.save_prompt_draft(PromptSave::OverwriteExternal) {
                        self.error_message = Some(format!("Saving prompt failed: {error:#}"));
                    }
                }
                PromptHitKind::NarrowRegion(show_workspace) => {
                    if show_workspace {
                        self.focus_prompt_workspace();
                    } else {
                        self.settings.prompts.region = PromptSettingsRegion::List;
                    }
                }
                PromptHitKind::Page(page @ (SettingsPage::General | SettingsPage::GitHub)) => {
                    self.request_leave_prompt_settings(page);
                }
                _ => {}
            }
            return;
        }

        let double_click = self.record_click(ClickTarget::Prompt {
            pane_id: hit.pane_id,
            tab_id: hit.tab_id,
            kind: hit.kind,
        });
        match hit.kind {
            PromptHitKind::Page(page @ (SettingsPage::General | SettingsPage::GitHub)) => {
                self.request_leave_prompt_settings(page);
            }
            PromptHitKind::Page(SettingsPage::Prompts) => self.open_prompt_settings(),
            PromptHitKind::NarrowRegion(show_workspace) => {
                self.settings.prompts.search_editing = false;
                if show_workspace {
                    self.focus_prompt_workspace();
                } else {
                    self.settings.prompts.region = PromptSettingsRegion::List;
                }
            }
            PromptHitKind::Search => {
                self.settings.prompts.region = PromptSettingsRegion::List;
                self.request_start_prompt_search();
            }
            PromptHitKind::SearchClear => {
                self.settings.prompts.region = PromptSettingsRegion::List;
                self.settings.prompts.search_editing = false;
                if self.has_pending_prompt_draft() {
                    self.open_unsaved_changes_modal(PromptUnsavedAction::ClearSearch);
                } else {
                    self.settings.prompts.filter.clear();
                    self.sync_selection_after_filter_change();
                }
            }
            PromptHitKind::FilterChip(mode) => {
                self.settings.prompts.region = PromptSettingsRegion::List;
                self.settings.prompts.search_editing = false;
                if mode != self.settings.prompts.filter_mode {
                    if self.has_pending_prompt_draft() {
                        self.open_unsaved_changes_modal(PromptUnsavedAction::ChangeFilter(mode));
                    } else {
                        self.apply_prompt_filter_mode(mode);
                    }
                }
            }
            PromptHitKind::ListViewport => {
                self.settings.prompts.region = PromptSettingsRegion::List;
                self.settings.prompts.search_editing = false;
            }
            PromptHitKind::GroupHeader(visible_index) => {
                self.settings.prompts.region = PromptSettingsRegion::List;
                self.settings.prompts.search_editing = false;
                let presentation = self.prompt_presentation();
                if let Some(catalog_list::PromptVisibleRow::Group { category, .. }) =
                    presentation.visible_rows.get(visible_index)
                {
                    let category = category.clone();
                    let target = PromptListItem::Group(category.clone());
                    if self.settings.prompts.selected_item.as_ref() != Some(&target)
                        && self.has_pending_prompt_draft()
                    {
                        self.open_unsaved_changes_modal(PromptUnsavedAction::ToggleGroup(category));
                    } else {
                        self.toggle_prompt_group_fold(&category);
                        let _ = self.load_selected_prompt_item(Some(target));
                        self.ensure_prompt_list_selection_visible();
                    }
                }
            }
            PromptHitKind::PromptRow(visible_index) => {
                self.settings.prompts.region = PromptSettingsRegion::List;
                self.settings.prompts.search_editing = false;
                let presentation = self.prompt_presentation();
                if let Some(catalog_list::PromptVisibleRow::Entry { row_id, .. }) =
                    presentation.visible_rows.get(visible_index)
                {
                    let target = PromptListItem::Entry(row_id.clone());
                    if self.settings.prompts.selected_item.as_ref() != Some(&target) {
                        self.request_prompt_item_selection(target.clone());
                    }
                    if double_click
                        && self.settings.prompts.confirmation.is_none()
                        && self.settings.prompts.selected_item.as_ref() == Some(&target)
                    {
                        self.settings.prompts.workspace_tab = PromptWorkspaceTab::Template;
                        self.settings.prompts.region = PromptSettingsRegion::Editor;
                        self.ensure_prompt_editor_cursor_visible();
                    }
                }
            }
            PromptHitKind::WorkspaceTab(tab) => {
                self.settings.prompts.search_editing = false;
                self.settings.prompts.workspace_tab = tab;
                if let Some(ref_tab) = tab.to_reference_tab() {
                    self.settings.prompts.reference_tab = ref_tab;
                    self.settings.prompts.region = PromptSettingsRegion::Reference;
                } else {
                    self.settings.prompts.region = PromptSettingsRegion::Editor;
                }
            }
            PromptHitKind::ReferenceTab(tab) => {
                self.settings.prompts.search_editing = false;
                self.settings.prompts.reference_tab = tab;
                self.settings.prompts.region = PromptSettingsRegion::Reference;
            }
            PromptHitKind::HeaderAction(action) => {
                self.settings.prompts.search_editing = false;
                self.handle_prompt_header_action(action);
            }
            PromptHitKind::EditorBody => {
                self.settings.prompts.search_editing = false;
                self.settings.prompts.workspace_tab = PromptWorkspaceTab::Template;
                self.settings.prompts.region = PromptSettingsRegion::Editor;
                self.settings.prompts.cursor =
                    self.prompt_editor_cursor_from_mouse(hit.area, column, row);
            }
            PromptHitKind::VariableChip(index) | PromptHitKind::VariableInsert(index) => {
                self.settings.prompts.search_editing = false;
                self.insert_prompt_variable_at(index);
            }
            PromptHitKind::ReferenceViewport => {
                self.settings.prompts.search_editing = false;
                self.settings.prompts.region = PromptSettingsRegion::Reference;
            }
            PromptHitKind::VariableRow(index) => {
                self.settings.prompts.search_editing = false;
                self.settings.prompts.region = PromptSettingsRegion::Reference;
                self.settings.prompts.reference_tab = PromptReferenceTab::Variables;
                if self.settings.prompts.layout_mode != PromptLayoutMode::Wide {
                    self.settings.prompts.workspace_tab = PromptWorkspaceTab::Variables;
                }
                self.settings.prompts.variable_selected = index;
                if double_click {
                    self.insert_selected_prompt_variable();
                }
            }
            PromptHitKind::PreviewMemberCycle => {
                self.settings.prompts.search_editing = false;
                self.settings.prompts.region = PromptSettingsRegion::Reference;
                self.cycle_preview_member(1);
            }
            PromptHitKind::MemberRow(index) => {
                self.settings.prompts.search_editing = false;
                self.settings.prompts.region = PromptSettingsRegion::Reference;
                self.settings.prompts.reference_tab = PromptReferenceTab::Uses;
                if self.settings.prompts.layout_mode != PromptLayoutMode::Wide {
                    self.settings.prompts.workspace_tab = PromptWorkspaceTab::Uses;
                }
                self.request_prompt_member_selection(index);
            }
            PromptHitKind::ConfirmButton(_) | PromptHitKind::ConfirmBackdrop => {}
        }
    }

    pub(in crate::tui) fn handle_prompt_mouse_wheel(
        &mut self,
        hit: PromptHit,
        delta: isize,
    ) -> bool {
        if self.settings.prompts.confirmation.is_some() {
            self.scroll_prompt_confirmation_modal(delta);
            return true;
        }
        match hit.kind {
            PromptHitKind::ListViewport
            | PromptHitKind::GroupHeader(_)
            | PromptHitKind::PromptRow(_) => {
                let area = self
                    .related_prompt_hit_area(&hit, PromptHitKind::ListViewport)
                    .unwrap_or(hit.area);
                self.scroll_prompt_list(area, delta);
                true
            }
            PromptHitKind::EditorBody | PromptHitKind::VariableChip(_) => {
                let area = self
                    .related_prompt_hit_area(&hit, PromptHitKind::EditorBody)
                    .unwrap_or(hit.area);
                self.scroll_prompt_editor(area, delta.saturating_mul(PROMPT_VIEWPORT_WHEEL_ROWS));
                true
            }
            PromptHitKind::ReferenceViewport
            | PromptHitKind::VariableRow(_)
            | PromptHitKind::VariableInsert(_)
            | PromptHitKind::MemberRow(_)
            | PromptHitKind::PreviewMemberCycle => {
                let area = self
                    .related_prompt_hit_area(&hit, PromptHitKind::ReferenceViewport)
                    .unwrap_or(hit.area);
                self.scroll_prompt_reference(
                    area,
                    delta.saturating_mul(PROMPT_VIEWPORT_WHEEL_ROWS),
                );
                true
            }
            PromptHitKind::Page(_)
            | PromptHitKind::NarrowRegion(_)
            | PromptHitKind::Search
            | PromptHitKind::SearchClear
            | PromptHitKind::FilterChip(_)
            | PromptHitKind::WorkspaceTab(_)
            | PromptHitKind::ReferenceTab(_)
            | PromptHitKind::HeaderAction(_)
            | PromptHitKind::ConfirmButton(_)
            | PromptHitKind::ConfirmBackdrop => true,
        }
    }

    fn handle_prompt_header_action(&mut self, action: PromptHeaderAction) {
        match action {
            PromptHeaderAction::Save => {
                if let Err(error) = self.save_prompt_draft(PromptSave::Normal) {
                    self.error_message = Some(format!("Saving prompt failed: {error:#}"));
                }
            }
            PromptHeaderAction::Discard => self.discard_current_prompt_draft(),
            PromptHeaderAction::Reset => self.request_reset_current_prompt(),
            PromptHeaderAction::KeepDrift => self.acknowledge_current_prompt_drift(),
            PromptHeaderAction::CompareDiff => {
                self.settings.prompts.reference_tab = PromptReferenceTab::Diff;
                if self.settings.prompts.layout_mode != PromptLayoutMode::Wide {
                    self.settings.prompts.workspace_tab = PromptWorkspaceTab::Diff;
                }
                self.settings.prompts.region = PromptSettingsRegion::Reference;
            }
            PromptHeaderAction::InspectUses => {
                if self
                    .selected_prompt_family_entry()
                    .is_some_and(|e| e.members.len() > 1)
                {
                    self.settings.prompts.reference_tab = PromptReferenceTab::Uses;
                    if self.settings.prompts.layout_mode != PromptLayoutMode::Wide {
                        self.settings.prompts.workspace_tab = PromptWorkspaceTab::Uses;
                    }
                    self.settings.prompts.region = PromptSettingsRegion::Reference;
                }
            }
            PromptHeaderAction::ReloadExternal => {
                let id = self.selected_prompt_id();
                if let Err(error) = self.reload_prompt_catalog(id.as_deref()) {
                    self.error_message =
                        Some(format!("Reloading prompt catalog failed: {error:#}"));
                }
            }
            PromptHeaderAction::OverwriteExternal => {
                if let Err(error) = self.save_prompt_draft(PromptSave::OverwriteExternal) {
                    self.error_message = Some(format!("Saving prompt failed: {error:#}"));
                }
            }
            PromptHeaderAction::ToggleSelectedGroup => {
                if let Some(category) = self
                    .settings
                    .prompts
                    .selected_group_name()
                    .map(str::to_owned)
                {
                    self.toggle_prompt_group_fold(&category);
                }
            }
            PromptHeaderAction::ResetSelectedGroup => self.request_reset_group_prompt(),
        }
    }

    fn cycle_prompt_region(&mut self, forward: bool) {
        if self.settings.prompts.selected_group_name().is_some() {
            self.settings.prompts.region = match self.settings.prompts.region {
                PromptSettingsRegion::List => PromptSettingsRegion::Reference,
                PromptSettingsRegion::Editor | PromptSettingsRegion::Reference => {
                    PromptSettingsRegion::List
                }
            };
            return;
        }
        let next = if forward {
            self.settings.prompts.region.next()
        } else {
            self.settings.prompts.region.previous()
        };
        self.settings.prompts.region = next;
        if self.settings.prompts.layout_mode != PromptLayoutMode::Wide {
            match next {
                PromptSettingsRegion::Editor => {
                    self.settings.prompts.workspace_tab = PromptWorkspaceTab::Template;
                }
                PromptSettingsRegion::Reference => {
                    self.settings.prompts.workspace_tab =
                        PromptWorkspaceTab::from_reference_tab(self.settings.prompts.reference_tab);
                }
                PromptSettingsRegion::List => {}
            }
        }
    }

    fn focus_prompt_workspace(&mut self) {
        if self.settings.prompts.selected_group_name().is_some() {
            self.settings.prompts.region = PromptSettingsRegion::Reference;
        } else if self.settings.prompts.workspace_tab == PromptWorkspaceTab::Template {
            self.settings.prompts.region = PromptSettingsRegion::Editor;
        } else {
            self.settings.prompts.region = PromptSettingsRegion::Reference;
        }
    }

    fn handle_prompt_list_key(&mut self, key: KeyEvent) {
        let presentation = self.prompt_presentation();
        if presentation.visible_rows.is_empty() {
            return;
        }
        let current = presentation
            .visible_index_for_item(self.settings.prompts.selected_item.as_ref())
            .unwrap_or(0);
        let current_row = presentation.visible_rows.get(current).cloned();

        match key.code {
            KeyCode::Down => {
                let next = next_index(current, presentation.visible_rows.len());
                if let Some(row) = presentation.visible_rows.get(next) {
                    self.request_prompt_item_selection(row.to_list_item());
                    self.ensure_prompt_list_selection_visible();
                }
            }
            KeyCode::Up => {
                let prev = previous_index(current, presentation.visible_rows.len());
                if let Some(row) = presentation.visible_rows.get(prev) {
                    self.request_prompt_item_selection(row.to_list_item());
                    self.ensure_prompt_list_selection_visible();
                }
            }
            KeyCode::Home => {
                if let Some(row) = presentation.visible_rows.first() {
                    self.request_prompt_item_selection(row.to_list_item());
                    self.ensure_prompt_list_selection_visible();
                }
            }
            KeyCode::End => {
                if let Some(row) = presentation.visible_rows.last() {
                    self.request_prompt_item_selection(row.to_list_item());
                    self.ensure_prompt_list_selection_visible();
                }
            }
            KeyCode::PageUp => {
                let page = self
                    .active_prompt_hit_area(PromptHitKind::ListViewport)
                    .map(|area| usize::from(area.height).saturating_sub(1).max(1))
                    .unwrap_or(8);
                let next = current.saturating_sub(page);
                if let Some(row) = presentation.visible_rows.get(next) {
                    self.request_prompt_item_selection(row.to_list_item());
                    self.ensure_prompt_list_selection_visible();
                }
            }
            KeyCode::PageDown => {
                let page = self
                    .active_prompt_hit_area(PromptHitKind::ListViewport)
                    .map(|area| usize::from(area.height).saturating_sub(1).max(1))
                    .unwrap_or(8);
                let next = current
                    .saturating_add(page)
                    .min(presentation.visible_rows.len().saturating_sub(1));
                if let Some(row) = presentation.visible_rows.get(next) {
                    self.request_prompt_item_selection(row.to_list_item());
                    self.ensure_prompt_list_selection_visible();
                }
            }
            KeyCode::Enter => match current_row {
                Some(catalog_list::PromptVisibleRow::Group { category, .. }) => {
                    self.toggle_prompt_group_fold(&category);
                }
                Some(catalog_list::PromptVisibleRow::Entry { .. }) => {
                    self.settings.prompts.workspace_tab = PromptWorkspaceTab::Template;
                    self.settings.prompts.region = PromptSettingsRegion::Editor;
                    self.ensure_prompt_editor_cursor_visible();
                }
                None => {}
            },
            KeyCode::Char(' ') => {
                if let Some(catalog_list::PromptVisibleRow::Group { category, .. }) = current_row {
                    self.toggle_prompt_group_fold(&category);
                }
            }
            KeyCode::Right => match current_row {
                Some(catalog_list::PromptVisibleRow::Group {
                    category,
                    expanded,
                    group_index,
                }) => {
                    if !expanded && !self.settings.prompts.auto_expand_groups() {
                        self.settings.prompts.collapsed_groups.remove(&category);
                    } else if let Some((first_id, _)) = presentation
                        .groups
                        .get(group_index)
                        .and_then(|g| g.entries.first())
                    {
                        self.request_prompt_item_selection(PromptListItem::Entry(first_id.clone()));
                        self.ensure_prompt_list_selection_visible();
                    }
                }
                Some(catalog_list::PromptVisibleRow::Entry { .. }) => {
                    self.settings.prompts.workspace_tab = PromptWorkspaceTab::Template;
                    self.settings.prompts.region = PromptSettingsRegion::Editor;
                    self.ensure_prompt_editor_cursor_visible();
                }
                None => {}
            },
            KeyCode::Left => match current_row {
                Some(catalog_list::PromptVisibleRow::Group {
                    category, expanded, ..
                }) => {
                    if expanded && !self.settings.prompts.auto_expand_groups() {
                        self.settings.prompts.collapsed_groups.insert(category);
                    }
                }
                Some(catalog_list::PromptVisibleRow::Entry { row_id, .. }) => {
                    if let Some(category) = presentation.group_for_entry(&row_id) {
                        self.request_prompt_item_selection(PromptListItem::Group(
                            category.to_owned(),
                        ));
                        self.ensure_prompt_list_selection_visible();
                    }
                }
                None => {}
            },
            _ => {}
        }
    }

    fn handle_prompt_reference_key(&mut self, key: KeyEvent) {
        if let Some(category) = self
            .settings
            .prompts
            .selected_group_name()
            .map(str::to_owned)
        {
            match key.code {
                KeyCode::Esc => self.settings.prompts.region = PromptSettingsRegion::List,
                KeyCode::Up => {
                    self.settings.prompts.group_overview_scroll = self
                        .settings
                        .prompts
                        .group_overview_scroll
                        .saturating_sub(1);
                }
                KeyCode::Down => {
                    self.settings.prompts.group_overview_scroll = self
                        .settings
                        .prompts
                        .group_overview_scroll
                        .saturating_add(1);
                }
                KeyCode::PageUp => {
                    self.settings.prompts.group_overview_scroll = self
                        .settings
                        .prompts
                        .group_overview_scroll
                        .saturating_sub(8);
                }
                KeyCode::PageDown => {
                    self.settings.prompts.group_overview_scroll = self
                        .settings
                        .prompts
                        .group_overview_scroll
                        .saturating_add(8);
                }
                KeyCode::Enter | KeyCode::Char(' ') => self.toggle_prompt_group_fold(&category),
                _ => {}
            }
            return;
        }

        let has_multi = self
            .selected_prompt_family_entry()
            .is_some_and(|e| e.members.len() > 1);
        let active_tab = self.active_reference_tab();
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);

        match key.code {
            KeyCode::Esc => self.settings.prompts.region = PromptSettingsRegion::List,
            KeyCode::Char('[') => self.switch_reference_tab(false, has_multi),
            KeyCode::Char(']') => self.switch_reference_tab(true, has_multi),
            KeyCode::Left if shift => self.switch_reference_tab(false, has_multi),
            KeyCode::Right if shift => self.switch_reference_tab(true, has_multi),
            KeyCode::Left => {
                if active_tab == PromptReferenceTab::Preview && has_multi {
                    self.cycle_preview_member(-1);
                } else {
                    self.switch_reference_tab(false, has_multi);
                }
            }
            KeyCode::Right => {
                if active_tab == PromptReferenceTab::Preview && has_multi {
                    self.cycle_preview_member(1);
                } else {
                    self.switch_reference_tab(true, has_multi);
                }
            }
            KeyCode::Up => match active_tab {
                PromptReferenceTab::Uses => {
                    let next = self.settings.prompts.member_selected.saturating_sub(1);
                    self.request_prompt_member_selection(next);
                }
                PromptReferenceTab::Variables => {
                    self.settings.prompts.variable_selected =
                        self.settings.prompts.variable_selected.saturating_sub(1);
                    self.ensure_prompt_variable_selection_visible();
                }
                _ => {
                    let mode = active_tab.index();
                    self.settings.prompts.reference_scrolls[mode] =
                        self.settings.prompts.reference_scrolls[mode].saturating_sub(1);
                }
            },
            KeyCode::Down => match active_tab {
                PromptReferenceTab::Uses => {
                    let count = self
                        .selected_prompt_family_definition()
                        .map(|family| family.member_ids.len())
                        .unwrap_or_default();
                    let next = next_index(self.settings.prompts.member_selected, count);
                    self.request_prompt_member_selection(next);
                }
                PromptReferenceTab::Variables => {
                    let count = self
                        .selected_prompt_definition()
                        .map(|definition| definition.supported_variables.len())
                        .unwrap_or_default();
                    self.settings.prompts.variable_selected =
                        next_index(self.settings.prompts.variable_selected, count);
                    self.ensure_prompt_variable_selection_visible();
                }
                _ => {
                    let area = self.active_prompt_hit_area(PromptHitKind::ReferenceViewport);
                    if let Some(area) = area {
                        self.scroll_prompt_reference(area, 1);
                    } else {
                        let mode = active_tab.index();
                        self.settings.prompts.reference_scrolls[mode] =
                            self.settings.prompts.reference_scrolls[mode].saturating_add(1);
                    }
                }
            },
            KeyCode::PageUp => {
                let area = self.active_prompt_hit_area(PromptHitKind::ReferenceViewport);
                let step = area
                    .map(|a| a.height.saturating_sub(1).max(1) as isize)
                    .unwrap_or(8);
                if let Some(area) = area {
                    self.scroll_prompt_reference(area, -step);
                } else {
                    let mode = active_tab.index();
                    self.settings.prompts.reference_scrolls[mode] =
                        self.settings.prompts.reference_scrolls[mode].saturating_sub(step as usize);
                }
            }
            KeyCode::PageDown => {
                let area = self.active_prompt_hit_area(PromptHitKind::ReferenceViewport);
                let step = area
                    .map(|a| a.height.saturating_sub(1).max(1) as isize)
                    .unwrap_or(8);
                if let Some(area) = area {
                    self.scroll_prompt_reference(area, step);
                } else {
                    let mode = active_tab.index();
                    self.settings.prompts.reference_scrolls[mode] =
                        self.settings.prompts.reference_scrolls[mode].saturating_add(step as usize);
                }
            }
            KeyCode::Enter => match active_tab {
                PromptReferenceTab::Variables => self.insert_selected_prompt_variable(),
                PromptReferenceTab::Preview if has_multi => self.cycle_preview_member(1),
                _ => {}
            },
            KeyCode::Char(' ') if active_tab == PromptReferenceTab::Preview && has_multi => {
                self.cycle_preview_member(1);
            }
            _ => {}
        }
    }

    fn switch_reference_tab(&mut self, forward: bool, has_multi: bool) {
        let current = self.active_reference_tab();
        let next = if forward {
            current.next(has_multi)
        } else {
            current.previous(has_multi)
        };
        self.settings.prompts.reference_tab = next;
        if self.settings.prompts.layout_mode != PromptLayoutMode::Wide {
            self.settings.prompts.workspace_tab = PromptWorkspaceTab::from_reference_tab(next);
        }
    }

    fn active_reference_tab(&self) -> PromptReferenceTab {
        if self.settings.prompts.layout_mode == PromptLayoutMode::Wide {
            self.settings.prompts.reference_tab
        } else {
            self.settings
                .prompts
                .workspace_tab
                .to_reference_tab()
                .unwrap_or(self.settings.prompts.reference_tab)
        }
    }

    fn sanitize_prompt_tabs(&mut self) {
        let has_multi = self
            .selected_prompt_family_entry()
            .is_some_and(|e| e.members.len() > 1);
        if !has_multi {
            if self.settings.prompts.reference_tab == PromptReferenceTab::Uses {
                self.settings.prompts.reference_tab = PromptReferenceTab::Variables;
            }
            if self.settings.prompts.workspace_tab == PromptWorkspaceTab::Uses {
                self.settings.prompts.workspace_tab = PromptWorkspaceTab::Variables;
            }
        }
    }

    fn toggle_prompt_group_fold(&mut self, category: &str) {
        if self.settings.prompts.auto_expand_groups() {
            return;
        }
        if !self.settings.prompts.collapsed_groups.remove(category) {
            self.settings
                .prompts
                .collapsed_groups
                .insert(category.to_owned());
        }
    }

    fn has_pending_prompt_draft(&self) -> bool {
        self.owns_workspace() && self.settings.prompts.pending_family_draft()
    }

    fn request_start_prompt_search(&mut self) {
        if self.has_pending_prompt_draft() {
            self.open_unsaved_changes_modal(PromptUnsavedAction::StartSearch);
        } else {
            self.settings.prompts.search_editing = true;
            self.settings.prompts.region = PromptSettingsRegion::List;
        }
    }

    fn apply_prompt_filter_mode(&mut self, mode: PromptFilterMode) {
        self.settings.prompts.filter_mode = mode;
        self.sync_selection_after_filter_change();
    }

    fn sync_selection_after_filter_change(&mut self) {
        let presentation = self.prompt_presentation();
        self.settings.prompts.list_scroll = 0;
        let current_still_visible =
            self.settings
                .prompts
                .selected_entry_row_id()
                .is_some_and(|id| {
                    presentation
                        .visible_index_for_item(Some(&PromptListItem::Entry(id.clone())))
                        .is_some()
                });
        if !current_still_visible {
            let next = presentation
                .first_visible_entry_row_id()
                .map(PromptListItem::Entry)
                .or_else(|| {
                    presentation
                        .visible_rows
                        .first()
                        .map(catalog_list::PromptVisibleRow::to_list_item)
                });
            let _ = self.load_selected_prompt_item(next);
        }
        self.ensure_prompt_list_selection_visible();
    }

    fn request_leave_prompt_settings(&mut self, page: SettingsPage) {
        if !self.request_prompt_settings_continuation(PromptSettingsContinuation::Page(page)) {
            self.settings.page = page;
        }
    }

    pub(in crate::tui) fn request_prompt_settings_continuation(
        &mut self,
        continuation: PromptSettingsContinuation,
    ) -> bool {
        let active_settings = self
            .active_pane_tab()
            .is_some_and(|tab| matches!(tab.kind, MainTabKind::Core(MainView::Settings)));
        if (active_settings || matches!(continuation, PromptSettingsContinuation::Page(_)))
            && self.settings.page == SettingsPage::Prompts
            && self.has_pending_prompt_draft()
        {
            self.open_unsaved_changes_modal(PromptUnsavedAction::Continue(continuation));
            true
        } else {
            false
        }
    }

    fn open_unsaved_changes_modal(&mut self, action: PromptUnsavedAction) {
        let title = self
            .selected_prompt_family_entry()
            .map(|entry| catalog_list::prompt_entry_title(&entry).to_owned())
            .unwrap_or_else(|| "Selected prompt".to_owned());
        let has_warnings = !self.settings.prompts.draft_warnings.is_empty()
            && !warnings_are_acknowledged(
                &self.settings.prompts.draft,
                &self.settings.prompts.draft_warnings,
                &self.settings.prompts.acknowledged_warnings,
            );
        let save_state = if self.settings.prompts.external_conflict {
            PromptUnsavedSaveState::BlockedExternalConflict
        } else if self.settings.prompts.validation_error.is_some() {
            PromptUnsavedSaveState::BlockedError
        } else if self.settings.prompts.source_mixed {
            PromptUnsavedSaveState::BlockedMixed
        } else if has_warnings {
            PromptUnsavedSaveState::WithWarnings
        } else if self.owns_workspace() && self.selected_prompt_id().is_some() {
            PromptUnsavedSaveState::Clean
        } else {
            PromptUnsavedSaveState::BlockedError
        };
        self.settings.prompts.confirmation = Some(PromptConfirmationModal::new(
            PromptConfirmationKind::UnsavedChanges {
                title,
                save_state,
                action,
            },
        ));
    }

    fn execute_prompt_unsaved_action(&mut self, action: PromptUnsavedAction) -> Result<()> {
        match action {
            PromptUnsavedAction::Continue(continuation) => {
                self.execute_prompt_settings_continuation(continuation);
                Ok(())
            }
            PromptUnsavedAction::SelectItem(item) => {
                self.load_selected_prompt_item(Some(item))?;
                self.ensure_prompt_list_selection_visible();
                Ok(())
            }
            PromptUnsavedAction::ToggleGroup(category) => {
                self.toggle_prompt_group_fold(&category);
                self.load_selected_prompt_item(Some(PromptListItem::Group(category)))?;
                self.ensure_prompt_list_selection_visible();
                Ok(())
            }
            PromptUnsavedAction::SelectMember(index) => {
                self.load_selected_prompt_member_draft(index)
            }
            PromptUnsavedAction::StartSearch => {
                self.settings.prompts.search_editing = true;
                self.settings.prompts.region = PromptSettingsRegion::List;
                Ok(())
            }
            PromptUnsavedAction::ClearSearch => {
                self.settings.prompts.filter.clear();
                self.settings.prompts.search_editing = false;
                self.sync_selection_after_filter_change();
                Ok(())
            }
            PromptUnsavedAction::ChangeFilter(mode) => {
                self.apply_prompt_filter_mode(mode);
                Ok(())
            }
        }
    }

    fn execute_prompt_settings_continuation(&mut self, continuation: PromptSettingsContinuation) {
        match continuation {
            PromptSettingsContinuation::Page(page) => self.settings.page = page,
            PromptSettingsContinuation::ActivateTab(tab_id) => self.activate_tab_by_id(tab_id),
            PromptSettingsContinuation::OpenFile(path, mode) => {
                self.open_file_with_mode(path, mode)
            }
            PromptSettingsContinuation::OpenDiff(target, mode) => {
                self.open_diff_with_mode(*target, mode)
            }
            PromptSettingsContinuation::OpenCore(view) => self.open_core_tab(view),
            PromptSettingsContinuation::CloseTab(tab_id) => self.close_tab_by_id(tab_id),
            PromptSettingsContinuation::ClosePane(pane_id) => {
                if self.active_pane_id == pane_id {
                    self.close_active_pane();
                }
            }
        }
    }

    fn request_prompt_item_selection(&mut self, item: PromptListItem) {
        if self.settings.prompts.selected_item.as_ref() == Some(&item) {
            return;
        }
        if self.has_pending_prompt_draft() {
            self.open_unsaved_changes_modal(PromptUnsavedAction::SelectItem(item));
        } else if let Err(error) = self.load_selected_prompt_item(Some(item)) {
            self.error_message = Some(format!("Selecting prompt failed: {error:#}"));
        }
    }

    fn request_prompt_member_selection(&mut self, index: usize) {
        let Some(entry) = self.selected_prompt_family_entry() else {
            return;
        };
        if index >= entry.members.len() || index == self.settings.prompts.member_selected {
            return;
        }
        if !entry.mixed {
            // Non-mixed shared family: all members share the exact same template, so switching
            // member only updates Preview context without altering or losing the draft.
            self.settings.prompts.member_selected = index;
            self.settings.prompts.reference_scrolls[PromptReferenceTab::Preview.index()] = 0;
            return;
        }
        if self.has_pending_prompt_draft() {
            self.open_unsaved_changes_modal(PromptUnsavedAction::SelectMember(index));
        } else if let Err(error) = self.load_selected_prompt_member_draft(index) {
            self.error_message = Some(format!("Selecting prompt member failed: {error:#}"));
        }
    }

    fn cycle_preview_member(&mut self, delta: isize) {
        let count = self
            .selected_prompt_family_entry()
            .map(|e| e.members.len())
            .unwrap_or(0);
        if count <= 1 {
            return;
        }
        let next = ((self.settings.prompts.member_selected as isize + delta)
            .rem_euclid(count as isize)) as usize;
        self.settings.prompts.member_selected = next;
        self.settings.prompts.reference_scrolls[PromptReferenceTab::Preview.index()] = 0;
    }

    fn load_selected_prompt_member_draft(&mut self, index: usize) -> Result<()> {
        let entry = self
            .selected_prompt_family_entry()
            .ok_or_else(|| anyhow!("no prompt family is selected"))?;
        if index >= entry.members.len() {
            bail!("prompt family member index {index} is unavailable");
        }
        self.settings.prompts.member_selected = index;
        self.settings.prompts.editor_scroll = 0;
        self.reset_prompt_reference_offsets();
        self.apply_prompt_draft_from_entry(&entry, true);
        Ok(())
    }

    fn apply_prompt_draft_from_entry(&mut self, entry: &PromptFamilyEntry, preserve_mixed: bool) {
        let selected_member = entry.members.get(self.settings.prompts.member_selected);
        self.settings.prompts.draft = selected_member
            .map(|member| member.entry.effective_template.clone())
            .unwrap_or_else(|| entry.effective_template.clone());
        self.settings.prompts.cursor = self.settings.prompts.draft.chars().count();
        self.settings.prompts.source_template_hash =
            prompt_content_hash(&self.settings.prompts.draft);
        self.settings.prompts.acknowledged_warnings = selected_member
            .and_then(|member| member.entry.override_value.as_ref())
            .map(|value| value.acknowledged_warnings.clone())
            .unwrap_or_default();
        self.settings.prompts.undo.clear();
        self.settings.prompts.redo.clear();
        self.settings.prompts.source_mixed = preserve_mixed && entry.mixed;
        self.settings.prompts.external_conflict = false;
        self.validate_prompt_draft();
    }

    fn reload_prompt_catalog(&mut self, preferred_id: Option<&str>) -> Result<()> {
        let catalog = PromptCatalog::load_from_owner(&self.state_dir)?;
        let signature = prompt_file_signature_for_path(&catalog.path());
        self.apply_reloaded_prompt_catalog(catalog, signature, preferred_id);
        Ok(())
    }

    fn apply_reloaded_prompt_catalog(
        &mut self,
        catalog: PromptCatalog,
        signature: Option<(u64, u64)>,
        preferred_id: Option<&str>,
    ) {
        self.settings.prompts.generation = self.settings.prompts.generation.wrapping_add(1);
        self.settings.prompts.external_poll_in_flight = false;
        self.settings.prompts.catalog = Some(catalog);
        self.reset_prompt_reference_offsets();
        self.settings.prompts.external_signature = signature;
        let presentation = self.prompt_presentation();

        let target = preferred_id
            .and_then(|id| {
                let family = PromptFamilyRowId::Family(id.to_owned());
                if presentation.entry(&family).is_some() {
                    return Some(PromptListItem::Entry(family));
                }
                let orphan = PromptFamilyRowId::Orphan(id.to_owned());
                if presentation.entry(&orphan).is_some() {
                    return Some(PromptListItem::Entry(orphan));
                }
                None
            })
            .or_else(|| {
                let existing = self.settings.prompts.selected_item.as_ref()?;
                match existing {
                    PromptListItem::Group(cat) if presentation.group(cat).is_some() => {
                        Some(existing.clone())
                    }
                    PromptListItem::Entry(row_id) if presentation.entry(row_id).is_some() => {
                        Some(existing.clone())
                    }
                    _ => None,
                }
            })
            .or_else(|| {
                let plan = PromptFamilyRowId::Family("shared.plan".to_owned());
                presentation
                    .entry(&plan)
                    .map(|_| PromptListItem::Entry(plan))
            })
            .or_else(|| {
                presentation
                    .first_visible_entry_row_id()
                    .map(PromptListItem::Entry)
            })
            .or_else(|| {
                presentation
                    .visible_rows
                    .first()
                    .map(catalog_list::PromptVisibleRow::to_list_item)
            });

        let _ = self.load_selected_prompt_item(target);
    }

    fn load_selected_prompt_item(&mut self, item: Option<PromptListItem>) -> Result<()> {
        let same_item = self.settings.prompts.selected_item == item;
        self.settings.prompts.generation = self.settings.prompts.generation.wrapping_add(1);
        self.settings.prompts.selected_item = item.clone();
        self.settings.prompts.editor_scroll = 0;
        self.settings.prompts.group_overview_scroll = 0;
        self.reset_prompt_reference_offsets();
        self.settings.prompts.undo.clear();
        self.settings.prompts.redo.clear();
        self.settings.prompts.variable_selected = 0;
        self.settings.prompts.external_conflict = false;

        let Some(PromptListItem::Entry(row_id)) = item else {
            self.settings.prompts.member_selected = 0;
            self.settings.prompts.draft.clear();
            self.settings.prompts.cursor = 0;
            self.settings.prompts.source_template_hash.clear();
            self.settings.prompts.acknowledged_warnings.clear();
            self.settings.prompts.source_mixed = false;
            self.settings.prompts.validation_error = None;
            self.settings.prompts.draft_warnings.clear();
            if self.settings.prompts.region == PromptSettingsRegion::Editor {
                self.settings.prompts.region = PromptSettingsRegion::List;
            }
            return Ok(());
        };

        let Some(entry) = self.catalog_entry_for_row_id(&row_id) else {
            self.settings.prompts.member_selected = 0;
            self.settings.prompts.draft.clear();
            self.settings.prompts.cursor = 0;
            self.settings.prompts.source_template_hash.clear();
            self.settings.prompts.acknowledged_warnings.clear();
            self.settings.prompts.source_mixed = false;
            self.settings.prompts.validation_error = None;
            self.settings.prompts.draft_warnings.clear();
            return Ok(());
        };

        self.settings.prompts.member_selected = if same_item {
            self.settings
                .prompts
                .member_selected
                .min(entry.members.len().saturating_sub(1))
        } else {
            0
        };
        self.apply_prompt_draft_from_entry(&entry, true);
        self.sanitize_prompt_tabs();
        Ok(())
    }

    fn catalog_entry_for_row_id(&self, row_id: &PromptFamilyRowId) -> Option<PromptFamilyEntry> {
        let catalog = self.settings.prompts.catalog.as_ref()?;
        match row_id {
            PromptFamilyRowId::Family(id) => catalog.family_entry(id),
            PromptFamilyRowId::Orphan(id) => catalog.entry(id).and_then(|entry| {
                (entry.status == PromptEntryStatus::Orphaned).then_some(PromptFamilyEntry {
                    definition: None,
                    members: Vec::new(),
                    effective_template: entry.effective_template,
                    status: entry.status,
                    mixed: false,
                    warning: entry.warning,
                })
            }),
        }
    }

    fn prompt_presentation(&self) -> catalog_list::PromptPresentation {
        let Some(catalog) = &self.settings.prompts.catalog else {
            return catalog_list::PromptPresentation::build(
                Vec::new(),
                "",
                self.settings.prompts.filter_mode,
                &self.settings.prompts.collapsed_groups,
                None,
            );
        };
        let unsaved = self
            .settings
            .prompts
            .dirty()
            .then(|| self.settings.prompts.selected_entry_row_id())
            .flatten();
        catalog_list::PromptPresentation::build(
            catalog.family_entries(),
            &self.settings.prompts.filter,
            self.settings.prompts.filter_mode,
            &self.settings.prompts.collapsed_groups,
            unsaved,
        )
    }

    fn prompt_catalog_summary_counts(&self) -> Option<(usize, usize)> {
        let catalog = self.settings.prompts.catalog.as_ref()?;
        let unsaved = self
            .settings
            .prompts
            .dirty()
            .then(|| self.settings.prompts.selected_entry_row_id())
            .flatten();
        let entries = catalog.family_entries();
        let total = entries.len();
        let customized = entries
            .iter()
            .filter(|(id, entry)| {
                catalog_list::prompt_entry_is_customized(entry) || unsaved.is_some_and(|u| u == id)
            })
            .count();
        Some((total, customized))
    }

    fn selected_prompt_id(&self) -> Option<String> {
        match self.settings.prompts.selected_entry_row_id()? {
            PromptFamilyRowId::Family(id) => Some(id.clone()),
            PromptFamilyRowId::Orphan(_) => None,
        }
    }

    fn selected_prompt_family_entry(&self) -> Option<PromptFamilyEntry> {
        let row_id = self.settings.prompts.selected_entry_row_id()?;
        self.catalog_entry_for_row_id(row_id)
    }

    fn selected_prompt_family_definition(&self) -> Option<PromptFamilyDefinition> {
        self.selected_prompt_family_entry()
            .and_then(|entry| entry.definition)
    }

    fn selected_prompt_definition(&self) -> Option<crate::prompt_catalog::PromptDefinition> {
        self.selected_prompt_family_entry()
            .and_then(|entry| {
                entry
                    .members
                    .get(self.settings.prompts.member_selected)
                    .cloned()
            })
            .map(|member| member.definition)
    }

    fn validate_prompt_draft(&mut self) {
        let Some(id) = self.selected_prompt_id() else {
            self.settings.prompts.validation_error = None;
            self.settings.prompts.draft_warnings.clear();
            return;
        };
        let result = self
            .settings
            .prompts
            .catalog
            .as_ref()
            .expect("prompt catalog exists when an entry is selected")
            .validate_family_draft(&id, &self.settings.prompts.draft);
        match result {
            Ok(warnings) => {
                self.settings.prompts.validation_error = None;
                self.settings.prompts.draft_warnings = warnings;
            }
            Err(error) => {
                self.settings.prompts.validation_error = Some(error.to_string());
                self.settings.prompts.draft_warnings.clear();
            }
        }
    }

    fn save_prompt_draft(&mut self, action: PromptSave) -> Result<()> {
        if !self.ensure_workspace_owner("update prompt overrides") {
            return Ok(());
        }
        let Some(id) = self.selected_prompt_id() else {
            if self.settings.prompts.selected_entry_row_id().is_some() {
                bail!("orphaned prompt overrides are read-only");
            }
            return Ok(());
        };
        if !self.settings.prompts.pending_family_draft() {
            return Ok(());
        }
        if self.settings.prompts.validation_error.is_some() {
            bail!("template syntax is invalid; the draft remains unsaved");
        }
        let warnings = self.settings.prompts.draft_warnings.clone();
        let warnings_need_confirmation = !warnings.is_empty()
            && !warnings_are_acknowledged(
                &self.settings.prompts.draft,
                &warnings,
                &self.settings.prompts.acknowledged_warnings,
            );
        if action == PromptSave::Normal
            && (self.settings.prompts.source_mixed || warnings_need_confirmation)
        {
            let mixed_members = if self.settings.prompts.source_mixed {
                self.selected_prompt_family_entry()
                    .map(|entry| {
                        entry
                            .members
                            .iter()
                            .map(|member| {
                                format!(
                                    "{} ({})",
                                    inspector::member_call_site_label(member),
                                    member.definition.id
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            self.settings.prompts.confirmation = Some(PromptConfirmationModal::new(
                PromptConfirmationKind::ApplyWarnings {
                    warnings: if warnings_need_confirmation {
                        warnings
                    } else {
                        Vec::new()
                    },
                    mixed_members,
                },
            ));
            return Ok(());
        }
        let acknowledgments = if warnings.is_empty() {
            Vec::new()
        } else {
            warning_acknowledgments(&self.settings.prompts.draft, &warnings)
        };
        let title = self
            .selected_prompt_family_definition()
            .map(|def| def.title)
            .unwrap_or_else(|| id.clone());
        let catalog = self
            .settings
            .prompts
            .catalog
            .as_mut()
            .ok_or_else(|| anyhow!("prompt catalog is not loaded"))?;
        if action == PromptSave::OverwriteExternal {
            catalog.save_family_override_overwriting_external_change(
                &id,
                self.settings.prompts.draft.clone(),
                acknowledgments.clone(),
            )?;
        } else {
            catalog.save_family_override(
                &id,
                self.settings.prompts.draft.clone(),
                acknowledgments.clone(),
            )?;
        }
        self.settings.prompts.generation = self.settings.prompts.generation.wrapping_add(1);
        self.settings.prompts.source_template_hash =
            prompt_content_hash(&self.settings.prompts.draft);
        self.settings.prompts.acknowledged_warnings = acknowledgments;
        self.settings.prompts.source_mixed = false;
        self.settings.prompts.external_conflict = false;
        self.settings.prompts.external_signature = self.prompt_file_signature();
        self.status_message = Some(format!("Saved prompt '{title}'"));
        Ok(())
    }

    fn discard_current_prompt_draft(&mut self) {
        if !self.ensure_workspace_owner("update prompt overrides") {
            return;
        }
        if !self.settings.prompts.dirty() {
            return;
        }
        if let Some(entry) = self.selected_prompt_family_entry() {
            self.apply_prompt_draft_from_entry(&entry, true);
        }
        self.status_message = Some("Discarded unsaved prompt changes".to_owned());
    }

    fn discard_pending_prompt_draft_for_continuation(&mut self) {
        if let Some(entry) = self.selected_prompt_family_entry() {
            self.apply_prompt_draft_from_entry(&entry, false);
        } else {
            self.settings.prompts.source_mixed = false;
        }
    }

    fn request_reset_current_prompt(&mut self) {
        if !self.ensure_workspace_owner("update prompt overrides") {
            return;
        }
        let Some(entry) = self.selected_prompt_family_entry() else {
            return;
        };
        let Some(family) = entry.definition.as_ref() else {
            self.status_message = Some("Orphaned prompt overrides cannot be reset".to_owned());
            return;
        };
        if family.configured {
            self.status_message =
                Some("Configured automation prompts have no compiled reset target".to_owned());
            return;
        }
        if !catalog_list::prompt_entry_is_resettable_override(&entry)
            && !self.settings.prompts.dirty()
        {
            self.status_message = Some(format!(
                "Prompt '{}' already matches its built-in default",
                family.title
            ));
            return;
        }
        self.settings.prompts.confirmation = Some(PromptConfirmationModal::new(
            PromptConfirmationKind::ResetCurrent {
                title: family.title.clone(),
                member_count: family.member_ids.len(),
            },
        ));
    }

    fn request_reset_group_prompt(&mut self) {
        if !self.ensure_workspace_owner("update prompt overrides") {
            return;
        }
        let category = self
            .settings
            .prompts
            .selected_group_name()
            .map(str::to_owned)
            .or_else(|| {
                self.selected_prompt_family_definition()
                    .map(|def| def.category)
            });
        let Some(category) = category else {
            self.status_message = Some("Orphaned prompts have no group reset".to_owned());
            return;
        };
        if category == "Orphaned" || category == "Automation" {
            self.status_message = Some(format!("'{category}' prompts cannot be reset"));
            return;
        }
        let customized_count = self
            .settings
            .prompts
            .catalog
            .as_ref()
            .map(|catalog| {
                catalog
                    .family_entries()
                    .into_iter()
                    .filter(|(_, entry)| {
                        entry
                            .definition
                            .as_ref()
                            .is_some_and(|def| def.category == category)
                            && catalog_list::prompt_entry_is_resettable_override(entry)
                    })
                    .count()
            })
            .unwrap_or(0);
        if customized_count == 0 {
            self.status_message = Some(format!("No customized overrides to reset in {category}"));
            return;
        }
        self.settings.prompts.confirmation = Some(PromptConfirmationModal::new(
            PromptConfirmationKind::ResetGroup {
                category,
                customized_count,
            },
        ));
    }

    fn request_reset_all_prompts(&mut self) {
        if !self.ensure_workspace_owner("update prompt overrides") {
            return;
        }
        let customized_count = self
            .settings
            .prompts
            .catalog
            .as_ref()
            .map(|catalog| {
                catalog
                    .family_entries()
                    .into_iter()
                    .filter(|(_, entry)| catalog_list::prompt_entry_is_resettable_override(entry))
                    .count()
            })
            .unwrap_or(0);
        if customized_count == 0 {
            self.status_message = Some("No customized prompt overrides to reset".to_owned());
            return;
        }
        self.settings.prompts.confirmation = Some(PromptConfirmationModal::new(
            PromptConfirmationKind::ResetAll { customized_count },
        ));
    }

    fn reset_current_prompt(&mut self) -> Result<()> {
        if !self.ensure_workspace_owner("update prompt overrides") {
            return Ok(());
        }
        let entry = self
            .selected_prompt_family_entry()
            .ok_or_else(|| anyhow!("no prompt is selected"))?;
        let id = self
            .selected_prompt_id()
            .ok_or_else(|| anyhow!("no prompt is selected"))?;
        if !catalog_list::prompt_entry_is_resettable_override(&entry) {
            self.apply_prompt_draft_from_entry(&entry, true);
            self.status_message = Some(format!("Reset prompt {id}"));
            return Ok(());
        }
        self.settings
            .prompts
            .catalog
            .as_mut()
            .ok_or_else(|| anyhow!("prompt catalog is not loaded"))?
            .reset_family(&id)?;
        self.reload_prompt_catalog(Some(&id))?;
        self.status_message = Some(format!("Reset prompt {id}"));
        Ok(())
    }

    fn reset_prompt_group(&mut self, category: &str) -> Result<()> {
        if !self.ensure_workspace_owner("update prompt overrides") {
            return Ok(());
        }
        let preferred = self.selected_prompt_id();
        let count = self
            .settings
            .prompts
            .catalog
            .as_mut()
            .ok_or_else(|| anyhow!("prompt catalog is not loaded"))?
            .reset_family_category(category)?;
        self.reload_prompt_catalog(preferred.as_deref())?;
        self.status_message = Some(format!("Reset {count} prompt override(s) in {category}"));
        Ok(())
    }

    fn reset_all_prompts(&mut self) -> Result<()> {
        if !self.ensure_workspace_owner("update prompt overrides") {
            return Ok(());
        }
        let id = self.selected_prompt_id();
        let count = self
            .settings
            .prompts
            .catalog
            .as_mut()
            .ok_or_else(|| anyhow!("prompt catalog is not loaded"))?
            .reset_all()?;
        self.reload_prompt_catalog(id.as_deref())?;
        self.status_message = Some(format!("Reset {count} prompt override(s)"));
        Ok(())
    }

    fn acknowledge_current_prompt_drift(&mut self) {
        if !self.ensure_workspace_owner("update prompt overrides") {
            return;
        }
        if self.settings.prompts.dirty() {
            self.status_message =
                Some("Save or discard unsaved edits before clearing drift".to_owned());
            return;
        }
        let Some(id) = self.selected_prompt_id() else {
            return;
        };
        let title = self
            .selected_prompt_family_definition()
            .map(|def| def.title)
            .unwrap_or_else(|| id.clone());
        let result = self
            .settings
            .prompts
            .catalog
            .as_mut()
            .ok_or_else(|| anyhow!("prompt catalog is not loaded"))
            .and_then(|catalog| catalog.acknowledge_family_drift(&id));
        match result {
            Ok(()) => {
                self.settings.prompts.generation = self.settings.prompts.generation.wrapping_add(1);
                self.settings.prompts.external_signature = self.prompt_file_signature();
                self.status_message = Some(format!("Cleared drift for '{title}'"));
            }
            Err(error) => {
                self.error_message = Some(format!("Clearing prompt drift failed: {error:#}"));
            }
        }
    }

    fn prompt_file_signature(&self) -> Option<(u64, u64)> {
        let path = self.settings.prompts.catalog.as_ref()?.path();
        prompt_file_signature_for_path(&path)
    }

    fn detect_external_prompt_change(&mut self) -> bool {
        let Some(catalog) = self.settings.prompts.catalog.as_ref() else {
            return false;
        };
        let path = catalog.path();
        let owner_root = catalog.owner_root().to_path_buf();
        let selected_id = self.selected_prompt_id();
        let outcome = poll_external_prompt_change(
            &path,
            &owner_root,
            self.settings.prompts.external_signature,
            self.settings.prompts.pending_family_draft(),
            selected_id.as_deref(),
            Some(catalog),
        );
        self.apply_prompt_external_poll_outcome(outcome)
    }

    fn push_prompt_hit(&mut self, pane_id: u64, tab_id: u64, area: Rect, kind: PromptHitKind) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        self.layout.prompt_hits.push(PromptHit {
            pane_id,
            tab_id,
            area,
            kind,
        });
    }

    fn related_prompt_hit_area(&self, source: &PromptHit, kind: PromptHitKind) -> Option<Rect> {
        self.layout
            .prompt_hits
            .iter()
            .rev()
            .find(|hit| {
                hit.pane_id == source.pane_id && hit.tab_id == source.tab_id && hit.kind == kind
            })
            .map(|hit| hit.area)
    }

    fn active_prompt_hit_area(&self, kind: PromptHitKind) -> Option<Rect> {
        let tab_id = self.active_pane_tab_id()?;
        self.layout
            .prompt_hits
            .iter()
            .rev()
            .find(|hit| hit.tab_id == tab_id && hit.kind == kind)
            .map(|hit| hit.area)
    }

    fn scroll_prompt_list(&mut self, area: Rect, delta: isize) {
        let presentation = self.prompt_presentation();
        let max_scroll = presentation.max_scroll(area.height);
        self.settings.prompts.list_scroll =
            scrolled_prompt_offset(self.settings.prompts.list_scroll, max_scroll, delta);
    }

    fn scroll_prompt_reference(&mut self, area: Rect, delta: isize) {
        if self.settings.prompts.selected_group_name().is_some() {
            self.settings.prompts.group_overview_scroll = self
                .settings
                .prompts
                .group_overview_scroll
                .saturating_add_signed(delta);
            return;
        }
        let tab = self.active_reference_tab();
        let count = self.prompt_reference_visual_lines(tab, area.width).len();
        let max_scroll = count.saturating_sub(area.height as usize);
        let mode = tab.index();
        self.settings.prompts.reference_scrolls[mode] = scrolled_prompt_offset(
            self.settings.prompts.reference_scrolls[mode],
            max_scroll,
            delta,
        );
    }

    fn ensure_prompt_list_selection_visible(&mut self) {
        let Some(area) = self.active_prompt_hit_area(PromptHitKind::ListViewport) else {
            return;
        };
        let presentation = self.prompt_presentation();
        let Some(selected) =
            presentation.visible_index_for_item(self.settings.prompts.selected_item.as_ref())
        else {
            self.settings.prompts.list_scroll = 0;
            return;
        };
        let height = usize::from(area.height).max(1);
        let mut scroll = self.settings.prompts.list_scroll;
        if selected < scroll {
            scroll = selected;
        } else if selected >= scroll.saturating_add(height) {
            scroll = selected.saturating_add(1).saturating_sub(height);
        }
        self.settings.prompts.list_scroll = scroll.min(presentation.max_scroll(area.height));
    }

    fn ensure_prompt_variable_selection_visible(&mut self) {
        if self.active_reference_tab() != PromptReferenceTab::Variables {
            return;
        }
        let Some(area) = self.active_prompt_hit_area(PromptHitKind::ReferenceViewport) else {
            return;
        };
        let selected = self.settings.prompts.variable_selected;
        let lines = self.prompt_reference_visual_lines(PromptReferenceTab::Variables, area.width);
        let Some(first) = lines
            .iter()
            .position(|(_, variable)| *variable == Some(selected))
        else {
            return;
        };
        let last = lines
            .iter()
            .rposition(|(_, variable)| *variable == Some(selected))
            .unwrap_or(first);
        let height = usize::from(area.height).max(1);
        let mode = PromptReferenceTab::Variables.index();
        let mut scroll = self.settings.prompts.reference_scrolls[mode];
        if first < scroll {
            scroll = first;
        } else if last >= scroll.saturating_add(height) {
            scroll = last.saturating_add(1).saturating_sub(height);
        }
        self.settings.prompts.reference_scrolls[mode] =
            scroll.min(lines.len().saturating_sub(height));
    }

    fn insert_selected_prompt_variable(&mut self) {
        let index = self.settings.prompts.variable_selected;
        self.insert_prompt_variable_at(index);
    }

    fn insert_prompt_variable_at(&mut self, index: usize) {
        let token = self.selected_prompt_definition().and_then(|definition| {
            definition
                .supported_variables
                .get(index)
                .map(|variable| format!("{{{{{}}}}}", variable.name))
        });
        if let Some(token) = token {
            if !self.ensure_prompt_editable() {
                return;
            }
            self.insert_prompt_text(&token);
            self.settings.prompts.workspace_tab = PromptWorkspaceTab::Template;
            self.settings.prompts.region = PromptSettingsRegion::Editor;
            self.ensure_prompt_editor_cursor_visible();
        }
    }

    fn reset_prompt_reference_offsets(&mut self) {
        self.settings.prompts.reference_scrolls = [0; 5];
    }
}
