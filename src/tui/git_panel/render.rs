use super::*;
use unicode_width::UnicodeWidthStr;

impl TuiApp {
    pub(in crate::tui) fn render_git_panel(&mut self, frame: &mut Frame<'_>, area: Rect) {
        self.layout.git_row_hits.clear();
        self.layout.git_history_row_hits.clear();
        self.layout.git_history_splitter_y = None;
        self.layout.git_action_hits.clear();

        let (status_area, _splitter_area, history_area) =
            git_panel_split_areas(area, self.git_history_height_percent);
        self.render_git_status_panel(frame, status_area);
        if history_area.height > 0 {
            self.layout.git_history_splitter_y = Some(history_area.y);
        }
        self.render_git_history_panel(frame, history_area);
    }

    fn render_git_status_panel(&mut self, frame: &mut Frame<'_>, area: Rect) {
        let lines = git_panel_rows(&self.git_status);
        let visible_rows = area.height.saturating_sub(2) as usize;
        let content_x = area.x.saturating_add(1);
        let content_width = area.width.saturating_sub(2);
        for (index, line) in lines.iter().enumerate().take(visible_rows) {
            let y = area.y.saturating_add(1 + index as u16);
            self.layout.git_row_hits.push(RowHit { index, y });
            push_git_action_hits(
                &mut self.layout.git_action_hits,
                index,
                y,
                content_x,
                content_width,
                line,
                self.icon_mode,
            );
        }
        let items = lines
            .iter()
            .map(|line| {
                ListItem::new(Line::from(git_panel_row_display(
                    line,
                    self.icon_mode,
                    content_width,
                )))
                .style(git_status_style(line.status(), self.palette))
            })
            .collect::<Vec<_>>();
        let mut state = ListState::default();
        if !items.is_empty() {
            state.select(Some(self.git_selected_line.min(items.len() - 1)));
        }
        let list = List::new(items)
            .block(focused_panel_block(
                "Git status",
                self.focus_pane == FocusPane::Side && self.git_panel_focus == GitPanelFocus::Status,
                self.palette,
            ))
            .highlight_style(self.palette.selection_style());
        frame.render_stateful_widget(list, area, &mut state);
    }

