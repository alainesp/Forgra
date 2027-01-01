//! Target-selection modal picker for `/preview-ui-changes`, sharing branch
//! and commit Git loading with `src/tui/review.rs`.
use super::super::*;
use crate::ui_preview_store::UiPreviewSourceSpec;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum UiPreviewPickerTarget {
    Current,
    Base(String),
    Commit(String),
    Custom,
}

#[derive(Clone, Debug)]
pub(in crate::tui) struct UiPreviewPickerRow {
    pub(super) label: String,
    pub(super) target: UiPreviewPickerTarget,
    pub(super) preferred: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UiPreviewPickerPage {
    Main,
    Branch,
    Commit,
}

pub(in crate::tui) struct UiPreviewPicker {
    repo_dir: Utf8PathBuf,
    request: Uuid,
    page: UiPreviewPickerPage,
    rows: Vec<UiPreviewPickerRow>,
    query: String,
    selected: usize,
    notice: Option<String>,
    hits: Vec<(Rect, usize)>,
}

fn load_branch_rows(dir: &Utf8Path) -> Result<Vec<UiPreviewPickerRow>> {
    Ok(super::super::review::load_git_branch_rows(dir)?
        .into_iter()
        .map(|(label, name, preferred)| UiPreviewPickerRow {
            label,
            target: UiPreviewPickerTarget::Base(name),
            preferred,
        })
        .collect())
}

fn load_commit_rows(dir: &Utf8Path) -> Result<Vec<UiPreviewPickerRow>> {
    Ok(super::super::review::load_git_commit_rows(dir)?
        .into_iter()
        .map(|(label, id)| UiPreviewPickerRow {
            label,
            target: UiPreviewPickerTarget::Commit(id),
            preferred: false,
        })
        .collect())
}

impl UiPreviewPicker {
    fn main(repo_dir: Utf8PathBuf) -> Self {
        Self {
            repo_dir,
            request: Uuid::new_v4(),
            page: UiPreviewPickerPage::Main,
            rows: vec![
                UiPreviewPickerRow {
                    label: "Preview current changes".into(),
                    target: UiPreviewPickerTarget::Current,
                    preferred: false,
                },
                UiPreviewPickerRow {
                    label: "Preview against a base branch".into(),
                    target: UiPreviewPickerTarget::Base(String::new()),
                    preferred: false,
                },
                UiPreviewPickerRow {
                    label: "Preview a specific commit".into(),
                    target: UiPreviewPickerTarget::Commit(String::new()),
                    preferred: false,
                },
                UiPreviewPickerRow {
                    label: "Custom preview instructions".into(),
                    target: UiPreviewPickerTarget::Custom,
                    preferred: false,
                },
            ],
            query: String::new(),
            selected: 0,
            notice: None,
            hits: vec![],
        }
    }

    fn matches(&self) -> Vec<UiPreviewPickerRow> {
        let q = self.query.trim().to_lowercase();
        let mut rows: Vec<_> = self
            .rows
            .iter()
            .filter(|row| {
                row.label.to_lowercase().contains(&q)
                    || matches!(&row.target, UiPreviewPickerTarget::Commit(id) if id.starts_with(&q))
            })
            .cloned()
            .collect();
        if self.page == UiPreviewPickerPage::Commit && super::super::review::valid_hash(&q) {
            rows.insert(
                0,
                UiPreviewPickerRow {
                    label: format!("Commit {q}"),
                    target: UiPreviewPickerTarget::Commit(q),
                    preferred: false,
                },
            );
        }
        rows
    }

    pub(in crate::tui) fn filter(&mut self, text: &str) {
        if self.page != UiPreviewPickerPage::Main {
            self.query.push_str(text);
            self.selected = 0;
            self.hits.clear();
        }
    }
}

impl TuiApp {
    pub(in crate::tui) fn open_ui_preview_picker(&mut self) {
        let repo_dir = match self.chat_launch_cwd() {
            Ok(dir) => dir,
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
                return;
            }
        };
        self.ui_preview_picker = Some(UiPreviewPicker::main(repo_dir));
        self.composer.slash_completion = None;
        self.focus_pane = FocusPane::Composer;
        self.composer.focus = ComposerFocus::Prompt;
    }

