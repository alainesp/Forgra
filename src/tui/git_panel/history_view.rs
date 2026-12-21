use super::*;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

struct HistoryStyle {
    width: usize,
    palette: ThemePalette,
    mode: IconMode,
}

struct ItemLines {
    lines: Vec<Line<'static>>,
    // Subject and file continuations are clickable. Metadata is only scrollable.
    clickable: usize,
}

impl HistoryStyle {
    fn symbol(&self, unicode: &'static str, ascii: &'static str) -> &'static str {
        if self.mode == IconMode::Ascii {
            ascii
        } else {
            unicode
        }
    }

    fn separator(&self) -> &'static str {
        self.symbol(" · ", " | ")
    }

    fn ellipsis(&self) -> &'static str {
        self.symbol("…", "...")
    }

    fn commit(&self, commit: &GitHistoryCommit, expanded: bool) -> ItemLines {
        let palette = self.palette;
        let marker = tree_expansion_marker(true, expanded, self.mode);
        let mut prefix = vec![Span::styled(marker, palette.focus_border_style())];
        match commit.status {
            GitHistoryCommitStatus::LocalOnly => prefix.push(Span::styled(
                self.symbol("↑ ", "^ "),
                Style::default().fg(palette.success),
            )),
            GitHistoryCommitStatus::UpstreamOnly => prefix.push(Span::styled(
                self.symbol("↓ ", "v "),
                Style::default().fg(palette.accent),
            )),
            GitHistoryCommitStatus::Unmarked => {}
        }
        let labels = commit.refs.iter().map(|r| match r.kind {
            GitHistoryRefKind::Tag => format!("tag:{}", r.name),
            _ => r.name.clone(),
        });
        let subject = git_path_label(&commit.subject);
        if expanded {
            let mut lines = self.wrap(prefix, &subject, palette.text_style());
            let clickable = lines.len();
            lines.extend(self.labels(labels));
            return ItemLines { lines, clickable };
        }

        let mut line = Line::from(prefix);
        let available = self.width.saturating_sub(line.width());
        if subject.width() > available {
            let mut remaining = available.saturating_sub(self.ellipsis().width());
            let mut shortened = subject
                .graphemes(true)
                .take_while(|g| {
                    if g.width() > remaining {
                        return false;
                    }
                    remaining -= g.width();
                    true
                })
                .collect::<String>();
            shortened.truncate(shortened.trim_end().len());
            shortened.push_str(self.ellipsis());
            line.push_span(Span::styled(shortened, palette.text_style()));
        } else {
            line.push_span(Span::styled(subject, palette.text_style()));
            for label in labels {
                let suffix = format!("{}{label}", self.separator());
                if line.width() + suffix.width() <= self.width {
                    line.push_span(Span::styled(suffix, palette.muted_style()));
                }
            }
        }
        ItemLines {
            lines: vec![line],
            clickable: 1,
        }
    }

    fn labels(&self, labels: impl IntoIterator<Item = String>) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        let mut current = String::new();
        for label in labels {
            if !current.is_empty() {
                if 2 + current.width() + self.separator().width() + label.width() > self.width {
                    lines.extend(self.metadata(&current));
                    current.clear();
                } else {
                    current.push_str(self.separator());
                }
            }
            current.push_str(&label);
        }
        if !current.is_empty() {
            lines.extend(self.metadata(&current));
        }
        lines
    }

    fn metadata(&self, value: &str) -> Vec<Line<'static>> {
        self.wrap(vec![Span::raw("  ")], value, self.palette.muted_style())
    }

    // Wrap on word boundaries where possible, splitting long tokens only
    // between graphemes. Preserve spaces in paths, even at line breaks.
    fn wrap(
        &self,
        prefix: Vec<Span<'static>>,
        mut value: &str,
        style: Style,
    ) -> Vec<Line<'static>> {
        let mut line = Line::from(prefix);
        let indent = line.width();
        let width = self.width.saturating_sub(indent);
        let mut lines = Vec::new();
        loop {
            let mut used = 0;
            let mut split = value.len();
            let mut space = None;
            for (i, g) in value.grapheme_indices(true) {
                used += g.width();
                if used > width && i > 0 {
                    split = space.unwrap_or(i);
                    break;
                }
                if g == " " || g == "/" {
                    space = Some(i + 1);
                }
            }
            line.push_span(Span::styled(value[..split].to_owned(), style));
            lines.push(line);
            value = &value[split..];
            if value.is_empty() {
                return lines;
            }
            line = Line::from(" ".repeat(indent));
        }
    }

    fn file(&self, file: &GitCommitFile, selected: bool) -> ItemLines {
        let letter = match file.status {
            GitCommitFileStatus::Added => "A",
            GitCommitFileStatus::Modified => "M",
            GitCommitFileStatus::Deleted => "D",
            GitCommitFileStatus::Renamed => "R",
        };
        let prefix = vec![
            Span::raw("  "),
            Span::styled(letter, file.status.style(self.palette)),
            Span::raw(" "),
        ];
        let available = self.width.saturating_sub(4);
        let path = git_path_label(&file.path);
        let arrow = self.symbol(" → ", " -> ");
        let value = if let Some(old) = &file.old_path {
            let old = git_path_label(old);
            if selected || old.width() + arrow.width() + path.width() <= available {
                format!("{old}{arrow}{path}")
            } else {
                let name = path.rsplit('/').next().unwrap_or(&path);
                let budget = available.saturating_sub(name.width() + arrow.width());
                if budget >= self.ellipsis().width() {
                    format!("{}{arrow}{name}", self.short_path(&old, budget))
                } else {
                    self.short_path(&path, available)
                }
            }
        } else if selected {
            path
        } else {
            self.short_path(&path, available)
        };
        let lines = self.wrap(prefix, &value, self.palette.text_style());
        ItemLines {
            clickable: lines.len(),
            lines,
        }
    }

    fn short_path(&self, path: &str, width: usize) -> String {
        if path.width() <= width {
            return path.to_owned();
        }
        let dots = self.ellipsis();
        let mut remaining = width.saturating_sub(dots.width());
        let mut start = path.len();
        for (i, g) in path.grapheme_indices(true).rev() {
            if g.width() > remaining {
                break;
            }
            remaining -= g.width();
            start = i;
        }
        let suffix = &path[start..];
        if let Some(slash) = suffix.find('/') {
            return format!("{dots}{}", &suffix[slash..]);
        }
        let name = path.rsplit('/').next().unwrap_or(path);
        if name.width() <= width {
            name.to_owned()
        } else {
            format!("{dots}{suffix}")
        }
    }
}

