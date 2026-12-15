use super::*;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const PROMPT_AUTOSAVE_DEBOUNCE: Duration = Duration::from_millis(450);
const PROMPT_UNDO_LIMIT: usize = 100;
const PROMPT_LIST_ITEM_HEIGHT: usize = 2;
const PROMPT_VIEWPORT_WHEEL_ROWS: isize = 3;

const PROMPT_CATEGORY_ORDER: &[&str] = &[
    "Workflows",
    "Shared",
    "Task lifecycle",
    "Context",
    "Transport",
    "Queue",
    "TUI",
    "Automation",
];

const WORKFLOW_PROMPT_ORDER: &[&str] = &[
    "workflow.ask.ask",
    "workflow.ask.audit",
    "workflow.plan_implement_review.plan",
    "workflow.plan_implement_review.implement",
    "workflow.plan_implement_review.review_v3",
    "workflow.plan_implement_review.git",
    "workflow.__suggest_features.suggest_features",
    "workflow.__audit_codebase_modules.audit_codebase_modules",
    "workflow.__audit_codebase_prompt.audit_codebase_prompt",
    "workflow.__audit_codebase_summary.audit_codebase_summary",
    "workflow.__for_each_items.extract_items",
];

const SHARED_PROMPT_ORDER: &[&str] = &[
    "shared.plan",
    "shared.validation_repair",
    "shared.conflict_resolution",
    "shared.commit_message",
];

const TASK_LIFECYCLE_PROMPT_ORDER: &[&str] = &[
    "callsite.task.plan_revision",
    "callsite.task.question_answers",
    "callsite.task.implementation_retry",
    "callsite.task.mutating_no_diff_retry",
    "callsite.task.tests_rework",
    "callsite.task.review_session_rework",
    "callsite.task.review_rework",
    "callsite.task.retry_feedback",
];

const CONTEXT_PROMPT_ORDER: &[&str] = &["context.remote_tracker", "context.required_artifacts"];

const TRANSPORT_PROMPT_ORDER: &[&str] = &[
    "transport.skill",
    "transport.image_attachments",
    "transport.idle_recovery",
];

const TUI_PROMPT_ORDER: &[&str] = &[
    "tui.interactive.plan",
    "tui.interactive.review",
    "tui.image_only_fallback",
    "tui.onboarding.project_detection",
    "tui.onboarding.test_command_repair",
    "tui.git.commit_generation",
    "tui.for_each.item",
];

#[derive(PartialEq, Eq)]
enum PromptSave {
    Normal,
    AcceptWarnings,
    OverwriteExternal,
}

#[derive(Debug, Clone)]
struct PromptPresentationGroup {
    category: String,
    entries: Vec<(PromptFamilyRowId, PromptFamilyEntry)>,
}

#[derive(Debug, Clone)]
struct PromptPresentation {
    groups: Vec<PromptPresentationGroup>,
}

