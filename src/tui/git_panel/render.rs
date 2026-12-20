use super::*;

impl TuiApp {
    pub(in crate::tui) fn render_git_panel(&mut self, frame: &mut Frame<'_>, area: Rect) {
        self.layout.git_row_hits.clear();
        self.layout.git_history_row_hits.clear();
        self.layout.git_history_splitter_y = None;
        self.layout.git_action_hits.clear();

        let (status_area, _splitter_area, history_area) =
            git_panel_split_areas(area, self.git_history_height_percent);
        if history_area.height == 0 {
            self.git_panel_focus = GitPanelFocus::Status;
        }
        self.render_git_status_panel(frame, status_area, history_area.height > 0);
        if history_area.height > 0 {
            self.layout.git_history_splitter_y = Some(history_area.y);
        }
        self.render_git_history_panel(frame, history_area);
    }

    fn render_git_status_panel(&mut self, frame: &mut Frame<'_>, area: Rect, has_history: bool) {
        use GitPanelAction::*;
        let palette = self.palette;
        let failed = self.git_view.stale || self.git_status.error.is_some();
        let title = if self.git_view.stale {
            "Refresh failed"
        } else {
            "Git status"
        };
        let focused =
            self.focus_pane == FocusPane::Side && self.git_panel_focus == GitPanelFocus::Status;
        let mut block = focused_panel_block(title, focused, palette);
        if focused && has_history {
            block = block.title_bottom("Tab History");
        }
        let mut body = block.inner(area);
        frame.render_widget(block, area);
        if body.is_empty() {
            return;
        }
        let rows = self.git_rows();
        let selected = if self.git_view.loaded {
            self.git_selected_line.min(rows.len().saturating_sub(1))
        } else {
            0
        };
        let width = usize::from(body.width);
        if body.height >= 3 {
            let count = self.git_status.groups.changed_count();
            let branch = self.git_status.branch.as_deref().unwrap_or("-");
            let paths = if count == 1 {
                "1 path".to_owned()
            } else {
                format!("{count} paths")
            };
            let (label, action) = if failed {
                ("r Retry", Retry)
            } else {
                ("Commit", CommitMenu)
            };
            if self.git_view.loaded || failed {
                let suffix = if !self.git_view.loaded {
                    String::new()
                } else if width >= paths.len() + label.len() + 6 {
                    format!(" {paths} ")
                } else {
                    format!(" {count} ")
                };
                let space = width.saturating_sub(label.len() + suffix.len());
                let prefix = pad_display_width(&truncate_display_width(branch, space), space);
                let mut line = Line::from(vec![
                    Span::styled(prefix, palette.text_style()),
                    Span::styled(suffix, palette.muted_style()),
                ]);
                self.git_button(&mut line, body, action, label);
                frame.render_widget(line, body);
            }
            body.y += 1;
            body.height -= 1;
        } else if failed {
            let mut line = Line::default();
            let retry = Rect::new(body.right().saturating_sub(1), area.y, 1, 1);
            self.git_button(&mut line, retry, Retry, "r");
            frame.render_widget(line, retry);
        }
        if body.height >= 2 {
            body.height -= 1;
            let bar = Rect::new(body.x, body.bottom(), body.width, 1);
            if let Some(row) = rows.get(selected) {
                let mut line = Line::default();
                let controls = self.git_primary_controls(row);
                let full_width = controls
                    .iter()
                    .map(|(_, label, _)| label.len())
                    .sum::<usize>();
                let gaps = controls.len().saturating_sub(1);
                let compact = full_width + gaps > width;
                let gap = if compact {
                    1
                } else {
                    ((width - full_width) / gaps.max(1)).clamp(1, 3)
                };
                for (action, label, short) in controls {
                    if !line.spans.is_empty() {
                        line.spans.push(Span::raw(" ".repeat(gap)));
                    }
                    let label = match (compact, action) {
                        (false, _) => label,
                        (true, Fold) if width >= 29 => label.trim_start_matches("Enter "),
                        (true, StageToggle) if width >= 24 => label,
                        (true, More) if width >= 26 => label,
                        _ => short,
                    };
                    self.git_button(&mut line, bar, action, label);
                }
                frame.render_widget(line, bar);
            }
        }

        let visible = body.height as usize;
        self.git_view.scroll =
            clamp_selection_scroll(selected, self.git_view.scroll, visible, rows.len());
        for (offset, (index, row)) in rows
            .iter()
            .enumerate()
            .skip(self.git_view.scroll)
            .take(visible)
            .enumerate()
        {
            let y = body.y + offset as u16;
            self.layout.git_row_hits.push(RowHit { index, y });
            if row.header_group().is_some() {
                self.layout.git_action_hits.push(GitActionHit {
                    row_index: index,
                    action: Fold,
                    x_start: body.x,
                    x_end: body.x,
                    y,
                });
            }
            let is_selected = index == selected && self.git_view.loaded;
            let line = self.git_status_line(row, width, is_selected && focused);
            let rect = Rect::new(body.x, y, body.width, 1);
            frame.render_widget(line, rect);
            if is_selected && focused {
                frame
                    .buffer_mut()
                    .set_style(rect, palette.selection_style());
            } else if is_selected {
                self.mark_git_selection(frame, area.x, y);
            }
        }
    }