// Only the expanded header and selected file can occupy multiple lines.
// Measure those once, then format single-line items only inside the viewport.
struct HistoryView {
    style: HistoryStyle,
    multiline: Vec<(usize, ItemLines)>,
    selected: usize,
    height: usize,
}

impl HistoryView {
    fn start(&self, index: usize) -> usize {
        index
            + self
                .multiline
                .iter()
                .filter(|(i, _)| *i < index)
                .map(|(_, group)| group.lines.len() - 1)
                .sum::<usize>()
    }

    fn max_offset(&self) -> usize {
        (self.start(self.selected + 1) - self.start(self.selected)).saturating_sub(self.height)
    }

    fn scroll(&self, previous: usize, offset: usize, count: usize) -> usize {
        let top = self.start(self.selected);
        let bottom = self.start(self.selected + 1);
        if bottom - top > self.height {
            return top + offset.min(self.max_offset());
        }
        previous
            .clamp(bottom.saturating_sub(self.height), top)
            .min(self.start(count).saturating_sub(self.height))
    }

    fn title(&self, items: HistoryItems<'_>, scroll: usize) -> String {
        if let Some(HistoryItem::File(file)) = items.get(self.selected)
            && let Some(parent) = items.expanded
            && parent < scroll
        {
            let sep = self.style.separator();
            let title = format!("History{sep}{}", file.short_commit);
            let full = format!(
                "{title}{sep}{}/{}",
                self.selected - parent,
                items.files.len()
            );
            if full.width() <= self.style.width {
                return full;
            }
            if title.width() <= self.style.width {
                return title;
            }
            return format!("History{sep}{}", short_git_sha(&file.commit));
        }
        "History".to_owned()
    }

    fn hint(&self, items: HistoryItems<'_>, failed: bool) -> String {
        let (primary, secondary) = match items.get(self.selected) {
            Some(HistoryItem::File(_)) => {
                ("Enter diff", self.style.symbol("← commit", "<- commit"))
            }
            Some(_) if items.expanded == Some(self.selected) && failed => {
                ("Enter retry", "Tab Status")
            }
            Some(_) if items.expanded == Some(self.selected) => ("Enter collapse", "Tab Status"),
            Some(_) => ("Enter expand", "Tab Status"),
            None => return "Tab Status".to_owned(),
        };
        let both = format!("{primary}{}{secondary}", self.style.separator());
        if both.width() <= self.style.width {
            both
        } else {
            primary.to_owned()
        }
    }
}

