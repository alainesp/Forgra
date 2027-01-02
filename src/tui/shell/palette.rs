use super::super::task_labels::{active_task_display_name, active_task_full_title};
use super::*;

#[derive(Debug, Clone)]
pub(in crate::tui) struct CommandPalette {
    pub(in crate::tui) query: String,
    pub(in crate::tui) selected: usize,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct PaletteEntry {
    pub(in crate::tui) label: String,
    pub(in crate::tui) kind: PaletteEntryKind,
    search_text: String,
}

#[derive(Debug, Clone)]
pub(in crate::tui) enum PaletteEntryKind {
    ChatTree,
    Handoff,
    ReviewPlan,
    RefreshProviders,
    SyncTrackers,
    Core(MainView),
    HarnessLimits,
    File(Utf8PathBuf),
    GitChange(GitChangeEntry),
    RecentTask(Uuid),
    ActiveTask(TaskKey),
    PlanApproval { key: UserQuestionKey },
    CodexQuestion { key: UserQuestionKey, tab_id: u64 },
    AgentProgress,
    SplitRight,
    SplitDown,
    FocusPane(PaneFocusDirection),
    ClosePane,
    Theme(ThemeId),
}

impl PaletteEntry {
    pub(in crate::tui) fn new(label: impl Into<String>, kind: PaletteEntryKind) -> Self {
        let label = label.into();
        let search_text = normalize_palette_search_text(&label);
        Self {
            label,
            kind,
            search_text,
        }
    }

    pub(in crate::tui) fn with_search_terms<I, S>(
        label: impl Into<String>,
        kind: PaletteEntryKind,
        search_terms: I,
    ) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let label = label.into();
        let mut search_text = normalize_palette_search_text(&label);
        for term in search_terms {
            search_text.push('\0');
            search_text.push_str(&normalize_palette_search_text(term.as_ref()));
        }
        Self {
            label,
            kind,
            search_text,
        }
    }

    fn matches_query(&self, query: &str) -> bool {
        self.search_text.contains(query)
    }
}

