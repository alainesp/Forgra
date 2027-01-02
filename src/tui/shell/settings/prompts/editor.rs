use super::*;
use crate::prompt_catalog::{PromptTemplateTokenKind, classify_template_tokens};

pub(super) const PROMPT_EDITOR_MIN_GUTTER_WIDTH: u16 = 36;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PromptVisualRow {
    pub(super) line_number: Option<usize>,
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) width: usize,
    pub(super) ends_with_newline: bool,
    pub(super) graphemes: Vec<PromptVisualGrapheme>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PromptVisualGrapheme {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) width: usize,
    pub(super) rendered: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PromptVisualLayout {
    pub(super) rows: Vec<PromptVisualRow>,
    pub(super) hard_line_count: usize,
}

pub(super) fn prompt_hard_line_count(text: &str) -> usize {
    text.bytes()
        .filter(|&b| b == b'\n')
        .count()
        .saturating_add(1)
}

pub(super) fn prompt_editor_gutter_width(inner_width: u16, hard_line_count: usize) -> usize {
    if inner_width < PROMPT_EDITOR_MIN_GUTTER_WIDTH {
        return 0;
    }
    let digits = hard_line_count.max(1).to_string().len().max(2);
    let gutter = digits.saturating_add(3); // "{:>digits$} │ "
    if usize::from(inner_width) <= gutter.saturating_add(4) {
        0
    } else {
        gutter
    }
}

pub(super) fn prompt_editor_text_width(inner_width: u16, text: &str) -> (usize, u16) {
    let gutter = prompt_editor_gutter_width(inner_width, prompt_hard_line_count(text));
    let text_width = inner_width.saturating_sub(gutter as u16).max(1);
    (gutter, text_width)
}

pub(super) fn prompt_rendered_grapheme(grapheme: &str) -> String {
    if grapheme == "\t" {
        "    ".to_owned()
    } else {
        grapheme.to_owned()
    }
}

pub(super) fn prompt_visual_layout(text: &str, width: u16) -> PromptVisualLayout {
    let max_width = usize::from(width).max(1);
    let mut rows = Vec::new();
    let mut row_start = 0_usize;
    let mut row_width = 0_usize;
    let mut row_graphemes = Vec::new();
    let mut character = 0_usize;
    let mut hard_line = 1_usize;
    let mut is_hard_line_start = true;

    for grapheme in UnicodeSegmentation::graphemes(text, true) {
        let start = character;
        character = character.saturating_add(grapheme.chars().count());
        if grapheme == "\n" || grapheme == "\r\n" {
            rows.push(PromptVisualRow {
                line_number: is_hard_line_start.then_some(hard_line),
                start: row_start,
                end: start,
                width: row_width,
                ends_with_newline: true,
                graphemes: std::mem::take(&mut row_graphemes),
            });
            row_start = character;
            row_width = 0;
            hard_line = hard_line.saturating_add(1);
            is_hard_line_start = true;
            continue;
        }
        let rendered = prompt_rendered_grapheme(grapheme);
        let grapheme_width = UnicodeWidthStr::width(rendered.as_str());
        if !row_graphemes.is_empty() && row_width.saturating_add(grapheme_width) > max_width {
            rows.push(PromptVisualRow {
                line_number: is_hard_line_start.then_some(hard_line),
                start: row_start,
                end: start,
                width: row_width,
                ends_with_newline: false,
                graphemes: std::mem::take(&mut row_graphemes),
            });
            row_start = start;
            row_width = 0;
            is_hard_line_start = false;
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
        line_number: is_hard_line_start.then_some(hard_line),
        start: row_start,
        end: character,
        width: row_width,
        ends_with_newline: false,
        graphemes: row_graphemes,
    });
    PromptVisualLayout {
        rows,
        hard_line_count: hard_line,
    }
}