impl TuiApp {
    fn history_view(&self, area: Rect) -> HistoryView {
        let style = HistoryStyle {
            width: area.width.saturating_sub(2) as usize,
            palette: self.palette,
            mode: self.icon_mode,
        };
        let items = self.history_items();
        let selected = self
            .git_history_selected_line
            .min(items.len().saturating_sub(1));
        let mut multiline = Vec::new();
        if let Some(parent) = items.expanded {
            let commit = &self.git_history.commits[parent];
            let mut group = style.commit(commit, true);
            let mut info = vec![commit.short_sha.clone()];
            let message = if self.history_file_error.is_some() {
                Some(style.symbol(
                    "Files unavailable · Enter to retry",
                    "Files unavailable | Enter to retry",
                ))
            } else if !self.git_history_file_cache.contains_key(&commit.sha) {
                Some("Loading files...")
            } else {
                let count = items.files.len();
                let unit = if count == 1 { "file" } else { "files" };
                info.push(format!("{count} {unit}"));
                (count == 0).then_some("No changed files")
            };
            group.lines.extend(style.labels(info));
            if let Some(message) = message {
                group.lines.extend(style.metadata(message));
            }
            multiline.push((parent, group));
        }
        if let Some(HistoryItem::File(file)) = items.get(selected) {
            multiline.push((selected, style.file(file, true)));
        }
        HistoryView {
            style,
            multiline,
            selected,
            height: area.height.saturating_sub(2) as usize,
        }
    }

    pub(super) fn history_max_offset(&self) -> usize {
        let Some(area) = self.layout.side_panel else {
            return 0;
        };
        let history = git_panel_split_areas(area, self.git_history_height_percent).2;
        self.history_view(history).max_offset()
    }

    pub(super) fn render_git_history_panel(&mut self, frame: &mut Frame<'_>, area: Rect) {
        if area.height < 3 || area.width < 3 {
            return;
        }
        let view = self.history_view(area);
        self.history_line_offset = self.history_line_offset.min(view.max_offset());
        let count = self.history_items().len();
        if count != 0 {
            self.git_history_scroll =
                view.scroll(self.git_history_scroll, self.history_line_offset, count);
        }
        let scroll = self.git_history_scroll;
        let items = self.history_items();
        let focused =
            self.focus_pane == FocusPane::Side && self.git_panel_focus == GitPanelFocus::History;
        let mut block = focused_panel_block(view.title(items, scroll), focused, self.palette);
        if focused {
            block = block.title_bottom(view.hint(items, self.history_file_error.is_some()));
        }
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if count == 0 {
            let message = if let Some(error) = &self.git_history.error {
                format!("History unavailable: {error}")
            } else if self.history_loaded {
                "No commits found".to_owned()
            } else {
                "Loading history...".to_owned()
            };
            frame.render_widget(
                Paragraph::new(message)
                    .style(self.palette.muted_style())
                    .wrap(Wrap { trim: false }),
                inner,
            );
            return;
        }
        let mut hits = Vec::new();
        let extra = view.start(count) - count;
        for index in scroll.saturating_sub(extra)..count {
            let start = view.start(index);
            if start >= scroll + view.height {
                break;
            }
            if view.start(index + 1) <= scroll {
                continue;
            }
            let Some(item) = items.get(index) else {
                break;
            };
            let single;
            let group = if let Some((_, group)) = view.multiline.iter().find(|(i, _)| *i == index) {
                group
            } else {
                single = match item {
                    HistoryItem::Commit(c) => view.style.commit(c, false),
                    HistoryItem::File(f) => view.style.file(f, false),
                };
                &single
            };
            for (i, line) in group
                .lines
                .iter()
                .enumerate()
                .skip(scroll.saturating_sub(start))
            {
                let row = start + i - scroll;
                if row >= view.height {
                    break;
                }
                let y = inner.y + row as u16;
                let rect = Rect::new(inner.x, y, inner.width, 1);
                frame.render_widget(line, rect);
                if i < group.clickable {
                    hits.push((y, item.identity()));
                    if focused && index == view.selected {
                        frame
                            .buffer_mut()
                            .set_style(rect, self.palette.selection_style());
                    }
                }
            }
        }
        self.layout.git_history_row_hits = hits;
    }
}