impl TuiApp {
    pub(in crate::tui) fn render_command_palette(&mut self, frame: &mut Frame<'_>, area: Rect) {
        let Some(palette) = self.command_palette.clone() else {
            return;
        };
        let entries = self.palette_entries(&palette.query);
        let height = (entries.len() as u16).saturating_add(4).clamp(6, 16);
        let width = area.width.saturating_sub(4).clamp(32, 76);
        let popup = centered_rect(width, height, area);
        clear_surface(frame, popup, self.palette);
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(3), Constraint::Min(1)])
            .split(popup);
        frame.render_widget(
            Paragraph::new(palette.query.as_str()).block(panel_block("Command", self.palette)),
            chunks[0],
        );
        let items = if entries.is_empty() {
            vec![ListItem::new("No matches")]
        } else {
            entries
                .iter()
                .map(|entry| ListItem::new(entry.label.clone()))
                .collect::<Vec<_>>()
        };
        let mut state = ListState::default();
        if !entries.is_empty() {
            state.select(Some(palette.selected.min(entries.len() - 1)));
        }
        frame.render_stateful_widget(
            List::new(items)
                .block(panel_block("Open", self.palette))
                .highlight_style(self.palette.selection_style())
                .highlight_symbol("> "),
            chunks[1],
            &mut state,
        );
        if !entries.is_empty() {
            self.push_popover_row_hits_from(
                chunks[1],
                state.offset()..entries.len(),
                0,
                PopoverHitKind::CommandPaletteEntry,
            );
        }
    }

    pub(in crate::tui) fn palette_entries(&self, query: &str) -> Vec<PaletteEntry> {
        let query = normalize_palette_query(query);
        let mut entries = self.default_palette_entries();
        if self.has_enabled_trackers() && !self.github_sync_pending {
            entries.push(PaletteEntry::with_search_terms(
                "Sync trackers",
                PaletteEntryKind::SyncTrackers,
                ["backlog", "sync now", "github", "linear", "jira"],
            ));
        }
        if self.can_handoff() {
            entries.push(PaletteEntry::new(
                "Continue with saved chat context",
                PaletteEntryKind::Handoff,
            ));
        }
        if self.tree_available() {
            entries.push(PaletteEntry::new(
                "Switch chat worktree",
                PaletteEntryKind::ChatTree,
            ));
        }
        if self.plan_ready() {
            entries.push(PaletteEntry::new(
                "Review Proposed Plan",
                PaletteEntryKind::ReviewPlan,
            ));
        }
        if self
            .active_tab_id()
            .and_then(|id| self.agent_progress_progress(id))
            .is_some_and(|progress| progress.has_dialog_content())
        {
            entries.push(PaletteEntry::new(
                "Agent Progress",
                PaletteEntryKind::AgentProgress,
            ));
        }
        if !query.is_empty() {
            entries.extend(self.query_only_palette_entries());
        }
        entries
            .into_iter()
            .filter(|entry| entry.matches_query(&query))
            .collect()
    }

    fn default_palette_entries(&self) -> Vec<PaletteEntry> {
        let mut entries = vec![
            PaletteEntry::new("Dashboard", PaletteEntryKind::Core(MainView::Dashboard)),
            PaletteEntry::new(
                "Archived Tasks",
                PaletteEntryKind::Core(MainView::ArchivedTasks),
            ),
            PaletteEntry::new("Charts", PaletteEntryKind::Core(MainView::Charts)),
            PaletteEntry::new("Queue", PaletteEntryKind::Core(MainView::Queue)),
            PaletteEntry::new("Refresh providers", PaletteEntryKind::RefreshProviders),
            PaletteEntry::new("Doctor", PaletteEntryKind::Core(MainView::Doctor)),
            PaletteEntry::new("Settings", PaletteEntryKind::Core(MainView::Settings)),
            PaletteEntry::with_search_terms(
                "Harness Limits",
                PaletteEntryKind::HarnessLimits,
                [
                    "Codex Harness Limits",
                    "Muse Harness Limits",
                    "Antigravity Harness Limits",
                    "OpenCode Harness Limits",
                    "Claude Code Harness Limits",
                    "Copilot Harness Limits",
                ],
            ),
            PaletteEntry::new("Split pane right", PaletteEntryKind::SplitRight),
            PaletteEntry::new("Split pane down", PaletteEntryKind::SplitDown),
            PaletteEntry::new(
                "Focus pane left",
                PaletteEntryKind::FocusPane(PaneFocusDirection::Left),
            ),
            PaletteEntry::new(
                "Focus pane right",
                PaletteEntryKind::FocusPane(PaneFocusDirection::Right),
            ),
            PaletteEntry::new(
                "Focus pane up",
                PaletteEntryKind::FocusPane(PaneFocusDirection::Up),
            ),
            PaletteEntry::new(
                "Focus pane down",
                PaletteEntryKind::FocusPane(PaneFocusDirection::Down),
            ),
            PaletteEntry::new("Close pane", PaletteEntryKind::ClosePane),
        ];
        entries.extend(ThemeId::ALL.into_iter().map(|theme| {
            let label = if theme == self.committed_theme_id {
                format!("Theme: {} (active)", theme.display_label())
            } else {
                format!("Theme: {}", theme.display_label())
            };
            PaletteEntry::with_search_terms(
                label,
                PaletteEntryKind::Theme(theme),
                [theme.id(), theme.display_label(), "theme", "color"],
            )
        }));
        entries.extend(
            git_panel_rows(&self.git_status)
                .into_iter()
                .filter_map(|row| {
                    let entry = row.entry()?.clone();
                    Some(PaletteEntry::new(
                        format!("Git change: {}", entry.display_path()),
                        PaletteEntryKind::GitChange(entry),
                    ))
                }),
        );
        entries
    }

    fn query_only_palette_entries(&self) -> Vec<PaletteEntry> {
        let mut entries = Vec::new();
        entries.extend(
            self.explorer
                .rows
                .iter()
                .filter(|row| !row.is_dir)
                .map(|row| {
                    PaletteEntry::new(
                        format!("File: {}", relative_path_label(&self.base_dir, &row.path)),
                        PaletteEntryKind::File(row.path.clone()),
                    )
                }),
        );
        entries.extend(self.active_task_palette_entries());
        entries.extend(self.recent_task_palette_entries());
        entries.extend(self.recent_tasks.iter().flat_map(|run| {
            waiting_plan_approval_entries(self, run, !self.active_tasks.is_empty())
        }));
        entries.extend(self.pending_codex_session_question_palette_entries());
        entries
    }

    fn active_task_palette_entries(&self) -> Vec<PaletteEntry> {
        self.active_tasks
            .iter()
            .map(|(task_key, active)| {
                let run = active.task_id.and_then(|task_id| self.recent_task(task_id));
                let labels = run
                    .map(|run| labels_match_text(&run.metadata.labels))
                    .unwrap_or_default();
                let display_name = run
                    .map(|run| self.projected_task_display_name(run))
                    .unwrap_or_else(|| active_task_display_name(active, None));
                let full_title = run
                    .map(|run| self.projected_task_full_title(run))
                    .unwrap_or_else(|| active_task_full_title(active, None));
                let label = match active.task_id {
                    Some(task_id) => {
                        if labels.is_empty() {
                            format!("Active task: {display_name}  {task_id}")
                        } else {
                            format!("Active task: {display_name}  {task_id}  {labels}")
                        }
                    }
                    None => {
                        format!("Active task: {display_name}  local #{task_key}")
                    }
                };
                PaletteEntry::with_search_terms(
                    label,
                    PaletteEntryKind::ActiveTask(*task_key),
                    [full_title, labels],
                )
            })
            .collect()
    }

    fn recent_task_palette_entries(&self) -> Vec<PaletteEntry> {
        self.recent_tasks
            .iter()
            .map(|run| {
                let labels = labels_match_text(&run.metadata.labels);
                let display_name = self.projected_task_display_name(run);
                let label = if labels.is_empty() {
                    format!("Task: {}  {}", display_name, run.metadata.id)
                } else {
                    format!("Task: {}  {}  {}", display_name, run.metadata.id, labels)
                };
                PaletteEntry::with_search_terms(
                    label,
                    PaletteEntryKind::RecentTask(run.metadata.id),
                    [self.projected_task_full_title(run), labels],
                )
            })
            .collect()
    }

    pub(in crate::tui) fn execute_palette_entry(
        &mut self,
        entry: PaletteEntry,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        match entry.kind {
            PaletteEntryKind::Handoff => self.offer_handoff(app_tx),
            PaletteEntryKind::ChatTree => self.open_tree(app_tx),
            PaletteEntryKind::RefreshProviders => {
                self.invalidate_opencode_limits();
                if self.ensure_workspace_owner("refresh providers")
                    && tokio::runtime::Handle::try_current().is_ok()
                {
                    self.start_model_catalog_refresh(app_tx);
                    self.refresh_provider_account(app_tx, &CancellationToken::new());
                    self.start_full_doctor(app_tx);
                }
            }
            PaletteEntryKind::SyncTrackers => {
                let _started = self.start_github_sync(app_tx);
            }
            PaletteEntryKind::HarnessLimits => {
                let anchor = self
                    .layout
                    .footer_field_hits
                    .iter()
                    .find(|hit| hit.field == FooterField::HarnessLimits)
                    .map(|hit| hit.area)
                    .unwrap_or_default();
                self.open_limits_view(anchor, LimitsView::Overview);
            }
            PaletteEntryKind::Core(view) => self.open_core_tab(view),
            PaletteEntryKind::File(path) => self.open_file_tab(path),
            PaletteEntryKind::GitChange(entry) => self.open_git_diff_tab(entry),
            PaletteEntryKind::RecentTask(task_id) => self.open_task_tab(task_id),
            PaletteEntryKind::ActiveTask(task_key) => {
                self.selected_task_card = Some(TaskCardSelection::Active(task_key));
                self.open_active_task_tab();
            }
            PaletteEntryKind::PlanApproval { key } => {
                let Some(task_id) = key.workflow_task_id() else {
                    self.command_palette = None;
                    return;
                };
                self.clear_dialog_button_focus_target(&DialogButtonFocusTarget::UserQuestion(
                    key.clone(),
                ));
                self.dismissed_user_questions.remove(&key);
                self.selected_task_card = Some(TaskCardSelection::Recent(task_id));
                self.plan_approval_feedback = None;
            }
            PaletteEntryKind::CodexQuestion { key, tab_id } => {
                self.clear_dialog_button_focus_target(&DialogButtonFocusTarget::UserQuestion(
                    key.clone(),
                ));
                self.dismissed_user_questions.remove(&key);
                self.modal_dialog_reveal_override = true;
                self.activate_tab_by_id(tab_id);
            }
            PaletteEntryKind::ReviewPlan => {
                self.composer.slash_completion = None;
                self.composer.file_completion = None;
                self.open_plan();
            }
            PaletteEntryKind::AgentProgress => {
                self.progress_dialog = self
                    .active_tab_id()
                    .filter(|&id| {
                        self.agent_progress_progress(id)
                            .is_some_and(|progress| progress.has_dialog_content())
                    })
                    .map(|id| (id, ProgressViewState::default()));
            }
            PaletteEntryKind::SplitRight => self.split_active_pane_right(),
            PaletteEntryKind::SplitDown => self.split_active_pane_down(),
            PaletteEntryKind::FocusPane(direction) => self.focus_neighbor_pane(direction),
            PaletteEntryKind::ClosePane => self.close_active_pane(),
            PaletteEntryKind::Theme(theme) => self.set_theme(theme),
        }
        self.command_palette = None;
    }

    pub(in crate::tui) fn handle_command_palette_key(
        &mut self,
        key: KeyEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        let Some(mut palette) = self.command_palette.take() else {
            return;
        };
        match key.code {
            KeyCode::Esc => {
                if self.tabs.is_empty() {
                    self.open_core_tab(MainView::Dashboard);
                }
                return;
            }
            KeyCode::Enter => {
                let entries = self.palette_entries(&palette.query);
                if let Some(entry) = entries
                    .get(palette.selected.min(entries.len().saturating_sub(1)))
                    .cloned()
                {
                    self.execute_palette_entry(entry, app_tx);
                    return;
                }
            }
            KeyCode::Down => {
                let len = self.palette_entries(&palette.query).len();
                palette.selected = next_index(palette.selected, len);
            }
            KeyCode::Up => {
                let len = self.palette_entries(&palette.query).len();
                palette.selected = previous_index(palette.selected, len);
            }
            KeyCode::Backspace => {
                palette.query.pop();
                palette.selected = 0;
            }
            KeyCode::Char(ch)
                if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT =>
            {
                palette.query.push(ch);
                palette.selected = 0;
            }
            _ => {}
        }
        self.command_palette = Some(palette);
    }

    pub(in crate::tui) fn handle_command_palette_paste(&mut self, text: &str) {
        let Some(mut palette) = self.command_palette.take() else {
            return;
        };
        palette.query.push_str(&normalize_single_line_paste(text));
        palette.selected = 0;
        self.command_palette = Some(palette);
    }

    fn pending_codex_session_question_palette_entries(&self) -> Vec<PaletteEntry> {
        self.tabs
            .iter()
            .filter_map(|tab| {
                let MainTabKind::CodexSession(session) = &tab.kind else {
                    return None;
                };
                let turn_generation = session.active_turn_generation?;
                let question = session.pending_question.as_ref()?;
                Some(PaletteEntry::with_search_terms(
                    format!("{} question: {}", session.harness.label(), tab.title()),
                    PaletteEntryKind::CodexQuestion {
                        key: UserQuestionKey::codex_session(tab.id, turn_generation),
                        tab_id: tab.id,
                    },
                    [question.question.as_str()],
                ))
            })
            .collect()
    }
}