    fn render_git_history_panel(&mut self, frame: &mut Frame<'_>, area: Rect) {
        let lines = git_history_rows(
            &self.git_history,
            self.git_history_expanded_commit.as_deref(),
            &self.git_history_file_cache,
            self.icon_mode,
        );
        let visible_rows = area.height.saturating_sub(2) as usize;
        self.git_history_scroll = clamp_selection_scroll(
            self.git_history_selected_line
                .min(lines.len().saturating_sub(1)),
            self.git_history_scroll,
            visible_rows,
            lines.len(),
        );
        for (screen_index, index) in (self.git_history_scroll..lines.len())
            .take(visible_rows)
            .enumerate()
        {
            let y = area.y.saturating_add(1 + screen_index as u16);
            self.layout.git_history_row_hits.push(RowHit { index, y });
        }
        let items = lines
            .iter()
            .map(|line| {
                ListItem::new(Line::from(git_history_row_display(line, area.width)))
                    .style(git_history_style(line, self.palette))
            })
            .collect::<Vec<_>>();
        let mut state = ListState::default();
        if !items.is_empty() {
            state.select(Some(self.git_history_selected_line.min(items.len() - 1)));
        }
        let list = List::new(items)
            .block(focused_panel_block(
                "History",
                self.focus_pane == FocusPane::Side
                    && self.git_panel_focus == GitPanelFocus::History,
                self.palette,
            ))
            .highlight_style(self.palette.selection_style());
        frame.render_stateful_widget(list, area, &mut state);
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

fn git_history_row_display(row: &GitHistoryLine, width: u16) -> String {
    truncate_display_width(&row.text, width.saturating_sub(2) as usize)
}

pub(in crate::tui) fn git_history_style(row: &GitHistoryLine, palette: ThemePalette) -> Style {
    match &row.kind {
        GitHistoryRowKind::Commit(_) if row.shared_with_remote => palette.text_style(),
        GitHistoryRowKind::Commit(_) => {
            let colors = [
                palette.success,
                palette.warning,
                palette.accent,
                palette.renamed,
                palette.text,
            ];
            let lane = row.lane.unwrap_or(0);
            Style::default().fg(colors[lane % colors.len()])
        }
        GitHistoryRowKind::File(file) => file.status.style(palette),
        GitHistoryRowKind::Message => palette.muted_style(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct GitPanelRenderedRow {
    pub(in crate::tui) display: String,
    pub(in crate::tui) action_hits: Vec<GitPanelRenderedActionHit>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct GitPanelRenderedActionHit {
    pub(in crate::tui) action: GitPanelAction,
    pub(in crate::tui) x_start: u16,
    pub(in crate::tui) x_end: u16,
}

const GIT_ACTION_GUTTER_WIDTH: usize = 1;

pub(in crate::tui) fn git_panel_row_display(
    row: &GitPanelRow,
    icon_mode: IconMode,
    width: u16,
) -> String {
    git_panel_row_render(row, icon_mode, width).display
}

pub(in crate::tui) fn git_panel_row_render(
    row: &GitPanelRow,
    icon_mode: IconMode,
    width: u16,
) -> GitPanelRenderedRow {
    let width = width as usize;
    if width == 0 {
        return GitPanelRenderedRow {
            display: String::new(),
            action_hits: Vec::new(),
        };
    }
    let actions = row.actions();
    if actions.is_empty() {
        return GitPanelRenderedRow {
            display: truncate_display_width(&row.text(), width),
            action_hits: Vec::new(),
        };
    }

    let action_area_width = width.saturating_sub(GIT_ACTION_GUTTER_WIDTH);
    if action_area_width == 0 {
        return GitPanelRenderedRow {
            display: " ".repeat(width),
            action_hits: Vec::new(),
        };
    }

    let action_parts = actions
        .iter()
        .map(|action| {
            let icon = git_panel_row_action_icon(row, *action, icon_mode);
            (*action, icon, UnicodeWidthStr::width(icon).max(1))
        })
        .collect::<Vec<_>>();
    let action_width = action_parts
        .iter()
        .enumerate()
        .map(|(index, (_, _, icon_width))| icon_width + usize::from(index > 0))
        .sum::<usize>();

    if action_width <= action_area_width {
        let text_width = action_area_width
            .saturating_sub(action_width)
            .saturating_sub(1);
        let display_text = truncate_display_width(&row.text(), text_width);
        let display_text_width = UnicodeWidthStr::width(display_text.as_str());
        let action_start = action_area_width.saturating_sub(action_width);
        let mut display = display_text;
        display.push_str(&" ".repeat(action_start.saturating_sub(display_text_width)));
        let (icons, action_hits) = render_action_parts(&action_parts, action_start);
        display.push_str(&icons);
        display = pad_display_width(&display, width);
        return GitPanelRenderedRow {
            display,
            action_hits,
        };
    }

    let mut used = 0usize;
    let mut visible = Vec::new();
    for part in action_parts.iter().rev() {
        let required = part.2 + usize::from(!visible.is_empty());
        if required <= action_area_width.saturating_sub(used) {
            visible.push(*part);
            used += required;
        }
    }
    visible.reverse();
    let action_start = action_area_width.saturating_sub(used);
    let (icons, action_hits) = render_action_parts(&visible, action_start);
    let mut display = " ".repeat(action_start);
    display.push_str(&icons);
    display = pad_display_width(&display, width);
    GitPanelRenderedRow {
        display,
        action_hits,
    }
}

fn push_git_action_hits(
    hits: &mut Vec<GitActionHit>,
    row_index: usize,
    y: u16,
    content_x: u16,
    content_width: u16,
    row: &GitPanelRow,
    icon_mode: IconMode,
) {
    let rendered = git_panel_row_render(row, icon_mode, content_width);
    for hit in rendered.action_hits {
        hits.push(GitActionHit {
            row_index,
            action: hit.action,
            x_start: content_x.saturating_add(hit.x_start),
            x_end: content_x.saturating_add(hit.x_end),
            y,
        });
    }
}

fn render_action_parts(
    parts: &[(GitPanelAction, &'static str, usize)],
    start: usize,
) -> (String, Vec<GitPanelRenderedActionHit>) {
    let mut icons = String::new();
    let mut hits = Vec::new();
    let mut x = start;
    for (index, (action, icon, icon_width)) in parts.iter().enumerate() {
        if index > 0 {
            icons.push(' ');
            x += 1;
        }
        icons.push_str(icon);
        hits.push(GitPanelRenderedActionHit {
            action: *action,
            x_start: x as u16,
            x_end: x.saturating_add(*icon_width).saturating_sub(1) as u16,
        });
        x += icon_width;
    }
    (icons, hits)
}

fn git_panel_row_action_icon(
    row: &GitPanelRow,
    action: GitPanelAction,
    mode: IconMode,
) -> &'static str {
    if action == GitPanelAction::StageToggle && row.status() == Some(GitFileStatus::Staged) {
        return git_panel_unstage_icon(mode);
    }
    git_panel_action_icon(action, mode)
}

fn git_panel_unstage_icon(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Ascii => "u",
        IconMode::Unicode => "-",
        IconMode::Nerd => "",
    }
}

pub(in crate::tui) fn git_panel_action_icon(
    action: GitPanelAction,
    mode: IconMode,
) -> &'static str {
    match mode {
        IconMode::Ascii => match action {
            GitPanelAction::StageToggle => "s",
            GitPanelAction::Revert => "x",
            GitPanelAction::DeleteUntracked => "d",
            GitPanelAction::Stash => "z",
            GitPanelAction::ApplyStash => "a",
            GitPanelAction::DropStash => "-",
            GitPanelAction::GenerateCommit => "m",
            GitPanelAction::AmendNoEdit => "e",
        },
        IconMode::Unicode => match action {
            GitPanelAction::StageToggle => "+",
            GitPanelAction::Revert => "↶",
            GitPanelAction::DeleteUntracked => "⌫",
            GitPanelAction::Stash => "≡",
            GitPanelAction::ApplyStash => "↧",
            GitPanelAction::DropStash => "×",
            GitPanelAction::GenerateCommit => "✎",
            GitPanelAction::AmendNoEdit => "✓",
        },
        IconMode::Nerd => match action {
            GitPanelAction::StageToggle => "",
            GitPanelAction::Revert => "",
            GitPanelAction::DeleteUntracked => "",
            GitPanelAction::Stash => "󰆓",
            GitPanelAction::ApplyStash => "󰁃",
            GitPanelAction::DropStash => "",
            GitPanelAction::GenerateCommit => "󰜘",
            GitPanelAction::AmendNoEdit => "✓",
        },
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