#[derive(Debug, Clone, Copy)]
struct PromptTabSpec {
    full: &'static str,
    compact: &'static str,
    single: &'static str,
    active: bool,
    kind: PromptHitKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PromptVisualRow {
    start: usize,
    end: usize,
    width: usize,
    ends_with_newline: bool,
    graphemes: Vec<PromptVisualGrapheme>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PromptVisualGrapheme {
    start: usize,
    end: usize,
    width: usize,
    rendered: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PromptVisualLayout {
    rows: Vec<PromptVisualRow>,
}

impl TuiApp {
    pub(in crate::tui) fn open_prompt_settings(&mut self) {
        self.settings.page = SettingsPage::Prompts;
        if self.settings.prompts.catalog.is_none()
            && let Err(error) = self.reload_prompt_catalog(None)
        {
            self.error_message = Some(format!("Prompt catalog unavailable: {error:#}"));
        }
    }

    pub(in crate::tui) fn handle_prompt_settings_key(&mut self, key: KeyEvent) {
        if self.handle_prompt_confirmation_key(key) {
            return;
        }
        if self.settings.prompts.external_conflict {
            match key.code {
                KeyCode::Char('l') => {
                    let id = self.selected_prompt_id();
                    if let Err(error) = self.reload_prompt_catalog(id.as_deref()) {
                        self.error_message =
                            Some(format!("Reloading prompt catalog failed: {error:#}"));
                    }
                }
                KeyCode::Char('o') => {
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
                    self.settings.prompts.selected = 0;
                    let _ = self.load_selected_prompt_draft(0);
                }
                KeyCode::Backspace => {
                    self.settings.prompts.filter.pop();
                    self.settings.prompts.selected = 0;
                    let _ = self.load_selected_prompt_draft(0);
                }
                KeyCode::Char(ch) if composer_text_char(key).is_some() => {
                    self.settings.prompts.filter.push(ch);
                    self.settings.prompts.selected = 0;
                    let _ = self.load_selected_prompt_draft(0);
                }
                _ => {}
            }
            return;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('s') => {
                    if let Err(error) = self.save_prompt_draft(PromptSave::Normal) {
                        self.error_message = Some(format!("Saving prompt failed: {error:#}"));
                    }
                }
                KeyCode::Char('z') => self.undo_prompt_edit(),
                KeyCode::Char('r') => {
                    self.settings.prompts.confirmation =
                        Some(PromptSettingsConfirmation::ResetCurrent);
                }
                _ => {}
            }
            return;
        }
        if key.modifiers.contains(KeyModifiers::ALT) && key.code == KeyCode::Char('r') {
            self.settings.prompts.confirmation = Some(PromptSettingsConfirmation::ResetCategory);
            return;
        }
        match key.code {
            KeyCode::Char('R') if self.settings.prompts.region == PromptSettingsRegion::List => {
                self.settings.prompts.confirmation = Some(PromptSettingsConfirmation::ResetAll);
            }
            KeyCode::Char('/') if self.settings.prompts.region == PromptSettingsRegion::List => {
                if self.settings.prompts.pending_family_draft() {
                    self.status_message = Some(
                        "unify, reset, or abandon the mixed family draft before searching"
                            .to_owned(),
                    );
                } else {
                    self.settings.prompts.search_editing = true;
                    self.settings.prompts.region = PromptSettingsRegion::List;
                }
            }
            KeyCode::Char('g') if self.settings.prompts.region == PromptSettingsRegion::List => {
                self.request_leave_prompt_settings();
            }
            KeyCode::Tab => {
                self.settings.prompts.region = self.settings.prompts.region.next();
            }
            KeyCode::BackTab => {
                self.settings.prompts.region = self.settings.prompts.region.previous();
            }
            _ => match self.settings.prompts.region {
                PromptSettingsRegion::List => self.handle_prompt_list_key(key),
                PromptSettingsRegion::Editor => self.handle_prompt_editor_key(key),
                PromptSettingsRegion::Inspector => self.handle_prompt_inspector_key(key),
            },
        }
    }

    pub(in crate::tui) fn handle_prompt_settings_paste(&mut self, text: &str) {
        if self.settings.page == SettingsPage::Prompts
            && self.settings.prompts.region == PromptSettingsRegion::Editor
        {
            self.insert_prompt_text(text);
        }
    }

    pub(in crate::tui) fn render_prompt_settings(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        pane_focused: bool,
    ) {
        self.detect_external_prompt_change();
        self.maybe_autosave_prompt_draft();
        if self.settings.prompts.catalog.is_none() {
            frame.render_widget(
                Paragraph::new("Prompt catalog unavailable. Press g to return to General.")
                    .block(focused_panel_block("Prompts", pane_focused, self.palette)),
                area,
            );
            return;
        }
        let status_height = 2;
        let vertical = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(4), Constraint::Length(status_height)])
            .split(area);
        let content = vertical[0];
        let wide = content.width >= 112 && content.height >= 14;
        if wide {
            let panes = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Percentage(28),
                    Constraint::Percentage(44),
                    Constraint::Percentage(28),
                ])
                .split(content);
            self.render_prompt_catalog_list(frame, panes[0], pane_id, tab_id, pane_focused);
            self.render_prompt_editor(frame, panes[1], pane_id, tab_id, pane_focused);
            self.render_prompt_inspector(frame, panes[2], pane_id, tab_id, pane_focused);
        } else {
            match self.settings.prompts.region {
                PromptSettingsRegion::List => {
                    self.render_prompt_catalog_list(frame, content, pane_id, tab_id, pane_focused)
                }
                PromptSettingsRegion::Editor => {
                    self.render_prompt_editor(frame, content, pane_id, tab_id, pane_focused)
                }
                PromptSettingsRegion::Inspector => {
                    self.render_prompt_inspector(frame, content, pane_id, tab_id, pane_focused)
                }
            }
        }
        frame.render_widget(
            Paragraph::new(self.prompt_settings_status_line())
                .block(panel_block("Prompt status", self.palette)),
            vertical[1],
        );
    }

    fn handle_prompt_list_key(&mut self, key: KeyEvent) {
        let count = self.filtered_prompt_entries().len();
        let next = match key.code {
            KeyCode::Down => Some(next_index(self.settings.prompts.selected, count)),
            KeyCode::Up => Some(previous_index(self.settings.prompts.selected, count)),
            KeyCode::Home => Some(0),
            KeyCode::End => Some(count.saturating_sub(1)),
            KeyCode::Enter => {
                self.settings.prompts.region = PromptSettingsRegion::Editor;
                None
            }
            _ => None,
        };
        if let Some(next) = next {
            self.request_prompt_selection(next);
            self.ensure_prompt_list_selection_visible();
        }
    }

    fn handle_prompt_editor_key(&mut self, key: KeyEvent) {
        let mut reveal_cursor = true;
        match key.code {
            KeyCode::Esc => self.settings.prompts.region = PromptSettingsRegion::List,
            KeyCode::Left => {
                self.settings.prompts.cursor = self.settings.prompts.cursor.saturating_sub(1);
            }
            KeyCode::Right => {
                self.settings.prompts.cursor = self
                    .settings
                    .prompts
                    .cursor
                    .saturating_add(1)
                    .min(self.settings.prompts.draft.chars().count());
            }
            KeyCode::Home => self.move_prompt_cursor_to_line_start(),
            KeyCode::End => self.move_prompt_cursor_to_line_end(),
            KeyCode::Up => self.move_prompt_cursor_vertical(-1),
            KeyCode::Down => self.move_prompt_cursor_vertical(1),
            KeyCode::Backspace => self.backspace_prompt_char(),
            KeyCode::Delete => self.delete_prompt_char(),
            KeyCode::Enter => self.insert_prompt_text("\n"),
            KeyCode::Char(ch) if composer_text_char(key).is_some() => {
                self.insert_prompt_text(&ch.to_string());
            }
            _ => reveal_cursor = false,
        }
        if reveal_cursor && self.settings.prompts.region == PromptSettingsRegion::Editor {
            self.ensure_prompt_editor_cursor_visible();
        }
    }

    fn handle_prompt_inspector_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Left => {
                self.settings.prompts.inspector_tab =
                    self.settings.prompts.inspector_tab.previous();
            }
            KeyCode::Right => {
                self.settings.prompts.inspector_tab = self.settings.prompts.inspector_tab.next();
            }
            KeyCode::Up => {
                if self.settings.prompts.inspector_tab == PromptInspectorTab::Members {
                    let next = self.settings.prompts.member_selected.saturating_sub(1);
                    self.request_prompt_member_selection(next);
                } else {
                    self.settings.prompts.variable_selected =
                        self.settings.prompts.variable_selected.saturating_sub(1);
                    self.ensure_prompt_variable_selection_visible();
                }
            }
            KeyCode::Down => {
                if self.settings.prompts.inspector_tab == PromptInspectorTab::Members {
                    let count = self
                        .selected_prompt_family_definition()
                        .map(|family| family.member_ids.len())
                        .unwrap_or_default();
                    let next = next_index(self.settings.prompts.member_selected, count);
                    self.request_prompt_member_selection(next);
                } else {
                    let count = self
                        .selected_prompt_definition()
                        .map(|definition| definition.supported_variables.len())
                        .unwrap_or_default();
                    self.settings.prompts.variable_selected =
                        next_index(self.settings.prompts.variable_selected, count);
                    self.ensure_prompt_variable_selection_visible();
                }
            }
            KeyCode::Enter
                if self.settings.prompts.inspector_tab == PromptInspectorTab::Variables =>
            {
                if let Some(definition) = self.selected_prompt_definition()
                    && let Some(variable) = definition
                        .supported_variables
                        .get(self.settings.prompts.variable_selected)
                {
                    let token = format!("{{{{{}}}}}", variable.name);
                    self.insert_prompt_text(&token);
                    self.settings.prompts.region = PromptSettingsRegion::Editor;
                }
            }
            _ => {}
        }
    }

    pub(in crate::tui) fn render_settings_navigation(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
    ) {
        let mut tabs = vec![
            PromptTabSpec {
                full: "General",
                compact: "Gen",
                single: "G",
                active: self.settings.page == SettingsPage::General,
                kind: PromptHitKind::Page(SettingsPage::General),
            },
            PromptTabSpec {
                full: "Prompts",
                compact: "Prm",
                single: "P",
                active: self.settings.page == SettingsPage::Prompts,
                kind: PromptHitKind::Page(SettingsPage::Prompts),
            },
        ];
        if self.settings.page == SettingsPage::Prompts {
            tabs.extend([
                PromptTabSpec {
                    full: "List",
                    compact: "Lst",
                    single: "L",
                    active: self.settings.prompts.region == PromptSettingsRegion::List,
                    kind: PromptHitKind::Region(PromptSettingsRegion::List),
                },
                PromptTabSpec {
                    full: "Editor",
                    compact: "Edt",
                    single: "E",
                    active: self.settings.prompts.region == PromptSettingsRegion::Editor,
                    kind: PromptHitKind::Region(PromptSettingsRegion::Editor),
                },
                PromptTabSpec {
                    full: "Inspector",
                    compact: "Ins",
                    single: "I",
                    active: self.settings.prompts.region == PromptSettingsRegion::Inspector,
                    kind: PromptHitKind::Region(PromptSettingsRegion::Inspector),
                },
            ]);
        }
        self.render_prompt_tab_strip(frame, area, pane_id, tab_id, &tabs);
    }

    pub(in crate::tui) fn handle_prompt_mouse_down(
        &mut self,
        hit: PromptHit,
        column: u16,
        row: u16,
    ) {
        self.activate_tab_by_id(hit.tab_id);
        if self.settings.prompts.confirmation.is_some() || self.settings.prompts.external_conflict {
            return;
        }
        let double_click = self.record_click(ClickTarget::Prompt {
            pane_id: hit.pane_id,
            tab_id: hit.tab_id,
            kind: hit.kind,
        });
        match hit.kind {
            PromptHitKind::Page(SettingsPage::General) => {
                if self.settings.page == SettingsPage::Prompts {
                    self.request_leave_prompt_settings();
                }
            }
            PromptHitKind::Page(SettingsPage::Prompts) => self.open_prompt_settings(),
            PromptHitKind::Region(region) => self.settings.prompts.region = region,
            PromptHitKind::Search => {
                self.settings.prompts.region = PromptSettingsRegion::List;
                if self.settings.prompts.pending_family_draft() {
                    self.status_message = Some(
                        "unify, reset, or abandon the mixed family draft before searching"
                            .to_owned(),
                    );
                } else {
                    self.settings.prompts.search_editing = true;
                }
            }
            PromptHitKind::ListViewport => {
                self.settings.prompts.region = PromptSettingsRegion::List;
            }
            PromptHitKind::PromptRow(index) => {
                self.settings.prompts.region = PromptSettingsRegion::List;
                if index != self.settings.prompts.selected {
                    self.request_prompt_selection(index);
                }
                if double_click
                    && self.settings.prompts.confirmation.is_none()
                    && self.settings.prompts.selected == index
                {
                    self.settings.prompts.region = PromptSettingsRegion::Editor;
                    self.ensure_prompt_editor_cursor_visible();
                }
            }
            PromptHitKind::EditorBody => {
                self.settings.prompts.region = PromptSettingsRegion::Editor;
                self.settings.prompts.cursor =
                    self.prompt_editor_cursor_from_mouse(hit.area, column, row);
            }
            PromptHitKind::InspectorTab(tab) => {
                self.settings.prompts.region = PromptSettingsRegion::Inspector;
                self.settings.prompts.inspector_tab = tab;
            }
            PromptHitKind::InspectorViewport => {
                self.settings.prompts.region = PromptSettingsRegion::Inspector;
            }
            PromptHitKind::VariableRow(index) => {
                self.settings.prompts.region = PromptSettingsRegion::Inspector;
                self.settings.prompts.inspector_tab = PromptInspectorTab::Variables;
                self.settings.prompts.variable_selected = index;
                if double_click {
                    self.insert_selected_prompt_variable();
                }
            }
            PromptHitKind::MemberRow(index) => {
                self.settings.prompts.region = PromptSettingsRegion::Inspector;
                self.settings.prompts.inspector_tab = PromptInspectorTab::Members;
                self.request_prompt_member_selection(index);
            }
        }
    }

    pub(in crate::tui) fn handle_prompt_mouse_wheel(
        &mut self,
        hit: PromptHit,
        delta: isize,
    ) -> bool {
        match hit.kind {
            PromptHitKind::ListViewport | PromptHitKind::PromptRow(_) => {
                let area = self
                    .related_prompt_hit_area(&hit, PromptHitKind::ListViewport)
                    .unwrap_or(hit.area);
                self.scroll_prompt_list(area, delta);
                true
            }
            PromptHitKind::EditorBody => {
                self.scroll_prompt_editor(
                    hit.area,
                    delta.saturating_mul(PROMPT_VIEWPORT_WHEEL_ROWS),
                );
                true
            }
            PromptHitKind::InspectorViewport
            | PromptHitKind::VariableRow(_)
            | PromptHitKind::MemberRow(_) => {
                let area = self
                    .related_prompt_hit_area(&hit, PromptHitKind::InspectorViewport)
                    .unwrap_or(hit.area);
                self.scroll_prompt_inspector(
                    area,
                    delta.saturating_mul(PROMPT_VIEWPORT_WHEEL_ROWS),
                );
                true
            }
            PromptHitKind::Page(_)
            | PromptHitKind::Region(_)
            | PromptHitKind::Search
            | PromptHitKind::InspectorTab(_) => true,
        }
    }

    fn handle_prompt_confirmation_key(&mut self, key: KeyEvent) -> bool {
        let Some(confirmation) = self.settings.prompts.confirmation.clone() else {
            return false;
        };
        match key.code {
            KeyCode::Char('n') | KeyCode::Esc => {
                self.settings.prompts.confirmation = None;
            }
            KeyCode::Char('y') | KeyCode::Enter => {
                self.settings.prompts.confirmation = None;
                let result = match confirmation {
                    PromptSettingsConfirmation::ApplyWarnings => {
                        self.save_prompt_draft(PromptSave::AcceptWarnings)
                    }
                    PromptSettingsConfirmation::ResetCurrent => self.reset_current_prompt(),
                    PromptSettingsConfirmation::ResetCategory => self.reset_prompt_category(),
                    PromptSettingsConfirmation::ResetAll => self.reset_all_prompts(),
                    PromptSettingsConfirmation::AbandonAndContinue(continuation) => {
                        self.execute_prompt_settings_continuation(continuation);
                        Ok(())
                    }
                    PromptSettingsConfirmation::SelectEntry(index) => {
                        self.load_selected_prompt_draft(index)
                    }
                    PromptSettingsConfirmation::SelectMember(index) => {
                        self.load_selected_prompt_member_draft(index)
                    }
                };
                if let Err(error) = result {
                    self.error_message = Some(format!("Prompt action failed: {error:#}"));
                }
            }
            _ => {}
        }
        true
    }

    fn request_leave_prompt_settings(&mut self) {
        if !self.request_prompt_settings_continuation(PromptSettingsContinuation::GeneralPage) {
            self.settings.page = SettingsPage::General;
        }
    }

    pub(in crate::tui) fn request_prompt_settings_continuation(
        &mut self,
        continuation: PromptSettingsContinuation,
    ) -> bool {
        let active_settings = self
            .active_pane_tab()
            .is_some_and(|tab| matches!(tab.kind, MainTabKind::Core(MainView::Settings)));
        if (active_settings || continuation == PromptSettingsContinuation::GeneralPage)
            && self.settings.page == SettingsPage::Prompts
            && self.settings.prompts.pending_family_draft()
        {
            self.settings.prompts.confirmation =
                Some(PromptSettingsConfirmation::AbandonAndContinue(continuation));
            true
        } else {
            false
        }
    }

    fn execute_prompt_settings_continuation(&mut self, continuation: PromptSettingsContinuation) {
        self.settings.page = SettingsPage::General;
        match continuation {
            PromptSettingsContinuation::GeneralPage => {}
            PromptSettingsContinuation::ActivateTab(tab_id) => self.activate_tab_by_id(tab_id),
            PromptSettingsContinuation::OpenCore(view) => self.open_core_tab(view),
            PromptSettingsContinuation::CloseTab(tab_id) => self.close_tab_by_id(tab_id),
            PromptSettingsContinuation::ClosePane(pane_id) => {
                if self.active_pane_id == pane_id {
                    self.close_active_pane();
                }
            }
        }
    }

    fn request_prompt_selection(&mut self, index: usize) {
        if self.settings.prompts.pending_family_draft() {
            self.maybe_autosave_prompt_draft();
        }
        if self.settings.prompts.pending_family_draft() {
            self.settings.prompts.confirmation =
                Some(PromptSettingsConfirmation::SelectEntry(index));
        } else if let Err(error) = self.load_selected_prompt_draft(index) {
            self.error_message = Some(format!("Selecting prompt failed: {error:#}"));
        }
    }

    fn request_prompt_member_selection(&mut self, index: usize) {
        if index == self.settings.prompts.member_selected {
            return;
        }
        if self.settings.prompts.pending_family_draft() {
            self.settings.prompts.confirmation =
                Some(PromptSettingsConfirmation::SelectMember(index));
        } else if let Err(error) = self.load_selected_prompt_member_draft(index) {
            self.error_message = Some(format!("Selecting prompt member failed: {error:#}"));
        }
    }

    fn load_selected_prompt_member_draft(&mut self, index: usize) -> Result<()> {
        let entries = self.filtered_prompt_entries();
        let (_, entry) = entries
            .get(self.settings.prompts.selected)
            .ok_or_else(|| anyhow!("no prompt family is selected"))?;
        let member = entry
            .members
            .get(index)
            .ok_or_else(|| anyhow!("prompt family member index {index} is unavailable"))?;
        self.settings.prompts.member_selected = index;
        self.settings.prompts.draft = member.entry.effective_template.clone();
        self.settings.prompts.cursor = self.settings.prompts.draft.chars().count();
        self.settings.prompts.source_template_hash =
            prompt_content_hash(&self.settings.prompts.draft);
        self.settings.prompts.acknowledged_warnings = member
            .entry
            .override_value
            .as_ref()
            .map(|value| value.acknowledged_warnings.clone())
            .unwrap_or_default();
        self.settings.prompts.undo.clear();
        self.settings.prompts.last_edit = None;
        self.settings.prompts.source_mixed = entry.mixed;
        self.settings.prompts.editor_scroll = 0;
        self.reset_prompt_inspector_offsets();
        self.validate_prompt_draft();
        Ok(())
    }

    fn reload_prompt_catalog(&mut self, preferred_id: Option<&str>) -> Result<()> {
        let catalog = PromptCatalog::load_from_owner(&self.state_dir)?;
        self.settings.prompts.catalog = Some(catalog);
        self.reset_prompt_inspector_offsets();
        self.settings.prompts.external_signature = self.prompt_file_signature();
        let entries = self.filtered_prompt_entries();
        let index = preferred_id
            .and_then(|id| {
                entries.iter().position(|(entry_id, _)| {
                    matches!(entry_id, PromptFamilyRowId::Family(_))
                        && entry_id.persisted_id() == id
                })
            })
            .unwrap_or_else(|| {
                self.settings
                    .prompts
                    .selected
                    .min(entries.len().saturating_sub(1))
            });
        self.load_selected_prompt_draft(index)
    }

    fn load_selected_prompt_draft(&mut self, index: usize) -> Result<()> {
        let entries = self.filtered_prompt_entries();
        let Some((_, entry)) = entries.get(index) else {
            self.settings.prompts.selected = 0;
            self.settings.prompts.draft.clear();
            self.settings.prompts.source_template_hash.clear();
            self.settings.prompts.editor_scroll = 0;
            self.settings.prompts.source_mixed = false;
            self.reset_prompt_inspector_offsets();
            return Ok(());
        };
        self.settings.prompts.selected = index;
        self.settings.prompts.member_selected = self
            .settings
            .prompts
            .member_selected
            .min(entry.members.len().saturating_sub(1));
        let selected_member = entry.members.get(self.settings.prompts.member_selected);
        self.settings.prompts.draft = selected_member
            .map(|member| member.entry.effective_template.clone())
            .unwrap_or_else(|| entry.effective_template.clone());
        self.settings.prompts.cursor = self.settings.prompts.draft.chars().count();
        self.settings.prompts.editor_scroll = 0;
        self.reset_prompt_inspector_offsets();
        self.settings.prompts.undo.clear();
        self.settings.prompts.source_template_hash =
            prompt_content_hash(&self.settings.prompts.draft);
        self.settings.prompts.acknowledged_warnings = selected_member
            .and_then(|member| member.entry.override_value.as_ref())
            .as_ref()
            .map(|value| value.acknowledged_warnings.clone())
            .unwrap_or_default();
        self.settings.prompts.variable_selected = 0;
        self.settings.prompts.source_mixed = entry.mixed;
        self.settings.prompts.last_edit = None;
        self.settings.prompts.external_conflict = false;
        self.validate_prompt_draft();
        Ok(())
    }

    fn filtered_prompt_entries(&self) -> Vec<(PromptFamilyRowId, PromptFamilyEntry)> {
        self.prompt_presentation().entries()
    }

    fn prompt_presentation(&self) -> PromptPresentation {
        let Some(catalog) = &self.settings.prompts.catalog else {
            return PromptPresentation { groups: Vec::new() };
        };
        let filter = self.settings.prompts.filter.trim().to_lowercase();
        let entries = catalog
            .family_entries()
            .into_iter()
            .filter(|(id, entry)| {
                if filter.is_empty() {
                    return true;
                }
                let definition = entry.definition.as_ref();
                id.persisted_id().to_lowercase().contains(&filter)
                    || definition.is_some_and(|definition| {
                        definition.title.to_lowercase().contains(&filter)
                            || definition.category.to_lowercase().contains(&filter)
                            || definition.description.to_lowercase().contains(&filter)
                            || definition
                                .call_sites
                                .iter()
                                .any(|site| site.to_lowercase().contains(&filter))
                            || entry.members.iter().any(|member| {
                                member.definition.id.to_lowercase().contains(&filter)
                                    || member.definition.title.to_lowercase().contains(&filter)
                                    || member.definition.category.to_lowercase().contains(&filter)
                                    || member
                                        .definition
                                        .description
                                        .to_lowercase()
                                        .contains(&filter)
                                    || member
                                        .definition
                                        .call_sites
                                        .iter()
                                        .any(|site| site.to_lowercase().contains(&filter))
                            })
                    })
            })
            .collect::<Vec<_>>();
        PromptPresentation::new(entries)
    }

    fn selected_prompt_id(&self) -> Option<String> {
        self.filtered_prompt_entries()
            .get(self.settings.prompts.selected)
            .and_then(|(id, _)| match id {
                PromptFamilyRowId::Family(id) => Some(id.clone()),
                PromptFamilyRowId::Orphan(_) => None,
            })
    }

    fn selected_prompt_family_definition(&self) -> Option<PromptFamilyDefinition> {
        self.filtered_prompt_entries()
            .get(self.settings.prompts.selected)
            .and_then(|(_, entry)| entry.definition.clone())
    }

    fn selected_prompt_definition(&self) -> Option<crate::prompt_catalog::PromptDefinition> {
        self.filtered_prompt_entries()
            .get(self.settings.prompts.selected)
            .and_then(|(_, entry)| entry.members.get(self.settings.prompts.member_selected))
            .map(|member| member.definition.clone())
    }

    fn validate_prompt_draft(&mut self) {
        let Some(id) = self.selected_prompt_id() else {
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

    fn record_prompt_undo(&mut self) {
        if self.settings.prompts.undo.last() != Some(&self.settings.prompts.draft) {
            self.settings
                .prompts
                .undo
                .push(self.settings.prompts.draft.clone());
            if self.settings.prompts.undo.len() > PROMPT_UNDO_LIMIT {
                self.settings.prompts.undo.remove(0);
            }
        }
    }

    fn mark_prompt_edited(&mut self) {
        self.settings.prompts.last_edit = Some(Instant::now());
        self.settings.prompts.acknowledged_warnings.clear();
        self.validate_prompt_draft();
    }

    fn insert_prompt_text(&mut self, text: &str) {
        if self.selected_prompt_definition().is_none() {
            return;
        }
        self.record_prompt_undo();
        let byte = char_to_byte_index(&self.settings.prompts.draft, self.settings.prompts.cursor);
        self.settings.prompts.draft.insert_str(byte, text);
        self.settings.prompts.cursor += text.chars().count();
        self.mark_prompt_edited();
    }

    fn backspace_prompt_char(&mut self) {
        if self.settings.prompts.cursor == 0 {
            return;
        }
        self.record_prompt_undo();
        let end = char_to_byte_index(&self.settings.prompts.draft, self.settings.prompts.cursor);
        let start = char_to_byte_index(
            &self.settings.prompts.draft,
            self.settings.prompts.cursor - 1,
        );
        self.settings.prompts.draft.replace_range(start..end, "");
        self.settings.prompts.cursor -= 1;
        self.mark_prompt_edited();
    }

    fn delete_prompt_char(&mut self) {
        if self.settings.prompts.cursor >= self.settings.prompts.draft.chars().count() {
            return;
        }
        self.record_prompt_undo();
        let start = char_to_byte_index(&self.settings.prompts.draft, self.settings.prompts.cursor);
        let end = char_to_byte_index(
            &self.settings.prompts.draft,
            self.settings.prompts.cursor + 1,
        );
        self.settings.prompts.draft.replace_range(start..end, "");
        self.mark_prompt_edited();
    }

    fn undo_prompt_edit(&mut self) {
        if let Some(previous) = self.settings.prompts.undo.pop() {
            self.settings.prompts.draft = previous;
            self.settings.prompts.cursor = self.settings.prompts.draft.chars().count();
            self.mark_prompt_edited();
        }
    }

    fn move_prompt_cursor_to_line_start(&mut self) {
        let before = self
            .settings
            .prompts
            .draft
            .chars()
            .take(self.settings.prompts.cursor)
            .collect::<String>();
        self.settings.prompts.cursor = before
            .rfind('\n')
            .map(|byte| before[..=byte].chars().count())
            .unwrap_or(0);
    }

    fn move_prompt_cursor_to_line_end(&mut self) {
        let byte = char_to_byte_index(&self.settings.prompts.draft, self.settings.prompts.cursor);
        let tail = &self.settings.prompts.draft[byte..];
        self.settings.prompts.cursor += tail
            .find('\n')
            .map(|end| tail[..end].chars().count())
            .unwrap_or_else(|| tail.chars().count());
    }

    fn move_prompt_cursor_vertical(&mut self, delta: isize) {
        let (line, column) =
            prompt_cursor_line_column(&self.settings.prompts.draft, self.settings.prompts.cursor);
        let lines = self.settings.prompts.draft.split('\n').collect::<Vec<_>>();
        let target = if delta < 0 {
            line.saturating_sub(1)
        } else {
            (line + 1).min(lines.len().saturating_sub(1))
        };
        self.settings.prompts.cursor = lines
            .iter()
            .take(target)
            .map(|line| line.chars().count() + 1)
            .sum::<usize>()
            + column.min(
                lines
                    .get(target)
                    .map(|line| line.chars().count())
                    .unwrap_or(0),
            );
    }

    fn selected_prompt_has_alias_conflict(&self) -> bool {
        self.settings
            .prompts
            .catalog
            .as_ref()
            .is_some_and(|catalog| {
                self.selected_prompt_id()
                    .is_some_and(|id| catalog.alias_conflict(&id))
            })
    }

    fn save_prompt_draft(&mut self, action: PromptSave) -> Result<()> {
        let id = self
            .selected_prompt_id()
            .ok_or_else(|| anyhow!("no prompt is selected"))?;
        if !self.settings.prompts.pending_family_draft()
            && !self
                .settings
                .prompts
                .catalog
                .as_ref()
                .is_some_and(|catalog| catalog.has_legacy_override(&id))
        {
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
            self.settings.prompts.confirmation = Some(PromptSettingsConfirmation::ApplyWarnings);
            return Ok(());
        }
        let acknowledgments = if warnings.is_empty() {
            Vec::new()
        } else {
            warning_acknowledgments(&self.settings.prompts.draft, &warnings)
        };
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
        self.settings.prompts.source_template_hash =
            prompt_content_hash(&self.settings.prompts.draft);
        self.settings.prompts.acknowledged_warnings = acknowledgments;
        self.settings.prompts.last_edit = None;
        self.settings.prompts.source_mixed = false;
        self.settings.prompts.external_conflict = false;
        self.settings.prompts.external_signature = self.prompt_file_signature();
        self.status_message = Some(format!("saved prompt override {id}"));
        Ok(())
    }

    fn maybe_autosave_prompt_draft(&mut self) {
        let Some(last_edit) = self.settings.prompts.last_edit else {
            return;
        };
        if self.settings.prompts.external_conflict
            || self.settings.prompts.source_mixed
            || !self.settings.prompts.dirty()
            || self.selected_prompt_has_alias_conflict()
            || last_edit.elapsed() < PROMPT_AUTOSAVE_DEBOUNCE
            || self.settings.prompts.validation_error.is_some()
            || !self.settings.prompts.draft_warnings.is_empty()
        {
            return;
        }
        if let Err(error) = self.save_prompt_draft(PromptSave::Normal) {
            self.error_message = Some(format!("Prompt autosave failed: {error:#}"));
        }
    }

    fn reset_current_prompt(&mut self) -> Result<()> {
        let id = self
            .selected_prompt_id()
            .ok_or_else(|| anyhow!("no prompt is selected"))?;
        self.settings
            .prompts
            .catalog
            .as_mut()
            .ok_or_else(|| anyhow!("prompt catalog is not loaded"))?
            .reset_family(&id)?;
        self.reload_prompt_catalog(Some(&id))?;
        self.status_message = Some(format!("reset prompt {id}"));
        Ok(())
    }

    fn reset_prompt_category(&mut self) -> Result<()> {
        let definition = self
            .selected_prompt_family_definition()
            .ok_or_else(|| anyhow!("orphaned prompts have no category reset"))?;
        let count = self
            .settings
            .prompts
            .catalog
            .as_mut()
            .ok_or_else(|| anyhow!("prompt catalog is not loaded"))?
            .reset_family_category(&definition.category)?;
        self.reload_prompt_catalog(Some(&definition.id))?;
        self.status_message = Some(format!(
            "reset {count} prompt override(s) in {}",
            definition.category
        ));
        Ok(())
    }

    fn reset_all_prompts(&mut self) -> Result<()> {
        let id = self.selected_prompt_id();
        let count = self
            .settings
            .prompts
            .catalog
            .as_mut()
            .ok_or_else(|| anyhow!("prompt catalog is not loaded"))?
            .reset_all()?;
        self.reload_prompt_catalog(id.as_deref())?;
        self.status_message = Some(format!("reset {count} prompt override(s)"));
        Ok(())
    }

    fn prompt_file_signature(&self) -> Option<(u64, u64)> {
        let path = self.settings.prompts.catalog.as_ref()?.path();
        let metadata = fs::metadata(path).ok()?;
        let modified = metadata
            .modified()
            .ok()?
            .duration_since(SystemTime::UNIX_EPOCH)
            .ok()?
            .as_nanos() as u64;
        Some((metadata.len(), modified))
    }

    fn detect_external_prompt_change(&mut self) {
        let signature = self.prompt_file_signature();
        if signature == self.settings.prompts.external_signature {
            return;
        }
        if self.settings.prompts.pending_family_draft() || self.selected_prompt_has_alias_conflict()
        {
            let Some(id) = self.selected_prompt_id() else {
                self.settings.prompts.external_conflict = true;
                return;
            };
            let changed = self
                .settings
                .prompts
                .catalog
                .as_ref()
                .ok_or_else(|| anyhow!("prompt catalog is not loaded"))
                .and_then(|catalog| catalog.family_changed_on_disk(&id));
            match changed {
                Ok(true) => self.settings.prompts.external_conflict = true,
                Ok(false) => {
                    let refreshed = self
                        .settings
                        .prompts
                        .catalog
                        .as_ref()
                        .map(|catalog| PromptCatalog::load_from_owner(catalog.owner_root()))
                        .transpose();
                    match refreshed {
                        Ok(Some(catalog)) => {
                            self.settings.prompts.catalog = Some(catalog);
                            self.reset_prompt_inspector_offsets();
                            self.settings.prompts.external_signature = signature;
                        }
                        Ok(None) => {}
                        Err(error) => {
                            self.error_message = Some(format!(
                                "Reloading externally changed prompts failed: {error:#}"
                            ));
                        }
                    }
                }
                Err(error) => {
                    self.error_message = Some(format!(
                        "Inspecting externally changed prompt failed: {error:#}"
                    ));
                }
            }
        } else {
            let id = self.selected_prompt_id();
            if let Err(error) = self.reload_prompt_catalog(id.as_deref()) {
                self.error_message = Some(format!(
                    "Reloading externally changed prompts failed: {error:#}"
                ));
            }
        }
    }

    fn render_prompt_catalog_list(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        pane_focused: bool,
    ) {
        let presentation = self.prompt_presentation();
        let search = if self.settings.prompts.search_editing {
            format!("Search: {}_", self.settings.prompts.filter)
        } else if self.settings.prompts.filter.is_empty() {
            "Prompts · / search".to_owned()
        } else {
            format!("Prompts · filter: {}", self.settings.prompts.filter)
        };
        let block = focused_panel_block(
            search.clone(),
            pane_focused && self.settings.prompts.region == PromptSettingsRegion::List,
            self.palette,
        );
        let inner = block.inner(area);
        let max_scroll = presentation.max_scroll(inner.height);
        self.settings.prompts.list_scroll = self.settings.prompts.list_scroll.min(max_scroll);
        let visual_start = presentation.scroll_visual_start(self.settings.prompts.list_scroll);
        let mut logical_index = 0_usize;
        let mut visual_rows: Vec<(Line<'static>, Option<usize>)> = Vec::new();
        for group in &presentation.groups {
            visual_rows.push((
                Line::from(Span::styled(
                    format!("{} ({})", group.category, group.entries.len()),
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                )),
                None,
            ));
            for (id, entry) in &group.entries {
                let (title, risk) = entry
                    .definition
                    .as_ref()
                    .map(|definition| (definition.title.as_str(), definition.risk_level))
                    .unwrap_or(("Orphaned override", PromptRiskLevel::Elevated));
                let selected = logical_index == self.settings.prompts.selected;
                let row_style = if selected {
                    self.palette.selection_style()
                } else {
                    Style::default()
                };
                visual_rows.extend(
                    [
                        Line::from(vec![
                            Span::styled(
                                title.to_owned(),
                                Style::default().add_modifier(Modifier::BOLD),
                            ),
                            Span::raw("  "),
                            Span::styled(entry.status.label(), prompt_status_style(entry.status)),
                            if entry.mixed {
                                Span::styled(
                                    "  Mixed",
                                    Style::default()
                                        .fg(Color::Yellow)
                                        .add_modifier(Modifier::BOLD),
                                )
                            } else {
                                Span::raw("")
                            },
                            Span::raw("  "),
                            Span::styled(risk.label(), prompt_risk_style(risk)),
                        ])
                        .style(row_style),
                        Line::from(vec![
                            Span::styled(id.display_id(), self.palette.muted_style()),
                            if entry
                                .definition
                                .as_ref()
                                .is_some_and(|family| family.call_sites.len() > 1)
                            {
                                Span::styled(
                                    format!(
                                        " · {} call sites",
                                        entry.definition.as_ref().unwrap().call_sites.len()
                                    ),
                                    self.palette.muted_style(),
                                )
                            } else {
                                Span::raw("")
                            },
                        ])
                        .style(row_style),
                    ]
                    .into_iter()
                    .map(|line| (line, Some(logical_index))),
                );
                logical_index = logical_index.saturating_add(1);
            }
        }
        let visible_rows = visual_rows
            .into_iter()
            .skip(visual_start)
            .take(usize::from(inner.height))
            .collect::<Vec<_>>();
        frame.render_widget(
            Paragraph::new(
                visible_rows
                    .iter()
                    .map(|(line, _)| line.clone())
                    .collect::<Vec<_>>(),
            )
            .block(block),
            area,
        );
        self.push_prompt_hit(pane_id, tab_id, inner, PromptHitKind::ListViewport);
        let mut visible_index = 0_usize;
        while visible_index < visible_rows.len() {
            let Some(prompt_index) = visible_rows[visible_index].1 else {
                visible_index += 1;
                continue;
            };
            let first_row = visible_index;
            while visible_index < visible_rows.len()
                && visible_rows[visible_index].1 == Some(prompt_index)
            {
                visible_index += 1;
            }
            self.push_prompt_hit(
                pane_id,
                tab_id,
                Rect {
                    x: inner.x,
                    y: inner.y.saturating_add(first_row as u16),
                    width: inner.width,
                    height: (visible_index - first_row) as u16,
                },
                PromptHitKind::PromptRow(prompt_index),
            );
        }
        let search_width = display_width(&search)
            .min(usize::from(area.width.saturating_sub(2)))
            .min(usize::from(u16::MAX)) as u16;
        self.push_prompt_hit(
            pane_id,
            tab_id,
            Rect {
                x: area.x.saturating_add(1),
                y: area.y,
                width: search_width,
                height: u16::from(search_width > 0),
            },
            PromptHitKind::Search,
        );
    }

    fn render_prompt_editor(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        pane_focused: bool,
    ) {
        let selected = self.filtered_prompt_entries();
        let title = selected
            .get(self.settings.prompts.selected)
            .map(|(id, _)| format!("Template · {}", id.display_id()))
            .unwrap_or_else(|| "Template".to_owned());
        let block = focused_panel_block(
            title,
            pane_focused && self.settings.prompts.region == PromptSettingsRegion::Editor,
            self.palette,
        );
        let inner = block.inner(area);
        let layout = prompt_visual_layout(&self.settings.prompts.draft, inner.width);
        let syntax_styles = prompt_syntax_styles(&self.settings.prompts.draft);
        let max_scroll = layout.rows.len().saturating_sub(inner.height as usize);
        self.settings.prompts.editor_scroll = self.settings.prompts.editor_scroll.min(max_scroll);
        let lines = layout
            .rows
            .iter()
            .skip(self.settings.prompts.editor_scroll)
            .take(inner.height as usize)
            .map(|row| prompt_syntax_visual_line(row, &syntax_styles))
            .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(lines).block(block), area);
        self.push_prompt_hit(pane_id, tab_id, inner, PromptHitKind::EditorBody);
        if pane_focused && self.settings.prompts.region == PromptSettingsRegion::Editor {
            let (line, column) =
                layout.caret_position(&self.settings.prompts.draft, self.settings.prompts.cursor);
            let visible_line = line.saturating_sub(self.settings.prompts.editor_scroll);
            let target = if visible_line < inner.height as usize && inner.width > 0 {
                Some(Position::new(
                    inner
                        .x
                        .saturating_add(column.min(inner.width.saturating_sub(1) as usize) as u16),
                    inner.y.saturating_add(visible_line as u16),
                ))
            } else {
                None
            };
            self.set_cursor_target(target);
        }
    }

    fn render_prompt_inspector(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        pane_focused: bool,
    ) {
        let block = focused_panel_block(
            "Inspector",
            pane_focused && self.settings.prompts.region == PromptSettingsRegion::Inspector,
            self.palette,
        );
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let tab_area = Rect {
            x: inner.x,
            y: inner.y,
            width: inner.width,
            height: inner.height.min(1),
        };
        let body = Rect {
            x: inner.x,
            y: inner.y.saturating_add(tab_area.height),
            width: inner.width,
            height: inner.height.saturating_sub(tab_area.height),
        };
        let tabs = [
            PromptTabSpec {
                full: "Members",
                compact: "Mem",
                single: "M",
                active: self.settings.prompts.inspector_tab == PromptInspectorTab::Members,
                kind: PromptHitKind::InspectorTab(PromptInspectorTab::Members),
            },
            PromptTabSpec {
                full: "Variables",
                compact: "Vars",
                single: "V",
                active: self.settings.prompts.inspector_tab == PromptInspectorTab::Variables,
                kind: PromptHitKind::InspectorTab(PromptInspectorTab::Variables),
            },
            PromptTabSpec {
                full: "Preview",
                compact: "Prev",
                single: "P",
                active: self.settings.prompts.inspector_tab == PromptInspectorTab::Preview,
                kind: PromptHitKind::InspectorTab(PromptInspectorTab::Preview),
            },
            PromptTabSpec {
                full: "Default",
                compact: "Def",
                single: "D",
                active: self.settings.prompts.inspector_tab == PromptInspectorTab::Default,
                kind: PromptHitKind::InspectorTab(PromptInspectorTab::Default),
            },
            PromptTabSpec {
                full: "Info",
                compact: "Info",
                single: "I",
                active: self.settings.prompts.inspector_tab == PromptInspectorTab::Info,
                kind: PromptHitKind::InspectorTab(PromptInspectorTab::Info),
            },
        ];
        self.render_prompt_tab_strip(frame, tab_area, pane_id, tab_id, &tabs);
        let visual_lines = self.prompt_inspector_visual_lines(body.width);
        let mode = self.settings.prompts.inspector_tab.index();
        let max_scroll = visual_lines.len().saturating_sub(body.height as usize);
        self.settings.prompts.inspector_scrolls[mode] =
            self.settings.prompts.inspector_scrolls[mode].min(max_scroll);
        let offset = self.settings.prompts.inspector_scrolls[mode];
        let lines = visual_lines
            .iter()
            .skip(offset)
            .take(body.height as usize)
            .map(|(line, _)| line.clone())
            .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(lines), body);
        self.push_prompt_hit(pane_id, tab_id, body, PromptHitKind::InspectorViewport);
        for (visible_row, (_, variable)) in visual_lines
            .iter()
            .skip(offset)
            .take(body.height as usize)
            .enumerate()
        {
            if let Some(index) = variable {
                self.push_prompt_hit(
                    pane_id,
                    tab_id,
                    Rect {
                        x: body.x,
                        y: body.y.saturating_add(visible_row as u16),
                        width: body.width,
                        height: 1,
                    },
                    if self.settings.prompts.inspector_tab == PromptInspectorTab::Members {
                        PromptHitKind::MemberRow(*index)
                    } else {
                        PromptHitKind::VariableRow(*index)
                    },
                );
            }
        }
    }

    fn render_prompt_tab_strip(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        tabs: &[PromptTabSpec],
    ) {
        if area.width == 0 || area.height == 0 || tabs.is_empty() {
            return;
        }
        let (labels, gap) = prompt_tab_labels(area.width, tabs);
        let required_width = labels
            .iter()
            .map(|label| display_width(label))
            .sum::<usize>()
            .saturating_add(gap.saturating_mul(labels.len().saturating_sub(1)));
        if required_width > usize::from(area.width) {
            return;
        }
        let mut spans = Vec::new();
        let mut x = area.x;
        for (index, (label, tab)) in labels.iter().zip(tabs).enumerate() {
            if index > 0 && gap > 0 {
                spans.push(Span::raw(" ".repeat(gap)));
                x = x.saturating_add(gap.min(usize::from(u16::MAX)) as u16);
            }
            let width = display_width(label).min(usize::from(u16::MAX)) as u16;
            spans.push(Span::styled(
                (*label).to_owned(),
                if tab.active {
                    self.palette.selection_style()
                } else {
                    self.palette.muted_style()
                },
            ));
            self.push_prompt_hit(
                pane_id,
                tab_id,
                Rect {
                    x,
                    y: area.y,
                    width,
                    height: 1,
                },
                tab.kind,
            );
            x = x.saturating_add(width);
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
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

    fn scroll_prompt_editor(&mut self, area: Rect, delta: isize) {
        let layout = prompt_visual_layout(&self.settings.prompts.draft, area.width);
        let max_scroll = layout.rows.len().saturating_sub(area.height as usize);
        self.settings.prompts.editor_scroll =
            scrolled_prompt_offset(self.settings.prompts.editor_scroll, max_scroll, delta);
    }

    fn scroll_prompt_inspector(&mut self, area: Rect, delta: isize) {
        let count = self.prompt_inspector_visual_lines(area.width).len();
        let max_scroll = count.saturating_sub(area.height as usize);
        let mode = self.settings.prompts.inspector_tab.index();
        self.settings.prompts.inspector_scrolls[mode] = scrolled_prompt_offset(
            self.settings.prompts.inspector_scrolls[mode],
            max_scroll,
            delta,
        );
    }

    fn ensure_prompt_list_selection_visible(&mut self) {
        let Some(area) = self.active_prompt_hit_area(PromptHitKind::ListViewport) else {
            return;
        };
        let presentation = self.prompt_presentation();
        let selected = self
            .settings
            .prompts
            .selected
            .min(presentation.len().saturating_sub(1));
        let mut scroll = self.settings.prompts.list_scroll;
        let visual_start = presentation.scroll_visual_start(scroll);
        let visible_end = visual_start.saturating_add(usize::from(area.height));
        let Some((selected_start, selected_end)) = presentation.prompt_visual_range(selected)
        else {
            self.settings.prompts.list_scroll = 0;
            return;
        };
        if selected_start < visual_start {
            scroll = selected;
        } else if selected_end > visible_end {
            scroll = presentation.scroll_for_selection(selected, area.height);
        }
        self.settings.prompts.list_scroll = scroll.min(presentation.max_scroll(area.height));
    }

    fn ensure_prompt_editor_cursor_visible(&mut self) {
        let Some(area) = self.active_prompt_hit_area(PromptHitKind::EditorBody) else {
            return;
        };
        let layout = prompt_visual_layout(&self.settings.prompts.draft, area.width);
        let (row, _) =
            layout.caret_position(&self.settings.prompts.draft, self.settings.prompts.cursor);
        let height = usize::from(area.height).max(1);
        let mut scroll = self.settings.prompts.editor_scroll;
        if row < scroll {
            scroll = row;
        } else if row >= scroll.saturating_add(height) {
            scroll = row.saturating_add(1).saturating_sub(height);
        }
        self.settings.prompts.editor_scroll = scroll.min(layout.rows.len().saturating_sub(height));
    }

    fn ensure_prompt_variable_selection_visible(&mut self) {
        if self.settings.prompts.inspector_tab != PromptInspectorTab::Variables {
            return;
        }
        let Some(area) = self.active_prompt_hit_area(PromptHitKind::InspectorViewport) else {
            return;
        };
        let selected = self.settings.prompts.variable_selected;
        let lines = self.prompt_inspector_visual_lines(area.width);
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
        let mode = PromptInspectorTab::Variables.index();
        let mut scroll = self.settings.prompts.inspector_scrolls[mode];
        if first < scroll {
            scroll = first;
        } else if last >= scroll.saturating_add(height) {
            scroll = last.saturating_add(1).saturating_sub(height);
        }
        self.settings.prompts.inspector_scrolls[mode] =
            scroll.min(lines.len().saturating_sub(height));
    }

    fn prompt_editor_cursor_from_mouse(&self, area: Rect, column: u16, row: u16) -> usize {
        let layout = prompt_visual_layout(&self.settings.prompts.draft, area.width);
        let visual_row = self
            .settings
            .prompts
            .editor_scroll
            .saturating_add(usize::from(row.saturating_sub(area.y)))
            .min(layout.rows.len().saturating_sub(1));
        let display_column = usize::from(column.saturating_sub(area.x));
        layout.cursor_for_display_column(&self.settings.prompts.draft, visual_row, display_column)
    }

    fn prompt_inspector_visual_lines(&self, width: u16) -> Vec<(Line<'static>, Option<usize>)> {
        let lines = self.prompt_inspector_lines();
        let selectable = matches!(
            self.settings.prompts.inspector_tab,
            PromptInspectorTab::Members | PromptInspectorTab::Variables
        );
        lines
            .into_iter()
            .enumerate()
            .flat_map(|(index, line)| {
                soft_wrap_line(&line, width)
                    .into_iter()
                    .map(move |line| (line, selectable.then_some(index)))
            })
            .collect()
    }

    fn insert_selected_prompt_variable(&mut self) {
        let token = self.selected_prompt_definition().and_then(|definition| {
            definition
                .supported_variables
                .get(self.settings.prompts.variable_selected)
                .map(|variable| format!("{{{{{}}}}}", variable.name))
        });
        if let Some(token) = token {
            self.insert_prompt_text(&token);
            self.settings.prompts.region = PromptSettingsRegion::Editor;
            self.ensure_prompt_editor_cursor_visible();
        }
    }

    fn reset_prompt_inspector_offsets(&mut self) {
        self.settings.prompts.inspector_scrolls = [0; 5];
    }

    fn prompt_inspector_lines(&self) -> Vec<Line<'static>> {
        let Some(family) = self.selected_prompt_family_definition() else {
            return vec![Line::from(
                "This orphaned override is preserved but cannot be edited or reset.",
            )];
        };
        let Some(definition) = self.selected_prompt_definition() else {
            return vec![Line::from("This prompt family has no available members.")];
        };
        match self.settings.prompts.inspector_tab {
            PromptInspectorTab::Members => self
                .filtered_prompt_entries()
                .get(self.settings.prompts.selected)
                .map(|(_, entry)| {
                    entry
                        .members
                        .iter()
                        .enumerate()
                        .map(|(index, member)| {
                            let marker = if index == self.settings.prompts.member_selected {
                                ">"
                            } else {
                                " "
                            };
                            Line::from(vec![
                                Span::styled(
                                    format!("{marker} {}", member.definition.id),
                                    if index == self.settings.prompts.member_selected {
                                        self.palette.selection_style()
                                    } else {
                                        Style::default()
                                    },
                                ),
                                Span::raw(format!(
                                    " · {} · {} · {}",
                                    member.definition.category,
                                    member.entry.status.label(),
                                    prompt_content_hash(&member.entry.effective_template)
                                )),
                            ])
                        })
                        .collect()
                })
                .unwrap_or_default(),
            PromptInspectorTab::Variables => definition
                .supported_variables
                .iter()
                .enumerate()
                .map(|(index, variable)| {
                    let selected = index == self.settings.prompts.variable_selected;
                    Line::from(vec![
                        Span::styled(
                            format!("{{{{{}}}}}", variable.name),
                            if selected {
                                self.palette.selection_style()
                            } else {
                                Style::default().fg(Color::Cyan)
                            },
                        ),
                        Span::raw(format!("  ≤{} chars", variable.max_chars)),
                    ])
                })
                .collect(),
            PromptInspectorTab::Preview => {
                let preview = self
                    .settings
                    .prompts
                    .catalog
                    .as_ref()
                    .and_then(|catalog| {
                        catalog
                            .render_family_preview(
                                &family.id,
                                &definition.id,
                                &self.settings.prompts.draft,
                            )
                            .ok()
                    })
                    .unwrap_or_else(|| {
                        self.settings
                            .prompts
                            .validation_error
                            .clone()
                            .unwrap_or_else(|| "Preview unavailable".to_owned())
                    });
                preview
                    .lines()
                    .map(|line| Line::from(line.to_owned()))
                    .collect()
            }
            PromptInspectorTab::Default => {
                let diff = similar::TextDiff::from_lines(
                    &family.default_template,
                    &self.settings.prompts.draft,
                );
                diff.iter_all_changes()
                    .map(|change| {
                        let (prefix, style) = match change.tag() {
                            similar::ChangeTag::Delete => ("- ", Style::default().fg(Color::Red)),
                            similar::ChangeTag::Insert => ("+ ", Style::default().fg(Color::Green)),
                            similar::ChangeTag::Equal => ("  ", self.palette.muted_style()),
                        };
                        Line::from(Span::styled(
                            format!("{prefix}{}", change.to_string().trim_end()),
                            style,
                        ))
                    })
                    .collect()
            }
            PromptInspectorTab::Info => {
                let mut lines = vec![
                    Line::from(Span::styled(
                        family.description.clone(),
                        Style::default().add_modifier(Modifier::BOLD),
                    )),
                    Line::from(format!("Family: {}", family.id)),
                    Line::from(format!("Category: {}", family.category)),
                    Line::from(format!("Risk: {}", family.risk_level.label())),
                    Line::from(format!("Default hash: {}", family.default_hash)),
                    Line::from(format!("Preview member: {}", definition.id)),
                    Line::from(""),
                    Line::from("Call sites:"),
                ];
                lines.extend(
                    family
                        .call_sites
                        .into_iter()
                        .map(|site| Line::from(format!("- {site}"))),
                );
                if let Some((_, entry)) = self
                    .filtered_prompt_entries()
                    .get(self.settings.prompts.selected)
                    && let Some(warning) = &entry.warning
                {
                    lines.push(Line::from(""));
                    lines.push(Line::from(Span::styled(
                        warning.clone(),
                        Style::default().fg(Color::Yellow),
                    )));
                }
                lines
            }
        }
    }

    fn prompt_settings_status_line(&self) -> Line<'static> {
        let mut spans = vec![Span::styled(
            "General | Prompts  g general  Tab region  Ctrl+S save  Ctrl+R reset  Alt+R category  R all",
            self.palette.muted_style(),
        )];
        if let Some(confirmation) = &self.settings.prompts.confirmation {
            spans.push(Span::styled(
                format!("  Confirm {}? y/n", prompt_confirmation_label(confirmation)),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ));
        } else if self.settings.prompts.external_conflict {
            spans.push(Span::styled(
                "  External change: l reload / o overwrite",
                Style::default().fg(Color::Yellow),
            ));
        } else if let Some(error) = &self.settings.prompts.validation_error {
            spans.push(Span::styled(
                format!("  Invalid: {error}"),
                Style::default().fg(Color::Red),
            ));
        } else if !self.settings.prompts.draft_warnings.is_empty() {
            spans.push(Span::styled(
                format!(
                    "  Apply anyway required: {}",
                    self.settings.prompts.draft_warnings.join("; ")
                ),
                Style::default().fg(Color::Yellow),
            ));
        } else if self.selected_prompt_has_alias_conflict() {
            spans.push(Span::styled(
                "  Conflicting overrides. Ctrl+S confirms this version",
                Style::default().fg(Color::Yellow),
            ));
        } else if self.settings.prompts.source_mixed {
            spans.push(Span::styled(
                "  Mixed family · Ctrl+S to unify, or reset/abandon",
                Style::default().fg(Color::Yellow),
            ));
        } else if self.settings.prompts.dirty() {
            spans.push(Span::styled(
                "  Draft · autosave pending",
                Style::default().fg(Color::Cyan),
            ));
        }
        Line::from(spans)
    }
}