    fn git_button(
        &mut self,
        line: &mut Line<'static>,
        area: Rect,
        action: GitPanelAction,
        label: &'static str,
    ) {
        let start = area.x.saturating_add(line.width() as u16);
        if start >= area.right() {
            return;
        }
        line.spans.push(Span::styled(
            label,
            Style::default()
                .fg(self.palette.accent)
                .add_modifier(Modifier::BOLD),
        ));
        self.layout.git_action_hits.push(GitActionHit {
            row_index: self.git_selected_line,
            action,
            x_start: start,
            x_end: (start.saturating_add(label.len() as u16)).min(area.right()) - 1,
            y: area.y,
        });
    }

    fn git_primary_controls(
        &self,
        row: &GitPanelRow,
    ) -> Vec<(GitPanelAction, &'static str, &'static str)> {
        use GitPanelAction::*;
        let mut controls = Vec::new();
        let group = row.header_group();
        if let Some(key) = group {
            controls.push(if self.git_view.collapsed.contains(&key) {
                (Fold, "Enter Expand", "Open")
            } else {
                (Fold, "Enter Collapse", "Fold")
            });
        } else if let Some(entry) = row.entry()
            && entry.status != GitFileStatus::Conflict
        {
            controls.push((Diff, "Enter Diff", "Diff"));
        }
        if self.git_mutations_allowed() {
            if row.actions().contains(&StageToggle) {
                controls.push(
                    match (row.status() == Some(GitFileStatus::Staged), group.is_some()) {
                        (true, true) => (StageToggle, "s Unstage all", "Unstage all"),
                        (false, true) => (StageToggle, "s Stage all", "Stage all"),
                        (true, false) => (StageToggle, "s Unstage", "Unstage"),
                        _ => (StageToggle, "s Stage", "Stage"),
                    },
                );
            } else if row.stash_entry().is_some() {
                controls.push((ApplyStash, "a Apply", "Apply"));
            }
        }
        controls.push((More, ". More", "."));
        controls
    }