impl PromptVisualLayout {
    pub(super) fn caret_position(&self, text: &str, cursor: usize) -> (usize, usize) {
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

    pub(super) fn cursor_for_display_column(&self, text: &str, row: usize, column: usize) -> usize {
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

pub(super) fn prompt_syntax_styles(
    text: &str,
    allowed: &BTreeSet<String>,
    palette: ThemePalette,
) -> Vec<Style> {
    let char_count = text.chars().count();
    let mut styles = vec![palette.text_style(); char_count];

    // Highlight Markdown headings at the start of hard lines.
    let mut char_offset = 0_usize;
    for line in text.split('\n') {
        let line_chars = line.chars().count();
        let trimmed = line.trim_start_matches(' ');
        let hash_count = trimmed.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hash_count) && trimmed[hash_count..].starts_with(' ') {
            let heading_style = palette.text_style().add_modifier(Modifier::BOLD);
            let end = char_offset.saturating_add(line_chars).min(char_count);
            styles[char_offset..end].fill(heading_style);
        }
        char_offset = char_offset.saturating_add(line_chars).saturating_add(1);
    }

    // Overlay template token styles using the exact catalog grammar.
    for token in classify_template_tokens(text, allowed) {
        let start = token.char_start.min(char_count);
        let end = token.char_end.min(char_count);
        if start >= end {
            continue;
        }
        let style = match token.kind {
            PromptTemplateTokenKind::VariableValid => Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
            PromptTemplateTokenKind::ConditionalValid => Style::default()
                .fg(palette.markdown_accent)
                .add_modifier(Modifier::BOLD),
            PromptTemplateTokenKind::EscapedDelimiter => palette.muted_style(),
            PromptTemplateTokenKind::VariableInvalid
            | PromptTemplateTokenKind::ConditionalInvalid
            | PromptTemplateTokenKind::InvalidDelimiter => Style::default()
                .fg(palette.error)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        };
        styles[start..end].fill(style);
    }
    styles
}

pub(super) fn prompt_syntax_visual_line(
    row: &PromptVisualRow,
    styles: &[Style],
    gutter_width: usize,
    palette: ThemePalette,
    icon_mode: IconMode,
) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    if gutter_width >= 4 {
        let digits = gutter_width.saturating_sub(3);
        let sep = if icon_mode == IconMode::Ascii {
            " | "
        } else {
            " │ "
        };
        let gutter_text = match row.line_number {
            Some(n) => format!("{n:>digits$}{sep}"),
            None => format!("{:>digits$}{sep}", ""),
        };
        spans.push(Span::styled(gutter_text, palette.muted_style()));
    }
    for grapheme in &row.graphemes {
        let style = styles
            .get(grapheme.start)
            .copied()
            .unwrap_or_else(|| palette.text_style());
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

pub(super) fn char_to_byte_index(text: &str, character: usize) -> usize {
    text.char_indices()
        .nth(character)
        .map(|(index, _)| index)
        .unwrap_or(text.len())
}

pub(super) fn prompt_cursor_line_column(text: &str, cursor: usize) -> (usize, usize) {
    let before = text.chars().take(cursor).collect::<String>();
    let line = before.chars().filter(|ch| *ch == '\n').count();
    let column = before
        .rsplit_once('\n')
        .map(|(_, tail)| tail.chars().count())
        .unwrap_or_else(|| before.chars().count());
    (line, column)
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

pub(super) fn prompt_word_left(text: &str, cursor: usize) -> usize {
    let chars = text.chars().collect::<Vec<_>>();
    let mut pos = cursor.min(chars.len());
    while pos > 0 && chars[pos - 1].is_whitespace() {
        pos -= 1;
    }
    if pos == 0 {
        return 0;
    }
    let word = is_word_char(chars[pos - 1]);
    while pos > 0 && !chars[pos - 1].is_whitespace() && is_word_char(chars[pos - 1]) == word {
        pos -= 1;
    }
    pos
}

pub(super) fn prompt_word_right(text: &str, cursor: usize) -> usize {
    let chars = text.chars().collect::<Vec<_>>();
    let len = chars.len();
    let mut pos = cursor.min(len);
    if pos >= len {
        return len;
    }
    if chars[pos].is_whitespace() {
        while pos < len && chars[pos].is_whitespace() {
            pos += 1;
        }
        return pos;
    }
    let word = is_word_char(chars[pos]);
    while pos < len && !chars[pos].is_whitespace() && is_word_char(chars[pos]) == word {
        pos += 1;
    }
    while pos < len && chars[pos].is_whitespace() {
        pos += 1;
    }
    pos
}

impl TuiApp {
    pub(super) fn handle_prompt_editor_key(&mut self, key: KeyEvent) {
        let mut reveal_cursor = true;
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT)
        {
            match key.code {
                KeyCode::Left => {
                    self.settings.prompts.cursor = prompt_word_left(
                        &self.settings.prompts.draft,
                        self.settings.prompts.cursor,
                    );
                }
                KeyCode::Right => {
                    self.settings.prompts.cursor = prompt_word_right(
                        &self.settings.prompts.draft,
                        self.settings.prompts.cursor,
                    );
                }
                KeyCode::Home => {
                    self.settings.prompts.cursor = 0;
                }
                KeyCode::End => {
                    self.settings.prompts.cursor = self.settings.prompts.draft.chars().count();
                }
                _ => reveal_cursor = false,
            }
            if reveal_cursor && self.settings.prompts.region == PromptSettingsRegion::Editor {
                self.ensure_prompt_editor_cursor_visible();
            }
            return;
        }

        match key.code {
            KeyCode::Esc => {
                self.settings.prompts.region = PromptSettingsRegion::List;
                return;
            }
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
            KeyCode::PageUp => self.move_prompt_cursor_page(-1),
            KeyCode::PageDown => self.move_prompt_cursor_page(1),
            KeyCode::Backspace => {
                if self.ensure_prompt_editable() {
                    self.backspace_prompt_char();
                }
            }
            KeyCode::Delete => {
                if self.ensure_prompt_editable() {
                    self.delete_prompt_char();
                }
            }
            KeyCode::Enter => {
                if self.ensure_prompt_editable() {
                    self.insert_prompt_text("\n");
                }
            }
            KeyCode::Char(ch) if composer_text_char(key).is_some() => {
                if self.ensure_prompt_editable() {
                    self.insert_prompt_text(&ch.to_string());
                }
            }
            _ => reveal_cursor = false,
        }
        if reveal_cursor && self.settings.prompts.region == PromptSettingsRegion::Editor {
            self.ensure_prompt_editor_cursor_visible();
        }
    }

    pub(super) fn ensure_prompt_editable(&mut self) -> bool {
        if !self.ensure_workspace_owner("update prompt overrides") {
            return false;
        }
        if self.selected_prompt_definition().is_none() {
            self.status_message = Some("Orphaned prompt overrides are read-only".to_owned());
            return false;
        }
        true
    }

    pub(super) fn record_prompt_undo(&mut self) {
        let snapshot = (
            self.settings.prompts.draft.clone(),
            self.settings.prompts.cursor,
        );
        if self.settings.prompts.undo.last() != Some(&snapshot) {
            self.settings.prompts.undo.push(snapshot);
            if self.settings.prompts.undo.len() > PROMPT_UNDO_LIMIT {
                self.settings.prompts.undo.remove(0);
            }
        }
        self.settings.prompts.redo.clear();
    }

    pub(super) fn mark_prompt_edited(&mut self) {
        self.settings.prompts.acknowledged_warnings.clear();
        self.validate_prompt_draft();
    }

    pub(super) fn insert_prompt_text(&mut self, text: &str) {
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

    pub(super) fn undo_prompt_edit(&mut self) {
        if !self.ensure_prompt_editable() {
            return;
        }
        if let Some((previous, cursor)) = self.settings.prompts.undo.pop() {
            let current = (
                self.settings.prompts.draft.clone(),
                self.settings.prompts.cursor,
            );
            self.settings.prompts.redo.push(current);
            if self.settings.prompts.redo.len() > PROMPT_UNDO_LIMIT {
                self.settings.prompts.redo.remove(0);
            }
            self.settings.prompts.draft = previous;
            self.settings.prompts.cursor = cursor.min(self.settings.prompts.draft.chars().count());
            self.mark_prompt_edited();
            self.ensure_prompt_editor_cursor_visible();
        }
    }

    pub(super) fn redo_prompt_edit(&mut self) {
        if !self.ensure_prompt_editable() {
            return;
        }
        if let Some((next, cursor)) = self.settings.prompts.redo.pop() {
            let current = (
                self.settings.prompts.draft.clone(),
                self.settings.prompts.cursor,
            );
            self.settings.prompts.undo.push(current);
            if self.settings.prompts.undo.len() > PROMPT_UNDO_LIMIT {
                self.settings.prompts.undo.remove(0);
            }
            self.settings.prompts.draft = next;
            self.settings.prompts.cursor = cursor.min(self.settings.prompts.draft.chars().count());
            self.mark_prompt_edited();
            self.ensure_prompt_editor_cursor_visible();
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
            line.saturating_sub(delta.unsigned_abs())
        } else {
            line.saturating_add(delta as usize)
                .min(lines.len().saturating_sub(1))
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

    fn move_prompt_cursor_page(&mut self, direction: isize) {
        let page = self
            .active_prompt_hit_area(PromptHitKind::EditorBody)
            .map(|area| usize::from(area.height).saturating_sub(1).max(1))
            .unwrap_or(10);
        if let Some(area) = self.active_prompt_hit_area(PromptHitKind::EditorBody) {
            let (_, text_width) =
                prompt_editor_text_width(area.width, &self.settings.prompts.draft);
            let layout = prompt_visual_layout(&self.settings.prompts.draft, text_width);
            let (row, col) =
                layout.caret_position(&self.settings.prompts.draft, self.settings.prompts.cursor);
            let target_row = if direction < 0 {
                row.saturating_sub(page)
            } else {
                row.saturating_add(page)
                    .min(layout.rows.len().saturating_sub(1))
            };
            self.settings.prompts.cursor =
                layout.cursor_for_display_column(&self.settings.prompts.draft, target_row, col);
            let max_scroll = layout.rows.len().saturating_sub(usize::from(area.height));
            self.settings.prompts.editor_scroll = scrolled_prompt_offset(
                self.settings.prompts.editor_scroll,
                max_scroll,
                direction.saturating_mul(page as isize),
            );
        } else {
            self.move_prompt_cursor_vertical(direction.saturating_mul(page as isize));
        }
    }

    pub(super) fn prompt_editor_cursor_from_mouse(
        &self,
        area: Rect,
        column: u16,
        row: u16,
    ) -> usize {
        let (gutter_width, text_width) =
            prompt_editor_text_width(area.width, &self.settings.prompts.draft);
        let layout = prompt_visual_layout(&self.settings.prompts.draft, text_width);
        let visual_row = self
            .settings
            .prompts
            .editor_scroll
            .saturating_add(usize::from(row.saturating_sub(area.y)))
            .min(layout.rows.len().saturating_sub(1));
        let display_column =
            usize::from(column.saturating_sub(area.x)).saturating_sub(gutter_width);
        layout.cursor_for_display_column(&self.settings.prompts.draft, visual_row, display_column)
    }

    pub(super) fn scroll_prompt_editor(&mut self, area: Rect, delta: isize) {
        let (_, text_width) = prompt_editor_text_width(area.width, &self.settings.prompts.draft);
        let layout = prompt_visual_layout(&self.settings.prompts.draft, text_width);
        let max_scroll = layout.rows.len().saturating_sub(area.height as usize);
        self.settings.prompts.editor_scroll =
            scrolled_prompt_offset(self.settings.prompts.editor_scroll, max_scroll, delta);
    }

    pub(super) fn ensure_prompt_editor_cursor_visible(&mut self) {
        let Some(area) = self.active_prompt_hit_area(PromptHitKind::EditorBody) else {
            return;
        };
        let (_, text_width) = prompt_editor_text_width(area.width, &self.settings.prompts.draft);
        let layout = prompt_visual_layout(&self.settings.prompts.draft, text_width);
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

    pub(super) fn render_prompt_editor_body(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        editor_focused: bool,
        show_variable_quick_bar: bool,
    ) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let definition = self.selected_prompt_definition();
        let has_vars = definition
            .as_ref()
            .is_some_and(|def| !def.supported_variables.is_empty());
        let reserve_quick_bar = show_variable_quick_bar && has_vars && area.height >= 3;
        let editor_area = Rect {
            x: area.x,
            y: area.y,
            width: area.width,
            height: area.height.saturating_sub(u16::from(reserve_quick_bar)),
        };

        let allowed = definition
            .as_ref()
            .map(crate::prompt_catalog::PromptDefinition::supported_variable_names)
            .unwrap_or_default();
        let (gutter_width, text_width) =
            prompt_editor_text_width(editor_area.width, &self.settings.prompts.draft);
        let layout = prompt_visual_layout(&self.settings.prompts.draft, text_width);
        let syntax_styles =
            prompt_syntax_styles(&self.settings.prompts.draft, &allowed, self.palette);
        let max_scroll = layout
            .rows
            .len()
            .saturating_sub(editor_area.height as usize);
        self.settings.prompts.editor_scroll = self.settings.prompts.editor_scroll.min(max_scroll);

        let lines = layout
            .rows
            .iter()
            .skip(self.settings.prompts.editor_scroll)
            .take(editor_area.height as usize)
            .map(|row| {
                prompt_syntax_visual_line(
                    row,
                    &syntax_styles,
                    gutter_width,
                    self.palette,
                    self.icon_mode,
                )
            })
            .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(lines), editor_area);
        self.push_prompt_hit(pane_id, tab_id, editor_area, PromptHitKind::EditorBody);

        if editor_focused && definition.is_some() {
            let (line, column) =
                layout.caret_position(&self.settings.prompts.draft, self.settings.prompts.cursor);
            let visible_line = line.saturating_sub(self.settings.prompts.editor_scroll);
            let target = if visible_line < editor_area.height as usize && editor_area.width > 0 {
                let x = editor_area.x.saturating_add(
                    gutter_width
                        .saturating_add(column)
                        .min(editor_area.width.saturating_sub(1) as usize)
                        as u16,
                );
                Some(Position::new(
                    x,
                    editor_area.y.saturating_add(visible_line as u16),
                ))
            } else {
                None
            };
            self.set_cursor_target(target);
        }

        if reserve_quick_bar && let Some(def) = definition {
            let bar_area = Rect {
                x: area.x,
                y: editor_area.bottom(),
                width: area.width,
                height: 1,
            };
            self.render_prompt_variable_quick_bar(frame, bar_area, pane_id, tab_id, &def, &allowed);
        }
    }

    fn render_prompt_variable_quick_bar(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        definition: &crate::prompt_catalog::PromptDefinition,
        allowed: &BTreeSet<String>,
    ) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let referenced =
            inspector::draft_referenced_variables(&self.settings.prompts.draft, allowed);
        let mut spans = vec![Span::styled("Vars: ", self.palette.muted_style())];
        let mut x = area.x.saturating_add(6);
        let total = definition.supported_variables.len();

        for (index, variable) in definition.supported_variables.iter().enumerate() {
            let label = format!("{{{{{}}}}}", variable.name);
            let chip_width = display_width(&label) as u16;
            let remaining_after = total.saturating_sub(index + 1);
            let overflow_reserve = if remaining_after > 0 {
                display_width(&format!(" +{remaining_after} more")) as u16
            } else {
                0
            };
            let separator = u16::from(index > 0);
            if x.saturating_add(separator)
                .saturating_add(chip_width)
                .saturating_add(overflow_reserve)
                > area.right()
            {
                let omitted = total.saturating_sub(index);
                if omitted > 0 && x.saturating_add(2) < area.right() {
                    let more = format!(" +{omitted} more");
                    let avail = usize::from(area.right().saturating_sub(x));
                    spans.push(Span::styled(
                        truncate_display_width(&more, avail),
                        self.palette.muted_style(),
                    ));
                }
                break;
            }
            if separator > 0 {
                spans.push(Span::raw(" "));
                x = x.saturating_add(1);
            }
            let in_use = referenced.contains(&variable.name);
            let required = definition
                .required_structural_variables
                .contains(&variable.name);
            let recommended = definition.recommended_variables.contains(&variable.name);
            let style = if required && !in_use {
                Style::default()
                    .fg(self.palette.error)
                    .add_modifier(Modifier::BOLD)
            } else if recommended && !in_use {
                Style::default().fg(self.palette.warning)
            } else if in_use {
                Style::default().fg(self.palette.success)
            } else {
                self.palette.muted_style()
            };
            spans.push(Span::styled(label, style));
            self.push_prompt_hit(
                pane_id,
                tab_id,
                Rect {
                    x,
                    y: area.y,
                    width: chip_width,
                    height: 1,
                },
                PromptHitKind::VariableChip(index),
            );
            x = x.saturating_add(chip_width);
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }
}