fn char_to_byte_index(text: &str, character: usize) -> usize {
    text.char_indices()
        .nth(character)
        .map(|(index, _)| index)
        .unwrap_or(text.len())
}

fn prompt_cursor_line_column(text: &str, cursor: usize) -> (usize, usize) {
    let before = text.chars().take(cursor).collect::<String>();
    let line = before.chars().filter(|ch| *ch == '\n').count();
    let column = before
        .rsplit_once('\n')
        .map(|(_, tail)| tail.chars().count())
        .unwrap_or_else(|| before.chars().count());
    (line, column)
}

fn prompt_tab_labels(width: u16, tabs: &[PromptTabSpec]) -> (Vec<&'static str>, usize) {
    let candidates = [
        (tabs.iter().map(|tab| tab.full).collect::<Vec<_>>(), 2_usize),
        (
            tabs.iter().map(|tab| tab.compact).collect::<Vec<_>>(),
            1_usize,
        ),
        (
            tabs.iter().map(|tab| tab.single).collect::<Vec<_>>(),
            1_usize,
        ),
        (
            tabs.iter().map(|tab| tab.single).collect::<Vec<_>>(),
            0_usize,
        ),
    ];
    candidates
        .into_iter()
        .find(|(labels, gap)| {
            labels
                .iter()
                .map(|label| display_width(label))
                .sum::<usize>()
                .saturating_add((*gap).saturating_mul(labels.len().saturating_sub(1)))
                <= usize::from(width)
        })
        .unwrap_or_else(|| {
            (
                tabs.iter().map(|tab| tab.single).collect::<Vec<_>>(),
                0_usize,
            )
        })
}