    fn git_status_line(&self, row: &GitPanelRow, width: usize, selected: bool) -> Line<'static> {
        let p = self.palette;
        let ascii = self.icon_mode == IconMode::Ascii;
        if let Some(group) = row.header_group() {
            let count = match &row.kind {
                GitPanelRowKind::ChangedGroupHeader { entries, .. } => entries.len(),
                _ => self.git_status.stashes.len(),
            };
            let arrow = match (ascii, self.git_view.collapsed.contains(&group)) {
                (true, true) => ">",
                (true, false) => "v",
                (false, true) => "▸",
                (false, false) => "▾",
            };
            let style = match group {
                GitGroup::Files(status) => status.style(p),
                GitGroup::Stashes => Style::default().fg(p.accent),
            }
            .add_modifier(Modifier::BOLD);
            return Line::styled(format!("{arrow} {} ({count})", row.text()), style);
        }
        let cursor = if !selected {
            "  "
        } else if ascii {
            "> "
        } else {
            "› "
        };
        if let Some(entry) = row.entry() {
            let (kind, partial) = self.git_status.groups.change(entry);
            let color = match kind {
                'D' | '!' => p.error,
                'A' => p.success,
                'R' | 'C' => p.renamed,
                '?' => p.accent,
                _ => p.warning,
            };
            let mark = if partial { '*' } else { ' ' };
            let (name, parent) = self.git_file_label(entry, width.saturating_sub(5));
            return Line::from(vec![
                Span::styled(cursor, p.text_style()),
                Span::styled(
                    format!("{kind}{mark} "),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                ),
                Span::styled(name, p.text_style()),
                Span::styled(parent, p.muted_style()),
            ]);
        }
        if let Some(stash) = row.stash_entry() {
            return Line::styled(
                truncate_display_width(
                    &format!(
                        "{cursor}{} {}",
                        stash.reference,
                        git_path_label(&stash.subject)
                    ),
                    width,
                ),
                p.text_style(),
            );
        }
        Line::styled(row.text(), p.muted_style())
    }

    fn git_file_label(&self, entry: &GitChangeEntry, width: usize) -> (String, String) {
        let (parent, name) = split_path(&entry.path);
        let filename = git_path_label(name);
        if parent.is_empty() {
            return (truncate_display_width(&filename, width), String::new());
        }
        let required = self
            .git_status
            .groups
            .parent_depths
            .get(&entry.path)
            .copied()
            .unwrap_or(0);
        let components = parent.rsplit('/').take(required.max(1)).collect::<Vec<_>>();
        let suffix = git_path_label(&components.into_iter().rev().collect::<Vec<_>>().join("/"));
        let full = git_path_label(parent);
        let reserve = if required > 0 {
            let preferred = width
                .saturating_sub(display_width(&filename))
                .saturating_sub(1);
            display_width(&suffix).min(preferred.max(3).min(width / 2)) + 1
        } else {
            0
        };
        let name = truncate_display_width(&filename, width.saturating_sub(reserve));
        let space = width.saturating_sub(display_width(&name));
        if space < 3 {
            return (name, String::new());
        }
        let dir = if display_width(&full) < space {
            full
        } else {
            truncate_display_width(&suffix, space - 1)
        };
        (
            name,
            format!(
                "{}{dir}",
                " ".repeat(space.saturating_sub(display_width(&dir)))
            ),
        )
    }

    pub(super) fn mark_git_selection(&self, frame: &mut Frame<'_>, x: u16, y: u16) {
        let marker = if self.icon_mode == IconMode::Ascii {
            ">"
        } else {
            "▏"
        };
        frame.buffer_mut()[(x, y)]
            .set_symbol(marker)
            .set_style(self.palette.muted_style());
    }
}

pub(in crate::tui) fn git_panel_split_areas(
    area: Rect,
    history_height_percent: u16,
) -> (Rect, Rect, Rect) {
    if area.height < 7 {
        return (
            area,
            Rect {
                x: area.x,
                y: area.y.saturating_add(area.height),
                width: area.width,
                height: 0,
            },
            Rect {
                x: area.x,
                y: area.y.saturating_add(area.height),
                width: area.width,
                height: 0,
            },
        );
    }
    let percent = sanitize_git_history_height_percent(Some(history_height_percent));
    let available = area.height.saturating_sub(1);
    let mut history_height = available.saturating_mul(percent) / 100;
    history_height = history_height.clamp(3, available.saturating_sub(3));
    let status_height = available.saturating_sub(history_height);
    let status_area = Rect {
        x: area.x,
        y: area.y,
        width: area.width,
        height: status_height,
    };
    let splitter_area = Rect {
        x: area.x,
        y: area.y.saturating_add(status_height),
        width: area.width,
        height: 0,
    };
    let history_area = Rect {
        x: area.x,
        y: splitter_area.y,
        width: area.width,
        height: history_height.saturating_add(1),
    };
    (status_area, splitter_area, history_area)
}

pub(in crate::tui) fn clamp_selection_scroll(
    selected: usize,
    scroll: usize,
    visible_rows: usize,
    row_count: usize,
) -> usize {
    if row_count == 0 || visible_rows == 0 {
        return 0;
    }
    let max_scroll = row_count.saturating_sub(visible_rows);
    if selected < scroll {
        selected.min(max_scroll)
    } else if selected >= scroll.saturating_add(visible_rows) {
        selected
            .saturating_sub(visible_rows.saturating_sub(1))
            .min(max_scroll)
    } else {
        scroll.min(max_scroll)
    }
}

fn split_path(path: &str) -> (&str, &str) {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rsplit_once('/') {
        Some((parent, _)) => (parent, &path[parent.len() + 1..]),
        None => ("", path),
    }
}

pub(in crate::tui) fn git_status_style(
    status: Option<GitFileStatus>,
    palette: ThemePalette,
) -> Style {
    match status {
        Some(status) => status.style(palette),
        None => palette.text_style(),
    }
}