    pub(in crate::tui) fn publish_ui_preview_picker_rows(
        &mut self,
        id: Uuid,
        result: Result<Vec<UiPreviewPickerRow>, String>,
    ) {
        if let Some(picker) = &mut self.ui_preview_picker
            && picker.request == id
        {
            match result {
                Ok(rows) => {
                    picker.rows = rows;
                    picker.notice = None;
                    if picker.query.is_empty() {
                        picker.selected = picker.rows.iter().position(|r| r.preferred).unwrap_or(0);
                    }
                }
                Err(error) => picker.notice = Some(error),
            }
        }
    }

    pub(in crate::tui) fn ui_preview_key(
        &mut self,
        key: KeyEvent,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        let Some(mut picker) = self.ui_preview_picker.take() else {
            return Ok(());
        };
        match key.code {
            KeyCode::Esc if picker.page == UiPreviewPickerPage::Main => {
                self.composer.clear_prompt();
                return Ok(());
            }
            KeyCode::Esc => {
                picker = UiPreviewPicker::main(picker.repo_dir.clone());
            }
            KeyCode::Backspace => {
                picker.query.pop();
                picker.filter("");
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                picker.filter(&c.to_string());
            }
            KeyCode::Up => {
                picker.selected = previous_index(picker.selected, picker.matches().len().max(1));
            }
            KeyCode::Down => {
                picker.selected = (picker.selected + 1) % picker.matches().len().max(1);
            }
            KeyCode::Home => picker.selected = 0,
            KeyCode::End => picker.selected = picker.matches().len().saturating_sub(1),
            KeyCode::Enter => {
                if let Some(row) = picker.matches().get(picker.selected).cloned() {
                    match row.target {
                        UiPreviewPickerTarget::Custom => {
                            self.composer.set_prompt("/preview-ui-changes ".into());
                            self.composer.cursor = self.composer.prompt.len();
                            return Ok(());
                        }
                        UiPreviewPickerTarget::Base(_) | UiPreviewPickerTarget::Commit(_)
                            if picker.page == UiPreviewPickerPage::Main =>
                        {
                            let page = if matches!(row.target, UiPreviewPickerTarget::Base(_)) {
                                UiPreviewPickerPage::Branch
                            } else {
                                UiPreviewPickerPage::Commit
                            };
                            let dir = picker.repo_dir.clone();
                            let tx = tx.clone();
                            let request = Uuid::new_v4();
                            picker.request = request;
                            picker.page = page;
                            picker.rows.clear();
                            picker.hits.clear();
                            picker.selected = 0;
                            picker.notice = Some("Loading...".into());
                            thread::spawn(move || {
                                let rows = (if page == UiPreviewPickerPage::Branch {
                                    load_branch_rows(&dir)
                                } else {
                                    load_commit_rows(&dir)
                                })
                                .map_err(|e| format!("{e:#}"));
                                let _ = tx.send(TuiMessage::UiPreviewPickerRows(request, rows));
                            });
                        }
                        UiPreviewPickerTarget::Current => {
                            self.composer.clear_prompt();
                            let _ = self.launch_ui_preview(
                                UiPreviewSourceSpec::CurrentChanges {
                                    repo_root: picker.repo_dir.clone(),
                                    custom_instructions: None,
                                },
                                None,
                                false,
                                tx,
                            );
                            return Ok(());
                        }
                        UiPreviewPickerTarget::Base(ref_name) => {
                            self.composer.clear_prompt();
                            let source = UiPreviewSourceSpec::BaseBranch {
                                repo_root: picker.repo_dir.clone(),
                                ref_name,
                                merge_base: String::new(),
                            };
                            let _ = self.launch_ui_preview(source, None, false, tx);
                            return Ok(());
                        }
                        UiPreviewPickerTarget::Commit(sha) => {
                            self.composer.clear_prompt();
                            let source = UiPreviewSourceSpec::Commit {
                                repo_root: picker.repo_dir.clone(),
                                sha,
                            };
                            let _ = self.launch_ui_preview(source, None, false, tx);
                            return Ok(());
                        }
                    }
                }
            }
            _ => {}
        }
        self.ui_preview_picker = Some(picker);
        Ok(())
    }