impl PromptPresentation {
    fn new(entries: Vec<(PromptFamilyRowId, PromptFamilyEntry)>) -> Self {
        let mut groups: Vec<PromptPresentationGroup> = Vec::new();
        for (id, entry) in entries {
            let category = entry
                .definition
                .as_ref()
                .map(|definition| definition.category.clone())
                .unwrap_or_else(|| "Orphaned".to_owned());
            if let Some(group) = groups.iter_mut().find(|group| group.category == category) {
                group.entries.push((id, entry));
            } else {
                groups.push(PromptPresentationGroup {
                    category,
                    entries: vec![(id, entry)],
                });
            }
        }
        groups.sort_by(|left, right| prompt_category_cmp(&left.category, &right.category));
        for group in &mut groups {
            group.entries.sort_by(|(left_id, left), (right_id, right)| {
                prompt_entry_cmp(&group.category, left_id, left, right_id, right)
            });
        }
        Self { groups }
    }

    fn entries(&self) -> Vec<(PromptFamilyRowId, PromptFamilyEntry)> {
        self.groups
            .iter()
            .flat_map(|group| group.entries.iter().cloned())
            .collect()
    }

    fn len(&self) -> usize {
        self.groups.iter().map(|group| group.entries.len()).sum()
    }

    fn visual_row_count(&self) -> usize {
        self.groups
            .iter()
            .map(|group| 1 + group.entries.len() * PROMPT_LIST_ITEM_HEIGHT)
            .sum()
    }