fn waiting_plan_approval_entries(
    app: &TuiApp,
    run: &RecentTask,
    has_active_tasks: bool,
) -> Vec<PaletteEntry> {
    run.metadata
        .steps
        .iter()
        .filter(|step| step.status == crate::artifacts::StepStatus::WaitingForUser)
        .filter_map(|step| {
            let dialog = app
                .dashboard_task_projections
                .get(&run.metadata.id)?
                .questions
                .get(&step.id)?;
            if dialog.question_path != step.pending_question {
                return None;
            }
            let presentation = dialog.presentation.clone();
            let label = match &presentation {
                UserQuestionPresentation::Checkpoint { .. } => "Checkpoint",
                UserQuestionPresentation::PlanApproval { .. } if has_active_tasks => "Plan",
                UserQuestionPresentation::PlanApproval { .. } => "Plan checkpoint",
                UserQuestionPresentation::ReviewApproval { .. } => "Review checkpoint",
                UserQuestionPresentation::Failure { .. } => "Step failure",
                UserQuestionPresentation::ConflictScopeApproval { .. } => "Review Extra Changes",
                UserQuestionPresentation::GitConflictResolution { .. } => "Conflict resolution",
                UserQuestionPresentation::Question => return None,
            };
            let task_labels = labels_match_text(&run.metadata.labels);
            Some(PaletteEntry::with_search_terms(
                format!(
                    "{label}: {}  {}",
                    app.projected_task_display_name(run),
                    run.metadata.id
                ),
                PaletteEntryKind::PlanApproval {
                    key: UserQuestionKey::new(run.metadata.id, step, &presentation),
                },
                [app.projected_task_full_title(run), task_labels],
            ))
        })
        .collect()
}

fn normalize_palette_query(query: &str) -> String {
    normalize_palette_search_text(query.trim())
}

fn normalize_palette_search_text(text: &str) -> String {
    text.to_lowercase()
}