    pub(in crate::tui) fn ui_preview_mouse(
        &mut self,
        mouse: MouseEvent,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        let Some(picker) = &mut self.ui_preview_picker else {
            return Ok(());
        };
        let code = match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let Some((_, index)) = picker
                    .hits
                    .iter()
                    .find(|(rect, _)| rect.contains(Position::new(mouse.column, mouse.row)))
                else {
                    return Ok(());
                };
                picker.selected = *index;
                KeyCode::Enter
            }
            MouseEventKind::ScrollDown => KeyCode::Down,
            MouseEventKind::ScrollUp => KeyCode::Up,
            _ => return Ok(()),
        };
        self.ui_preview_key(KeyEvent::new(code, KeyModifiers::NONE), tx)
    }

    pub(in crate::tui) fn render_ui_preview_picker(&mut self, frame: &mut Frame<'_>, area: Rect) {
        let profile = self.effective_role_profile(HarnessRole::UiPreview);
        let sep = if self.icon_mode == IconMode::Ascii {
            "|"
        } else {
            "·"
        };
        let Some(picker) = &mut self.ui_preview_picker else {
            return;
        };
        picker.hits.clear();
        let heading = format!(
            "{} {sep} {} / {} / {}",
            match picker.page {
                UiPreviewPickerPage::Main => "Preview UI Changes",
                UiPreviewPickerPage::Branch => "Base branch",
                UiPreviewPickerPage::Commit => "Commit",
            },
            profile.harness.display_name(),
            profile.model.as_deref().unwrap_or("Automatic"),
            profile.effort.as_deref().unwrap_or("Automatic"),
        );
        let outer = centered_rect(
            88,
            if picker.page == UiPreviewPickerPage::Main {
                7
            } else {
                15
            },
            area,
        );
        clear_surface(frame, outer, self.palette);
        frame.render_widget(panel_block(heading, self.palette), outer);
        let mut inner = inner_panel_rect(outer);
        if inner.height == 0 {
            return;
        }
        let rows = picker.matches();
        if picker.page != UiPreviewPickerPage::Main {
            let hint = if rows.is_empty() {
                picker
                    .notice
                    .clone()
                    .unwrap_or_else(|| format!("No matches for {}", picker.query))
            } else {
                format!("Filter: {}", picker.query)
            };
            frame.render_widget(
                Paragraph::new(hint).style(Style::default().fg(self.palette.muted)),
                Rect { height: 1, ..inner },
            );
            inner.y += 1;
            inner.height -= 1;
        }
        let cap = usize::from(inner.height);
        let start = (picker.selected + 1).saturating_sub(cap);
        for (i, row) in rows.iter().enumerate().skip(start).take(cap) {
            let rect = Rect {
                y: inner.y + (i - start) as u16,
                height: 1,
                ..inner
            };
            let style = if i == picker.selected {
                Style::default().bg(self.palette.accent).fg(Color::Black)
            } else {
                Style::default().fg(self.palette.text)
            };
            frame.render_widget(
                Paragraph::new(format!(
                    " {}{}",
                    row.label,
                    if row.preferred { " (default)" } else { "" }
                ))
                .style(style),
                rect,
            );
            picker.hits.push((rect, i));
        }
    }
}