    fn prompt_visual_range(&self, prompt_index: usize) -> Option<(usize, usize)> {
        let mut logical = 0_usize;
        let mut visual = 0_usize;
        for group in &self.groups {
            visual = visual.saturating_add(1);
            for _ in &group.entries {
                if logical == prompt_index {
                    return Some((visual, visual.saturating_add(PROMPT_LIST_ITEM_HEIGHT)));
                }
                logical = logical.saturating_add(1);
                visual = visual.saturating_add(PROMPT_LIST_ITEM_HEIGHT);
            }
        }
        None
    }

    fn scroll_visual_start(&self, prompt_offset: usize) -> usize {
        let mut logical = 0_usize;
        let mut visual = 0_usize;
        for group in &self.groups {
            if logical == prompt_offset {
                return visual;
            }
            visual = visual.saturating_add(1);
            for _ in &group.entries {
                if logical == prompt_offset {
                    return visual;
                }
                logical = logical.saturating_add(1);
                visual = visual.saturating_add(PROMPT_LIST_ITEM_HEIGHT);
            }
        }
        visual
    }

    fn max_scroll(&self, height: u16) -> usize {
        if self.len() == 0 || self.visual_row_count() <= usize::from(height) {
            return 0;
        }
        (0..self.len())
            .find(|offset| {
                self.visual_row_count()
                    .saturating_sub(self.scroll_visual_start(*offset))
                    <= usize::from(height)
            })
            .unwrap_or_else(|| self.len().saturating_sub(1))
    }

    fn scroll_for_selection(&self, selected: usize, height: u16) -> usize {
        let Some((_, selected_end)) = self.prompt_visual_range(selected) else {
            return 0;
        };
        let mut offset = selected;
        while offset > 0 {
            let previous = offset - 1;
            if selected_end.saturating_sub(self.scroll_visual_start(previous)) > usize::from(height)
            {
                break;
            }
            offset = previous;
        }
        offset.min(self.max_scroll(height))
    }
}

fn prompt_category_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    let key = |category: &str| {
        if category == "Orphaned" {
            (2_usize, usize::MAX)
        } else if let Some(rank) = PROMPT_CATEGORY_ORDER
            .iter()
            .position(|known| *known == category)
        {
            (0, rank)
        } else {
            (1, 0)
        }
    };
    key(left).cmp(&key(right)).then_with(|| {
        left.to_lowercase()
            .cmp(&right.to_lowercase())
            .then_with(|| left.cmp(right))
    })
}

fn prompt_runtime_order(category: &str) -> &'static [&'static str] {
    match category {
        "Workflows" => WORKFLOW_PROMPT_ORDER,
        "Shared" => SHARED_PROMPT_ORDER,
        "Task lifecycle" => TASK_LIFECYCLE_PROMPT_ORDER,
        "Context" => CONTEXT_PROMPT_ORDER,
        "Transport" => TRANSPORT_PROMPT_ORDER,
        "TUI" => TUI_PROMPT_ORDER,
        _ => &[],
    }
}

fn prompt_entry_cmp(
    category: &str,
    left_id: &PromptFamilyRowId,
    left: &PromptFamilyEntry,
    right_id: &PromptFamilyRowId,
    right: &PromptFamilyEntry,
) -> std::cmp::Ordering {
    let order = prompt_runtime_order(category);
    let rank = |id: &PromptFamilyRowId| {
        order
            .iter()
            .position(|ranked_id| *ranked_id == id.persisted_id())
    };
    match (rank(left_id), rank(right_id)) {
        (Some(left), Some(right)) => left.cmp(&right),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => prompt_entry_title(left)
            .to_lowercase()
            .cmp(&prompt_entry_title(right).to_lowercase())
            .then_with(|| prompt_entry_title(left).cmp(prompt_entry_title(right)))
            .then_with(|| left_id.persisted_id().cmp(right_id.persisted_id())),
    }
}

fn prompt_entry_title(entry: &PromptFamilyEntry) -> &str {
    entry
        .definition
        .as_ref()
        .map(|definition| definition.title.as_str())
        .unwrap_or("Orphaned override")
}

fn scrolled_prompt_offset(offset: usize, max_scroll: usize, delta: isize) -> usize {
    if delta >= 0 {
        offset.saturating_add(delta as usize).min(max_scroll)
    } else {
        offset.saturating_sub(delta.saturating_abs() as usize)
    }
}

fn prompt_rendered_grapheme(grapheme: &str) -> String {
    if grapheme == "\t" {
        "    ".to_owned()
    } else {
        grapheme.to_owned()
    }
}

fn prompt_visual_layout(text: &str, width: u16) -> PromptVisualLayout {
    let max_width = usize::from(width).max(1);
    let mut rows = Vec::new();
    let mut row_start = 0_usize;
    let mut row_width = 0_usize;
    let mut row_graphemes = Vec::new();
    let mut character = 0_usize;
    for grapheme in UnicodeSegmentation::graphemes(text, true) {
        let start = character;
        character = character.saturating_add(grapheme.chars().count());
        if grapheme == "\n" || grapheme == "\r\n" {
            rows.push(PromptVisualRow {
                start: row_start,
                end: start,
                width: row_width,
                ends_with_newline: true,
                graphemes: std::mem::take(&mut row_graphemes),
            });
            row_start = character;
            row_width = 0;
            continue;
        }
        let rendered = prompt_rendered_grapheme(grapheme);
        let grapheme_width = UnicodeWidthStr::width(rendered.as_str());
        if !row_graphemes.is_empty() && row_width.saturating_add(grapheme_width) > max_width {
            rows.push(PromptVisualRow {
                start: row_start,
                end: start,
                width: row_width,
                ends_with_newline: false,
                graphemes: std::mem::take(&mut row_graphemes),
            });
            row_start = start;
            row_width = 0;
        }
        row_width = row_width.saturating_add(grapheme_width);
        row_graphemes.push(PromptVisualGrapheme {
            start,
            end: character,
            width: grapheme_width,
            rendered,
        });
    }
    rows.push(PromptVisualRow {
        start: row_start,
        end: character,
        width: row_width,
        ends_with_newline: false,
        graphemes: row_graphemes,
    });
    PromptVisualLayout { rows }
}

impl PromptVisualLayout {
    fn caret_position(&self, text: &str, cursor: usize) -> (usize, usize) {
        let cursor = cursor.min(text.chars().count());
        for (index, row) in self.rows.iter().enumerate() {
            if cursor < row.end
                || (cursor == row.end
                    && (row.ends_with_newline
                        || index + 1 == self.rows.len()
                        || self.rows[index + 1].start > cursor))
            {
                return (index, row.display_width_to(cursor));
            }
        }
        let last = self.rows.len().saturating_sub(1);
        let row = &self.rows[last];
        (last, row.width)
    }

    fn cursor_for_display_column(&self, text: &str, row: usize, column: usize) -> usize {
        let Some(row) = self.rows.get(row) else {
            return text.chars().count();
        };
        let mut cursor = row.start;
        let mut display = 0_usize;
        let mut best_cursor = cursor;
        let mut best_distance = column;
        for grapheme in &row.graphemes {
            display = display.saturating_add(grapheme.width);
            cursor = grapheme.end;
            let distance = display.abs_diff(column);
            if distance <= best_distance {
                best_distance = distance;
                best_cursor = cursor;
            }
        }
        best_cursor
    }
}

impl PromptVisualRow {
    fn display_width_to(&self, cursor: usize) -> usize {
        let mut display = 0_usize;
        for grapheme in &self.graphemes {
            if cursor <= grapheme.start {
                break;
            }
            if cursor < grapheme.end {
                if cursor.saturating_sub(grapheme.start) >= grapheme.end.saturating_sub(cursor) {
                    display = display.saturating_add(grapheme.width);
                }
                break;
            }
            display = display.saturating_add(grapheme.width);
        }
        display
    }
}

fn prompt_syntax_styles(text: &str) -> Vec<Style> {
    let chars = text.chars().collect::<Vec<_>>();
    let mut styles = vec![Style::default(); chars.len()];
    let mut line_start = 0_usize;
    while line_start < chars.len() {
        let line_end = chars[line_start..]
            .iter()
            .position(|ch| *ch == '\n')
            .map(|offset| line_start + offset)
            .unwrap_or(chars.len());
        let mut cursor = line_start;
        while cursor + 1 < line_end {
            if chars[cursor] != '{' || chars[cursor + 1] != '{' {
                cursor += 1;
                continue;
            }
            let close = (cursor + 2..line_end).find(|index| {
                *index + 1 < line_end && chars[*index] == '}' && chars[*index + 1] == '}'
            });
            let (end, style) = if let Some(close) = close {
                (
                    close + 2,
                    Style::default()
                        .fg(Color::Magenta)
                        .add_modifier(Modifier::BOLD),
                )
            } else {
                (line_end, Style::default().fg(Color::Red))
            };
            styles[cursor..end].fill(style);
            cursor = end;
        }
        line_start = line_end.saturating_add(1);
    }
    styles
}

fn prompt_syntax_visual_line(row: &PromptVisualRow, styles: &[Style]) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    for grapheme in &row.graphemes {
        let style = styles.get(grapheme.start).copied().unwrap_or_default();
        if let Some(last) = spans.last_mut()
            && last.style == style
        {
            last.content.to_mut().push_str(&grapheme.rendered);
        } else {
            spans.push(Span::styled(grapheme.rendered.clone(), style));
        }
    }
    Line::from(spans)
}

fn prompt_status_style(status: PromptEntryStatus) -> Style {
    match status {
        PromptEntryStatus::Default => Style::default().fg(Color::DarkGray),
        PromptEntryStatus::Modified | PromptEntryStatus::Configured => {
            Style::default().fg(Color::Green)
        }
        PromptEntryStatus::Drifted => Style::default().fg(Color::Yellow),
        PromptEntryStatus::InvalidFallback | PromptEntryStatus::Orphaned => {
            Style::default().fg(Color::Red)
        }
    }
}

fn prompt_risk_style(risk: PromptRiskLevel) -> Style {
    match risk {
        PromptRiskLevel::Low => Style::default().fg(Color::DarkGray),
        PromptRiskLevel::Elevated => Style::default().fg(Color::Yellow),
        PromptRiskLevel::Critical => Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
    }
}

fn prompt_confirmation_label(confirmation: &PromptSettingsConfirmation) -> &'static str {
    match confirmation {
        PromptSettingsConfirmation::ApplyWarnings => "apply warnings and/or unify family",
        PromptSettingsConfirmation::ResetCurrent => "reset current",
        PromptSettingsConfirmation::ResetCategory => "reset category",
        PromptSettingsConfirmation::ResetAll => "reset all",
        PromptSettingsConfirmation::AbandonAndContinue(_) => "abandon pending family draft",
        PromptSettingsConfirmation::SelectEntry(_) => "abandon unsaved draft",
        PromptSettingsConfirmation::SelectMember(_) => "abandon pending family draft",
    }
}

#[cfg(test)]
mod tests {
    use ratatui::backend::TestBackend;
    use serde_json::{Value, json};

    use super::*;
    use crate::test_support::temp_git_repo;

    fn render_settings_for_test(
        app: &mut TuiApp,
        width: u16,
        height: u16,
        pane_id: u64,
        tab_id: u64,
    ) {
        app.layout = UiLayout::default();
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                app.render_settings(frame, area, pane_id, tab_id, true);
            })
            .unwrap();
    }

    fn render_prompt_settings_text(
        app: &mut TuiApp,
        width: u16,
        height: u16,
        pane_id: u64,
        tab_id: u64,
    ) -> String {
        app.layout = UiLayout::default();
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                app.render_prompt_settings(frame, frame.area(), pane_id, tab_id, true);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let mut text = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                text.push_str(buffer[(x, y)].symbol());
            }
            text.push('\n');
        }
        text
    }

    fn presentation_entry(
        id: &str,
        title: &str,
        category: &str,
    ) -> (PromptFamilyRowId, PromptFamilyEntry) {
        (
            PromptFamilyRowId::Family(id.to_owned()),
            PromptFamilyEntry {
                definition: Some(PromptFamilyDefinition {
                    id: id.to_owned(),
                    title: title.to_owned(),
                    description: String::new(),
                    category: category.to_owned(),
                    member_ids: vec![id.to_owned()],
                    risk_level: PromptRiskLevel::Low,
                    call_sites: vec![id.to_owned()],
                    default_template: String::new(),
                    default_hash: String::new(),
                    supported_variables: Vec::new(),
                    recommended_variables: Vec::new(),
                    required_structural_variables: Vec::new(),
                    configured: false,
                }),
                members: Vec::new(),
                effective_template: String::new(),
                status: PromptEntryStatus::Default,
                mixed: false,
                warning: None,
            },
        )
    }

    fn orphan_presentation_entry(id: &str) -> (PromptFamilyRowId, PromptFamilyEntry) {
        (
            PromptFamilyRowId::Orphan(id.to_owned()),
            PromptFamilyEntry {
                definition: None,
                members: Vec::new(),
                effective_template: String::new(),
                status: PromptEntryStatus::Orphaned,
                mixed: false,
                warning: None,
            },
        )
    }

    fn prompt_hit(app: &TuiApp, kind: PromptHitKind) -> PromptHit {
        app.layout
            .prompt_hits
            .iter()
            .find(|hit| hit.kind == kind)
            .copied()
            .unwrap_or_else(|| panic!("missing prompt hit {kind:?}"))
    }

    fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    #[test]
    fn prompt_settings_open_filter_edit_validate_and_insert_variable() {
        let (_temp, root) = temp_git_repo();
        let mut app = TuiApp::new(root).unwrap();
        app.open_prompt_settings();
        assert_eq!(app.settings.page, SettingsPage::Prompts);
        assert!(!app.filtered_prompt_entries().is_empty());

        app.settings.prompts.filter = "idle recovery".to_owned();
        app.load_selected_prompt_draft(0).unwrap();
        assert_eq!(app.filtered_prompt_entries().len(), 1);
        assert_eq!(
            app.selected_prompt_id().as_deref(),
            Some("transport.idle_recovery")
        );

        app.settings.prompts.region = PromptSettingsRegion::Editor;
        app.settings.prompts.draft = "{{unknown}}".to_owned();
        app.validate_prompt_draft();
        assert!(app.settings.prompts.validation_error.is_some());
        assert!(app.save_prompt_draft(PromptSave::Normal).is_err());

        app.load_selected_prompt_draft(0).unwrap();
        let before = app.settings.prompts.draft.clone();
        app.settings.prompts.inspector_tab = PromptInspectorTab::Variables;
        app.settings.prompts.region = PromptSettingsRegion::Inspector;
        app.settings.prompts.variable_selected = 0;
        app.handle_prompt_inspector_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.settings.prompts.draft.len() > before.len());
        assert_eq!(app.settings.prompts.region, PromptSettingsRegion::Editor);
    }

    #[test]
    fn prompt_settings_render_wide_and_narrow_layouts() {
        let (_temp, root) = temp_git_repo();
        let mut app = TuiApp::new(root).unwrap();
        app.open_prompt_settings();
        for (width, height) in [(140, 32), (72, 18)] {
            let backend = TestBackend::new(width, height);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal
                .draw(|frame| {
                    let area = frame.area();
                    app.render_prompt_settings(frame, area, 1, 1, true);
                })
                .unwrap();
        }
    }

    #[test]
    fn prompt_presentation_orders_known_unknown_and_orphaned_categories() {
        let presentation = PromptPresentation::new(vec![
            orphan_presentation_entry("retired.prompt"),
            presentation_entry("custom.zeta", "Zeta", "Zeta custom"),
            presentation_entry("transport.skill", "Skill", "Transport"),
            presentation_entry("custom.alpha", "Alpha", "alpha custom"),
            presentation_entry("workflow.ask.ask", "Ask", "Workflows"),
            presentation_entry("shared.plan", "Plan", "Shared"),
        ]);

        assert_eq!(
            presentation
                .groups
                .iter()
                .map(|group| group.category.as_str())
                .collect::<Vec<_>>(),
            [
                "Workflows",
                "Shared",
                "Transport",
                "alpha custom",
                "Zeta custom",
                "Orphaned",
            ]
        );
    }

    #[test]
    fn prompt_presentation_applies_runtime_ranks_then_title_and_stable_id() {
        let presentation = PromptPresentation::new(vec![
            presentation_entry(
                "callsite.task.retry_feedback",
                "A first title",
                "Task lifecycle",
            ),
            presentation_entry("custom.same.b", "Same", "Task lifecycle"),
            presentation_entry(
                "callsite.task.plan_revision",
                "Z last title",
                "Task lifecycle",
            ),
            presentation_entry("custom.alpha", "Alpha", "Task lifecycle"),
            presentation_entry("custom.same.a", "Same", "Task lifecycle"),
            presentation_entry(
                "callsite.task.implementation_retry",
                "Middle",
                "Task lifecycle",
            ),
        ]);

        assert_eq!(
            presentation.groups[0]
                .entries
                .iter()
                .map(|(id, _)| id.persisted_id())
                .collect::<Vec<_>>(),
            [
                "callsite.task.plan_revision",
                "callsite.task.implementation_retry",
                "callsite.task.retry_feedback",
                "custom.alpha",
                "custom.same.a",
                "custom.same.b",
            ]
        );
    }

    #[test]
    fn prompt_presentation_applies_each_explicit_runtime_phase_order() {
        for (category, expected) in [
            ("Workflows", WORKFLOW_PROMPT_ORDER),
            ("Shared", SHARED_PROMPT_ORDER),
            ("Task lifecycle", TASK_LIFECYCLE_PROMPT_ORDER),
            ("Context", CONTEXT_PROMPT_ORDER),
            ("Transport", TRANSPORT_PROMPT_ORDER),
            ("TUI", TUI_PROMPT_ORDER),
        ] {
            let presentation = PromptPresentation::new(
                expected
                    .iter()
                    .rev()
                    .map(|id| presentation_entry(id, id, category))
                    .collect(),
            );
            assert_eq!(
                presentation.groups[0]
                    .entries
                    .iter()
                    .map(|(id, _)| id.persisted_id())
                    .collect::<Vec<_>>(),
                expected,
                "{category}"
            );
        }
    }

    #[test]
    fn prompt_presentation_maps_headers_and_prompt_rows_across_groups() {
        let presentation = PromptPresentation::new(vec![
            presentation_entry("workflow.ask.ask", "Ask", "Workflows"),
            presentation_entry("shared.plan", "Plan", "Shared"),
        ]);

        assert_eq!(presentation.visual_row_count(), 6);
        assert_eq!(presentation.prompt_visual_range(0), Some((1, 3)));
        assert_eq!(presentation.prompt_visual_range(1), Some((4, 6)));
        assert_eq!(presentation.scroll_visual_start(0), 0);
        assert_eq!(presentation.scroll_visual_start(1), 3);
        assert_eq!(presentation.max_scroll(3), 1);
        assert_eq!(presentation.scroll_for_selection(1, 3), 1);
    }

    #[test]
    fn prompt_catalog_renders_group_counts_without_redundant_row_categories() {
        let (_temp, root) = temp_git_repo();
        let mut app = TuiApp::new(root).unwrap();
        app.open_prompt_settings();
        app.settings.prompts.filter = "workflow.ask.ask".to_owned();
        app.load_selected_prompt_draft(0).unwrap();

        for (width, height) in [(140, 32), (72, 18)] {
            let text = render_prompt_settings_text(&mut app, width, height, 1, 1);
            assert!(text.contains("Workflows (1)"), "{width}x{height}: {text}");
            assert!(
                text.contains("workflow.ask.ask"),
                "{width}x{height}: {text}"
            );
            assert!(!text.contains("Workflows · workflow.ask.ask"));
            assert!(!text.contains("Shared ("));
        }
    }

    #[test]
    fn grouped_search_uses_member_metadata_and_omits_empty_groups() {
        let (_temp, root) = temp_git_repo();
        let mut app = TuiApp::new(root).unwrap();
        app.open_prompt_settings();
        app.settings.prompts.filter = "workflow.plan_implement_review.plan".to_owned();
        app.load_selected_prompt_draft(0).unwrap();

        let presentation = app.prompt_presentation();
        assert_eq!(presentation.groups.len(), 1);
        assert_eq!(presentation.groups[0].category, "Shared");
        assert_eq!(presentation.groups[0].entries.len(), 1);
        assert_eq!(
            presentation.groups[0].entries[0].0.persisted_id(),
            "shared.plan"
        );
        let text = render_prompt_settings_text(&mut app, 72, 18, 1, 1);
        assert!(text.contains("Shared (1)"));
        assert!(!text.contains("Workflows ("));
    }

    #[test]
    fn mixed_family_members_require_explicit_selection_and_unification() {
        let (_temp, root) = temp_git_repo();
        let mut catalog = PromptCatalog::load_from_owner(&root).unwrap();
        catalog
            .save_override(
                "workflow.plan_implement_review.plan",
                "Workflow {{user_prompt}}".to_owned(),
                Vec::new(),
            )
            .unwrap();
        catalog
            .save_override(
                "tui.interactive.plan",
                "Interactive {{user_prompt}}".to_owned(),
                Vec::new(),
            )
            .unwrap();

        let mut app = TuiApp::new(root.clone()).unwrap();
        app.open_prompt_settings();
        assert_eq!(
            app.filtered_prompt_entries().len(),
            catalog.family_entries().len()
        );
        app.settings.prompts.filter = "shared.plan".to_owned();
        app.load_selected_prompt_draft(0).unwrap();
        assert!(app.settings.prompts.source_mixed);
        assert_eq!(app.settings.prompts.draft, "Workflow {{user_prompt}}");

        app.request_prompt_member_selection(1);
        assert_eq!(
            app.settings.prompts.confirmation,
            Some(PromptSettingsConfirmation::SelectMember(1))
        );
        app.handle_prompt_confirmation_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.settings.prompts.member_selected, 1);
        assert_eq!(app.settings.prompts.draft, "Interactive {{user_prompt}}");
        assert!(app.settings.prompts.source_mixed);

        app.save_prompt_draft(PromptSave::Normal).unwrap();
        assert_eq!(
            app.settings.prompts.confirmation,
            Some(PromptSettingsConfirmation::ApplyWarnings)
        );
        app.handle_prompt_confirmation_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!app.settings.prompts.source_mixed);
        let loaded = PromptCatalog::load_from_owner(&root).unwrap();
        assert_eq!(
            loaded.effective_template("workflow.plan_implement_review.plan", None),
            loaded.effective_template("tui.interactive.plan", None)
        );
        assert_eq!(
            loaded
                .effective_template("workflow.plan_implement_review.plan", None)
                .as_deref(),
            Some("Interactive {{user_prompt}}")
        );
    }

    #[test]
    fn tab_close_guards_pending_family_draft_until_confirmation() {
        let (_temp, root) = temp_git_repo();
        let mut app = TuiApp::new(root).unwrap();
        app.open_core_tab(MainView::Settings);
        let settings_id = app.active_tab_id().unwrap();
        app.push_tab(MainTabKind::Core(MainView::Dashboard));
        app.activate_tab_by_id(settings_id);
        app.open_prompt_settings();
        app.settings.prompts.source_mixed = true;
        assert!(matches!(
            app.active_pane_tab().map(|tab| &tab.kind),
            Some(MainTabKind::Core(MainView::Settings))
        ));
        app.close_active_tab();
        assert!(app.tabs.iter().any(|tab| tab.id == settings_id));
        assert_eq!(
            app.settings.prompts.confirmation,
            Some(PromptSettingsConfirmation::AbandonAndContinue(
                PromptSettingsContinuation::CloseTab(settings_id)
            ))
        );
        app.handle_prompt_confirmation_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!app.tabs.iter().any(|tab| tab.id == settings_id));
    }

    #[test]
    fn mouse_tab_switch_and_close_guard_pending_family_draft() {
        let (_temp, root) = temp_git_repo();
        let mut app = TuiApp::new(root).unwrap();
        app.open_core_tab(MainView::Settings);
        let settings_id = app.active_tab_id().unwrap();
        let dashboard_id = app.push_tab(MainTabKind::Core(MainView::Dashboard));
        app.activate_tab_by_id(settings_id);
        app.open_prompt_settings();
        app.settings.prompts.source_mixed = true;
        assert!(matches!(
            app.active_pane_tab().map(|tab| &tab.kind),
            Some(MainTabKind::Core(MainView::Settings))
        ));

        let backend = TestBackend::new(120, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| app.render_shell(frame, frame.area()))
            .unwrap();
        let dashboard_hit = app
            .layout
            .tab_hits
            .iter()
            .find(|hit| hit.id == dashboard_id)
            .cloned()
            .unwrap();
        let tab_strip_y = app
            .layout
            .pane_hits
            .iter()
            .find(|pane| pane.id == dashboard_hit.pane_id)
            .unwrap()
            .tab_strip
            .y;
        assert!(app.handle_tab_strip_mouse_down(
            dashboard_hit.x_start + (dashboard_hit.x_end - dashboard_hit.x_start) / 2,
            tab_strip_y,
        ));
        assert_eq!(app.active_tab_id(), Some(settings_id));
        assert_eq!(
            app.settings.prompts.confirmation,
            Some(PromptSettingsConfirmation::AbandonAndContinue(
                PromptSettingsContinuation::ActivateTab(dashboard_id)
            ))
        );
        app.handle_prompt_confirmation_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.active_tab_id(), Some(dashboard_id));

        app.activate_tab_by_id(settings_id);
        app.open_prompt_settings();
        app.settings.prompts.source_mixed = true;
        assert!(matches!(
            app.active_pane_tab().map(|tab| &tab.kind),
            Some(MainTabKind::Core(MainView::Settings))
        ));
        assert!(app.settings.prompts.pending_family_draft());
        terminal
            .draw(|frame| app.render_shell(frame, frame.area()))
            .unwrap();
        let settings_hit = app
            .layout
            .tab_hits
            .iter()
            .find(|hit| hit.id == settings_id)
            .cloned()
            .unwrap();
        let tab_strip_y = app
            .layout
            .pane_hits
            .iter()
            .find(|pane| pane.id == settings_hit.pane_id)
            .unwrap()
            .tab_strip
            .y;
        assert!(app.handle_tab_strip_mouse_down(settings_hit.close_x, tab_strip_y));
        assert!(app.tabs.iter().any(|tab| tab.id == settings_id));
        assert_eq!(
            app.settings.prompts.confirmation,
            Some(PromptSettingsConfirmation::AbandonAndContinue(
                PromptSettingsContinuation::CloseTab(settings_id)
            ))
        );
        app.handle_prompt_confirmation_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!app.tabs.iter().any(|tab| tab.id == settings_id));
    }

    #[test]
    fn inspector_renders_five_tabs_and_member_rows() {
        let (_temp, root) = temp_git_repo();
        let mut app = TuiApp::new(root).unwrap();
        app.open_prompt_settings();
        app.settings.prompts.filter = "shared.commit_message".to_owned();
        app.load_selected_prompt_draft(0).unwrap();
        app.settings.prompts.region = PromptSettingsRegion::Inspector;
        app.settings.prompts.inspector_tab = PromptInspectorTab::Members;
        render_settings_for_test(&mut app, 140, 32, 3, 5);
        let tab_count = app
            .layout
            .prompt_hits
            .iter()
            .filter(|hit| matches!(hit.kind, PromptHitKind::InspectorTab(_)))
            .count();
        assert_eq!(tab_count, 5);
        assert!(
            app.layout
                .prompt_hits
                .iter()
                .any(|hit| hit.kind == PromptHitKind::MemberRow(2))
        );

        render_settings_for_test(&mut app, 72, 18, 3, 5);
        let tab_count = app
            .layout
            .prompt_hits
            .iter()
            .filter(|hit| matches!(hit.kind, PromptHitKind::InspectorTab(_)))
            .count();
        assert_eq!(tab_count, 5);
    }

    #[test]
    fn prompt_navigation_labels_adapt_without_clipping_tabs() {
        let tabs = [
            PromptTabSpec {
                full: "General",
                compact: "Gen",
                single: "G",
                active: true,
                kind: PromptHitKind::Page(SettingsPage::General),
            },
            PromptTabSpec {
                full: "Prompts",
                compact: "Prm",
                single: "P",
                active: false,
                kind: PromptHitKind::Page(SettingsPage::Prompts),
            },
            PromptTabSpec {
                full: "Inspector",
                compact: "Ins",
                single: "I",
                active: false,
                kind: PromptHitKind::Region(PromptSettingsRegion::Inspector),
            },
        ];
        assert_eq!(
            prompt_tab_labels(40, &tabs).0,
            ["General", "Prompts", "Inspector"]
        );
        assert_eq!(prompt_tab_labels(13, &tabs).0, ["Gen", "Prm", "Ins"]);
        assert_eq!(prompt_tab_labels(5, &tabs).0, ["G", "P", "I"]);

        let (_temp, root) = temp_git_repo();
        let mut app = TuiApp::new(root).unwrap();
        app.settings.page = SettingsPage::Prompts;
        app.settings.prompts.catalog = None;
        render_settings_for_test(&mut app, 9, 12, 17, 23);
        let hits = &app.layout.prompt_hits;
        assert_eq!(hits.len(), 5);
        assert!(hits.iter().all(|hit| hit.pane_id == 17 && hit.tab_id == 23));
        assert!(
            hits.iter()
                .all(|hit| hit.area.x.saturating_add(hit.area.width) <= 9)
        );
        assert!(
            hits.iter()
                .any(|hit| hit.kind == PromptHitKind::Page(SettingsPage::General))
        );
        assert!(
            hits.iter()
                .any(|hit| hit.kind == PromptHitKind::Page(SettingsPage::Prompts))
        );
    }

    #[test]
    fn general_settings_navigation_reserves_its_own_row() {
        let (_temp, root) = temp_git_repo();
        let mut app = TuiApp::new(root).unwrap();
        render_settings_for_test(&mut app, 100, 24, 17, 23);

        assert_eq!(
            prompt_hit(&app, PromptHitKind::Page(SettingsPage::General))
                .area
                .y,
            0
        );
        let first_settings_row = app
            .layout
            .main_content_hits
            .iter()
            .filter(|hit| matches!(hit.kind, MainContentHitKind::SettingsCell { .. }))
            .map(|hit| hit.area.y)
            .min();
        assert_eq!(first_settings_row, Some(3));
    }

    #[test]
    fn prompt_page_region_and_search_clicks_use_mouse_dispatch() {
        let (_temp, root) = temp_git_repo();
        let mut app = TuiApp::new(root).unwrap();
        app.onboarding = None;
        app.open_core_tab(MainView::Settings);
        let backend = TestBackend::new(78, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                app.render_shell(frame, area);
            })
            .unwrap();
        let page = prompt_hit(&app, PromptHitKind::Page(SettingsPage::Prompts));
        let (app_tx, _app_rx) = mpsc::unbounded_channel();
        let (log_tx, _log_rx) = mpsc::unbounded_channel();
        app.handle_mouse_event_with_channels(
            mouse(
                MouseEventKind::Down(MouseButton::Left),
                page.area.x,
                page.area.y,
            ),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        assert_eq!(app.settings.page, SettingsPage::Prompts);

        terminal
            .draw(|frame| {
                let area = frame.area();
                app.render_shell(frame, area);
            })
            .unwrap();
        let inspector = prompt_hit(&app, PromptHitKind::Region(PromptSettingsRegion::Inspector));
        app.handle_mouse_event_with_channels(
            mouse(
                MouseEventKind::Down(MouseButton::Left),
                inspector.area.x,
                inspector.area.y,
            ),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        assert_eq!(app.settings.prompts.region, PromptSettingsRegion::Inspector);
        assert_eq!(app.active_pane_tab_id(), Some(inspector.tab_id));

        app.settings.prompts.region = PromptSettingsRegion::List;
        terminal
            .draw(|frame| {
                let area = frame.area();
                app.render_shell(frame, area);
            })
            .unwrap();
        let search = prompt_hit(&app, PromptHitKind::Search);
        app.handle_mouse_event_with_channels(
            mouse(
                MouseEventKind::Down(MouseButton::Left),
                search.area.x,
                search.area.y,
            ),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        assert!(app.settings.prompts.search_editing);
        assert_eq!(app.settings.prompts.region, PromptSettingsRegion::List);
    }

    #[test]
    fn prompt_row_clicks_use_guard_double_click_and_scrolled_mapping() {
        let (_temp, root) = temp_git_repo();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.open_prompt_settings();
        app.settings.prompts.list_scroll = 2;
        render_settings_for_test(&mut app, 72, 18, 3, 5);
        let row = prompt_hit(&app, PromptHitKind::PromptRow(2));
        app.handle_prompt_mouse_down(row, row.area.x, row.area.y);
        assert_eq!(app.settings.prompts.selected, 2);
        assert_eq!(app.settings.prompts.region, PromptSettingsRegion::List);
        app.handle_prompt_mouse_down(row, row.area.x, row.area.y);
        assert_eq!(app.settings.prompts.region, PromptSettingsRegion::Editor);

        let mut guarded = TuiApp::new(root).unwrap();
        guarded.open_prompt_settings();
        guarded.settings.prompts.draft = "{{invalid".to_owned();
        guarded.settings.prompts.cursor = guarded.settings.prompts.draft.chars().count();
        guarded.validate_prompt_draft();
        render_settings_for_test(&mut guarded, 72, 18, 7, 11);
        let next = prompt_hit(&guarded, PromptHitKind::PromptRow(1));
        guarded.handle_prompt_mouse_down(next, next.area.x, next.area.y);
        assert_eq!(guarded.settings.prompts.selected, 0);
        assert_eq!(
            guarded.settings.prompts.confirmation,
            Some(PromptSettingsConfirmation::SelectEntry(1))
        );
        assert_eq!(guarded.settings.prompts.region, PromptSettingsRegion::List);
        guarded.settings.prompts.confirmation = None;
        let general = prompt_hit(&guarded, PromptHitKind::Page(SettingsPage::General));
        guarded.handle_prompt_mouse_down(general, general.area.x, general.area.y);
        assert_eq!(guarded.settings.page, SettingsPage::Prompts);
        assert_eq!(
            guarded.settings.prompts.confirmation,
            Some(PromptSettingsConfirmation::AbandonAndContinue(
                PromptSettingsContinuation::GeneralPage
            ))
        );
    }

    #[test]
    fn prompt_headers_focus_without_selecting_and_rows_map_after_group_boundaries() {
        let (_temp, root) = temp_git_repo();
        let mut app = TuiApp::new(root).unwrap();
        app.open_prompt_settings();
        let presentation = app.prompt_presentation();
        let shared_index = presentation.groups[0].entries.len();
        assert_eq!(presentation.groups[1].category, "Shared");

        app.settings.prompts.list_scroll = shared_index;
        app.settings.prompts.region = PromptSettingsRegion::List;
        render_settings_for_test(&mut app, 72, 18, 3, 5);
        let viewport = prompt_hit(&app, PromptHitKind::ListViewport);
        assert!(
            app.layout
                .prompt_hits
                .iter()
                .filter(|hit| matches!(hit.kind, PromptHitKind::PromptRow(_)))
                .all(|hit| hit.area.y > viewport.area.y)
        );

        let selected = app.settings.prompts.selected;
        app.settings.prompts.region = PromptSettingsRegion::Editor;
        app.handle_prompt_mouse_down(viewport, viewport.area.x, viewport.area.y);
        assert_eq!(app.settings.prompts.selected, selected);
        assert_eq!(app.settings.prompts.region, PromptSettingsRegion::List);

        let first_shared = prompt_hit(&app, PromptHitKind::PromptRow(shared_index));
        app.handle_prompt_mouse_down(first_shared, first_shared.area.x, first_shared.area.y);
        assert_eq!(app.settings.prompts.selected, shared_index);
    }

    #[test]
    fn prompt_keyboard_navigation_crosses_group_headers_logically() {
        let (_temp, root) = temp_git_repo();
        let mut app = TuiApp::new(root).unwrap();
        app.open_prompt_settings();
        let workflows = app.prompt_presentation().groups[0].entries.len();
        app.load_selected_prompt_draft(workflows - 1).unwrap();
        app.settings.prompts.region = PromptSettingsRegion::List;
        render_settings_for_test(&mut app, 72, 18, 3, 5);

        app.handle_prompt_list_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.settings.prompts.selected, workflows);
        assert_eq!(
            app.selected_prompt_family_definition().unwrap().category,
            "Shared"
        );
    }

    #[test]
    fn prompt_editor_visual_layout_maps_ascii_unicode_and_soft_wraps() {
        let ascii = prompt_visual_layout("abcdef", 4);
        assert_eq!(ascii.rows.len(), 2);
        assert_eq!(ascii.caret_position("abcdef", 4), (1, 0));
        assert_eq!(ascii.cursor_for_display_column("abcdef", 0, 2), 2);

        let wide = prompt_visual_layout("a界b", 3);
        assert_eq!(wide.rows.len(), 2);
        assert_eq!(wide.rows[0].width, 3);
        assert_eq!(wide.caret_position("a界b", 2), (1, 0));
        assert_eq!(wide.cursor_for_display_column("a界b", 0, 2), 2);

        let hard = prompt_visual_layout("ab\n界", 4);
        assert_eq!(hard.caret_position("ab\n界", 2), (0, 2));
        assert_eq!(hard.caret_position("ab\n界", 3), (1, 0));

        for grapheme in ["👩‍💻", "👍🏽"] {
            let text = format!("{grapheme}x");
            let grapheme_end = grapheme.chars().count();
            let layout = prompt_visual_layout(&text, 2);
            assert_eq!(layout.rows.len(), 2);
            assert_eq!(layout.rows[0].start, 0);
            assert_eq!(layout.rows[0].end, grapheme_end);
            assert_eq!(layout.rows[0].width, 2);
            assert_eq!(layout.rows[0].graphemes.len(), 1);
            assert_eq!(layout.caret_position(&text, grapheme_end), (1, 0));
            assert_eq!(layout.cursor_for_display_column(&text, 0, 1), grapheme_end);
        }

        let tabbed = prompt_visual_layout("\tx", 4);
        assert_eq!(tabbed.rows.len(), 2);
        assert_eq!(tabbed.rows[0].width, 4);
        assert_eq!(tabbed.cursor_for_display_column("\tx", 0, 2), 1);
        let tab_line = prompt_syntax_visual_line(&tabbed.rows[0], &prompt_syntax_styles("\tx"));
        assert_eq!(
            tab_line
                .spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>(),
            "    "
        );

        let (_temp, root) = temp_git_repo();
        let mut app = TuiApp::new(root).unwrap();
        app.open_prompt_settings();
        app.settings.prompts.draft = "abcdefgh".to_owned();
        app.settings.prompts.editor_scroll = 1;
        let body = PromptHit {
            pane_id: 1,
            tab_id: 1,
            area: Rect::new(4, 6, 4, 2),
            kind: PromptHitKind::EditorBody,
        };
        app.handle_prompt_mouse_down(body, 6, 6);
        assert_eq!(app.settings.prompts.cursor, 6);
        assert_eq!(app.settings.prompts.region, PromptSettingsRegion::Editor);
    }

    #[test]
    fn prompt_wheel_scrolls_only_viewport_and_restores_inspector_modes() {
        let (_temp, root) = temp_git_repo();
        let mut app = TuiApp::new(root).unwrap();
        app.open_prompt_settings();
        let selected = app.settings.prompts.selected;
        let cursor = app.settings.prompts.cursor;
        let region = app.settings.prompts.region;
        let focus = app.focus_pane;
        let active_pane = app.active_pane_id;

        let list_hit = PromptHit {
            pane_id: 1,
            tab_id: 1,
            area: Rect::new(0, 0, 20, 2),
            kind: PromptHitKind::ListViewport,
        };
        assert!(app.handle_prompt_mouse_wheel(list_hit, 1));
        assert_eq!(app.settings.prompts.list_scroll, 1);
        assert_eq!(app.settings.prompts.selected, selected);
        assert_eq!(app.settings.prompts.cursor, cursor);
        assert_eq!(app.settings.prompts.region, region);
        assert_eq!(app.focus_pane, focus);
        assert_eq!(app.active_pane_id, active_pane);

        app.settings.prompts.draft = (0..30)
            .map(|index| format!("row {index}"))
            .collect::<Vec<_>>()
            .join("\n");
        let editor_hit = PromptHit {
            pane_id: 1,
            tab_id: 1,
            area: Rect::new(0, 0, 20, 2),
            kind: PromptHitKind::EditorBody,
        };
        assert!(app.handle_prompt_mouse_wheel(editor_hit, 1));
        assert_eq!(app.settings.prompts.editor_scroll, 3);
        assert_eq!(app.settings.prompts.selected, selected);
        assert_eq!(app.settings.prompts.cursor, cursor);
        assert_eq!(app.settings.prompts.region, region);
        assert_eq!(app.focus_pane, focus);
        assert_eq!(app.active_pane_id, active_pane);

        app.settings.prompts.inspector_tab = PromptInspectorTab::Info;
        let inspector_hit = PromptHit {
            pane_id: 1,
            tab_id: 1,
            area: Rect::new(0, 0, 12, 1),
            kind: PromptHitKind::InspectorViewport,
        };
        assert!(app.handle_prompt_mouse_wheel(inspector_hit, 1));
        let info_scroll = app.settings.prompts.inspector_scrolls[PromptInspectorTab::Info.index()];
        assert!(info_scroll > 0);
        app.settings.prompts.inspector_tab = PromptInspectorTab::Variables;
        assert_eq!(
            app.settings.prompts.inspector_scrolls[PromptInspectorTab::Variables.index()],
            0
        );
        assert_eq!(
            app.settings.prompts.inspector_scrolls[PromptInspectorTab::Info.index()],
            info_scroll
        );
        assert_eq!(app.settings.prompts.region, region);
        assert_eq!(app.focus_pane, focus);
        assert_eq!(app.active_pane_id, active_pane);
    }

    #[test]
    fn prompt_keyboard_navigation_reveals_mouse_scrolled_selection_and_caret() {
        let (_temp, root) = temp_git_repo();
        let mut app = TuiApp::new(root).unwrap();
        app.onboarding = None;
        app.open_core_tab(MainView::Settings);
        app.open_prompt_settings();
        app.settings.prompts.region = PromptSettingsRegion::List;
        let backend = TestBackend::new(72, 18);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                app.render_shell(frame, area);
            })
            .unwrap();
        let list = prompt_hit(&app, PromptHitKind::ListViewport);
        for _ in 0..5 {
            app.handle_prompt_mouse_wheel(list, 1);
        }
        assert!(app.settings.prompts.list_scroll > app.settings.prompts.selected);
        app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.settings.prompts.selected, 1);
        assert!(app.settings.prompts.list_scroll <= 1);

        app.settings.prompts.region = PromptSettingsRegion::Editor;
        app.settings.prompts.draft = (0..30)
            .map(|index| format!("line {index}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.settings.prompts.cursor = 0;
        terminal
            .draw(|frame| {
                let area = frame.area();
                app.render_shell(frame, area);
            })
            .unwrap();
        let editor = prompt_hit(&app, PromptHitKind::EditorBody);
        app.handle_prompt_mouse_wheel(editor, 1);
        assert_eq!(app.settings.prompts.editor_scroll, 3);
        app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(app.settings.prompts.cursor, 1);
        assert_eq!(app.settings.prompts.editor_scroll, 0);
    }

    #[test]
    fn prompt_variable_double_click_inserts_and_focuses_editor() {
        let (_temp, root) = temp_git_repo();
        let mut app = TuiApp::new(root).unwrap();
        app.open_prompt_settings();
        let variable_entry = app
            .filtered_prompt_entries()
            .iter()
            .position(|(_, entry)| {
                entry
                    .definition
                    .as_ref()
                    .is_some_and(|definition| !definition.supported_variables.is_empty())
            })
            .unwrap();
        app.load_selected_prompt_draft(variable_entry).unwrap();
        let before = app.settings.prompts.draft.clone();
        let hit = PromptHit {
            pane_id: 1,
            tab_id: 1,
            area: Rect::new(0, 0, 20, 1),
            kind: PromptHitKind::VariableRow(0),
        };
        app.handle_prompt_mouse_down(hit, 0, 0);
        assert_eq!(app.settings.prompts.draft, before);
        assert_eq!(app.settings.prompts.variable_selected, 0);
        app.handle_prompt_mouse_down(hit, 0, 0);
        assert!(app.settings.prompts.draft.len() > before.len());
        assert_eq!(app.settings.prompts.region, PromptSettingsRegion::Editor);
    }

    #[test]
    fn prompt_settings_external_change_requires_resolution_for_dirty_entry() {
        let (_temp, root) = temp_git_repo();
        let mut app = TuiApp::new(root).unwrap();
        app.open_prompt_settings();
        app.settings.prompts.region = PromptSettingsRegion::Editor;
        app.insert_prompt_text(" changed");
        let id = app.selected_prompt_id().unwrap();
        let definition = app
            .settings
            .prompts
            .catalog
            .as_ref()
            .unwrap()
            .definition(&id)
            .unwrap();
        let mut file = crate::prompt_catalog::PromptOverridesFile::default();
        file.overrides.insert(
            id,
            crate::prompt_catalog::PromptOverride {
                template: definition.default_template.clone(),
                base_hash: definition.default_hash.clone(),
                acknowledged_warnings: Vec::new(),
            },
        );
        let path = app.settings.prompts.catalog.as_ref().unwrap().path();
        write_json(path, &file).unwrap();
        app.detect_external_prompt_change();
        assert!(app.settings.prompts.external_conflict);
    }

    #[test]
    fn prompt_settings_external_alias_edit_stops_autosave_until_overwrite() {
        let id = "callsite.task.tests_rework";
        for key in [id, "callsite.task.checks_rework"] {
            let (_temp, root) = temp_git_repo();
            let path = crate::prompt_catalog::prompts_path(&root);
            let mut app = TuiApp::new(root).unwrap();
            app.open_prompt_settings();
            app.settings.prompts.filter = id.into();
            app.load_selected_prompt_draft(0).unwrap();
            app.insert_prompt_text(" local");
            let draft = app.settings.prompts.draft.clone();
            let doc = json!({"version":crate::prompt_catalog::PROMPT_OVERRIDES_VERSION,"overrides":{
                (key):{"template":"external {{prompt}} {{tests_rework_feedback}}","base_hash":"a"}
            }});
            write_json(&path, &doc).unwrap();
            app.settings.prompts.last_edit =
                Some(std::time::Instant::now() - PROMPT_AUTOSAVE_DEBOUNCE);
            app.detect_external_prompt_change();
            assert!(app.settings.prompts.external_conflict);
            app.maybe_autosave_prompt_draft();
            assert_eq!(read_json::<Value>(&path).unwrap(), doc);
            app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE));
            assert!(!app.settings.prompts.external_conflict);
            assert_eq!(
                read_json::<Value>(&path).unwrap()["overrides"][id]["template"],
                draft
            );
        }
    }

    #[test]
    fn prompt_settings_explicit_save_consolidates_unchanged_aliases() {
        let id = "callsite.task.tests_rework";
        let old = "callsite.task.checks_rework";
        let template = "same {{prompt}} {{tests_rework_feedback}}";
        for pair in [false, true] {
            let (_temp, root) = temp_git_repo();
            let path = crate::prompt_catalog::prompts_path(&root);
            let mut doc = json!({"version":crate::prompt_catalog::PROMPT_OVERRIDES_VERSION,"overrides":{
                (old):{"template":"same {{prompt}} {{checks_rework_feedback}}","base_hash":"a"}
            }});
            if pair {
                doc["overrides"][id] = json!({"template":template,"base_hash":"b"});
            }
            write_json(&path, &doc).unwrap();
            let mut app = TuiApp::new(root).unwrap();
            app.open_prompt_settings();
            app.settings.prompts.filter = id.into();
            app.load_selected_prompt_draft(0).unwrap();
            assert!(!app.selected_prompt_has_alias_conflict());
            assert!(!app.settings.prompts.dirty());
            assert_eq!(read_json::<Value>(&path).unwrap(), doc);
            app.handle_prompt_settings_key(KeyEvent::new(
                KeyCode::Char('s'),
                KeyModifiers::CONTROL,
            ));
            let saved: Value = read_json(&path).unwrap();
            assert!(saved["overrides"].get(old).is_none());
            assert_eq!(saved["overrides"][id]["template"], template);
        }
    }

    #[test]
    fn prompt_settings_test_alias_conflict_requires_explicit_save() {
        let (_temp, root) = temp_git_repo();
        let path = crate::prompt_catalog::prompts_path(&root);
        let id = "callsite.task.tests_rework";
        let old = "callsite.task.checks_rework";
        let doc = json!({"version":crate::prompt_catalog::PROMPT_OVERRIDES_VERSION,"overrides":{
            (id):{"template":"new {{prompt}} {{tests_rework_feedback}}","base_hash":"a"},
            (old):{"template":"old {{prompt}} {{checks_rework_feedback}}","base_hash":"b"}
        }});
        write_json(&path, &doc).unwrap();
        let mut app = TuiApp::new(root).unwrap();
        app.open_prompt_settings();
        app.settings.prompts.filter = id.into();
        app.load_selected_prompt_draft(0).unwrap();
        assert!(app.selected_prompt_has_alias_conflict());
        app.settings.prompts.region = PromptSettingsRegion::Editor;
        app.insert_prompt_text(" edit");
        app.settings.prompts.last_edit = Some(std::time::Instant::now() - PROMPT_AUTOSAVE_DEBOUNCE);
        app.maybe_autosave_prompt_draft();
        assert_eq!(read_json::<Value>(&path).unwrap(), doc);
        app.load_selected_prompt_draft(0).unwrap();
        assert!(!app.settings.prompts.dirty());
        app.handle_prompt_settings_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
        let saved: Value = read_json(&path).unwrap();
        assert!(saved["overrides"].get(old).is_none());
        assert_eq!(
            saved["overrides"][id]["template"],
            doc["overrides"][id]["template"]
        );
    }

    #[test]
    fn prompt_settings_legacy_autosave_replaces_the_document_without_conflict() {
        let (_temp, root) = temp_git_repo();
        let path = crate::prompt_catalog::prompts_path(&root);
        write_json(
            &path,
            &json!({
                "version": 2,
                "unknown_field": "discard",
                "overrides": {
                    "retired.prompt": {
                        "template": "legacy orphan",
                        "base_hash": "legacy"
                    }
                }
            }),
        )
        .unwrap();
        let mut app = TuiApp::new(root).unwrap();
        app.open_prompt_settings();
        assert!(
            app.settings
                .prompts
                .catalog
                .as_ref()
                .unwrap()
                .warnings()
                .iter()
                .any(|warning| warning.contains("next successful save or reset"))
        );
        app.settings.prompts.filter = "workflow.ask.ask".to_owned();
        app.load_selected_prompt_draft(0).unwrap();
        app.settings.prompts.region = PromptSettingsRegion::Editor;
        app.insert_prompt_text("Be concise.\n");
        app.settings.prompts.last_edit =
            Some(std::time::Instant::now() - PROMPT_AUTOSAVE_DEBOUNCE - Duration::from_millis(1));

        app.maybe_autosave_prompt_draft();

        assert!(!app.settings.prompts.external_conflict);
        assert!(app.error_message.is_none());
        let document: Value = read_json(path).unwrap();
        assert_eq!(
            document["version"],
            crate::prompt_catalog::PROMPT_OVERRIDES_VERSION
        );
        assert_eq!(document.as_object().unwrap().len(), 2);
        assert!(document.get("unknown_field").is_none());
        assert!(document["overrides"].get("retired.prompt").is_none());
        assert!(
            document["overrides"]["workflow.ask.ask"]["template"]
                .as_str()
                .unwrap()
                .contains("Be concise.")
        );
    }

    #[test]
    fn prompt_settings_merges_external_change_to_other_entry_while_draft_is_dirty() {
        let (_temp, root) = temp_git_repo();
        let mut app = TuiApp::new(root).unwrap();
        app.open_prompt_settings();
        let selected_id = app.selected_prompt_id().unwrap();
        app.settings.prompts.region = PromptSettingsRegion::Editor;
        app.insert_prompt_text(" local draft");
        let draft = app.settings.prompts.draft.clone();
        let other_id = "transport.skill";
        assert_ne!(selected_id, other_id);
        let definition = app
            .settings
            .prompts
            .catalog
            .as_ref()
            .unwrap()
            .definition(other_id)
            .unwrap();
        let template = definition.default_template.clone();
        let warnings = app
            .settings
            .prompts
            .catalog
            .as_ref()
            .unwrap()
            .validate_draft(other_id, &template)
            .unwrap();
        let mut file = crate::prompt_catalog::PromptOverridesFile::default();
        file.overrides.insert(
            other_id.to_owned(),
            crate::prompt_catalog::PromptOverride {
                template: template.clone(),
                base_hash: definition.default_hash.clone(),
                acknowledged_warnings: crate::prompt_catalog::warning_acknowledgments(
                    &template, &warnings,
                ),
            },
        );
        let path = app.settings.prompts.catalog.as_ref().unwrap().path();
        write_json(path, &file).unwrap();

        app.detect_external_prompt_change();

        assert!(!app.settings.prompts.external_conflict);
        assert_eq!(app.settings.prompts.draft, draft);
        assert!(
            app.settings
                .prompts
                .catalog
                .as_ref()
                .unwrap()
                .override_value(other_id)
                .is_some()
        );
    }
}
