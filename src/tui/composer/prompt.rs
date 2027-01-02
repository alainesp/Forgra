use super::*;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct ComposerPromptViewport {
    pub(in crate::tui) rows: Vec<String>,
    pub(in crate::tui) row_ranges: Vec<Option<(usize, usize)>>,
    pub(in crate::tui) marker_row: usize,
    pub(in crate::tui) end_row: usize,
    pub(in crate::tui) cursor_row: usize,
    pub(in crate::tui) cursor_col: usize,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct ComposerPromptMousePosition {
    pub(in crate::tui) raw_cursor: usize,
    pub(in crate::tui) selection_target: Option<(usize, usize)>,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct ComposerPromptDisplayModel {
    pub(in crate::tui) text: String,
    pub(in crate::tui) marker_ranges: Vec<(usize, usize)>,
    segments: Vec<ComposerPromptDisplaySegment>,
}

#[derive(Debug, Clone)]
struct ComposerPromptDisplaySegment {
    display_start: usize,
    display_end: usize,
    raw_start: usize,
    raw_end: usize,
    marker: bool,
}

impl ComposerPromptDisplayModel {
    pub(in crate::tui) fn display_cursor_for_raw(&self, prompt: &str, raw_cursor: usize) -> usize {
        let raw_cursor = clamp_to_char_boundary(prompt, raw_cursor);
        for segment in &self.segments {
            if segment.marker && raw_cursor == segment.raw_start {
                return segment.display_start;
            }
            if segment.marker && raw_cursor > segment.raw_start && raw_cursor <= segment.raw_end {
                return segment.display_end;
            }
            if segment.marker || raw_cursor < segment.raw_start || raw_cursor > segment.raw_end {
                continue;
            }
            let offset = raw_cursor.saturating_sub(segment.raw_start);
            return segment.display_start.saturating_add(clamp_to_char_boundary(
                &self.text[segment.display_start..segment.display_end],
                offset,
            ));
        }
        self.text.len()
    }

    pub(in crate::tui) fn raw_cursor_for_display(&self, display_cursor: usize) -> usize {
        let display_cursor = clamp_to_char_boundary(&self.text, display_cursor);
        for segment in &self.segments {
            if segment.marker
                && display_cursor >= segment.display_start
                && display_cursor <= segment.display_end
            {
                return segment.raw_end;
            }
        }
        for segment in &self.segments {
            if segment.marker
                || display_cursor < segment.display_start
                || display_cursor > segment.display_end
            {
                continue;
            }
            let offset = display_cursor.saturating_sub(segment.display_start);
            return segment.raw_start.saturating_add(clamp_to_char_boundary(
                &self.text[segment.display_start..segment.display_end],
                offset,
            ));
        }
        self.segments.last().map_or(0, |segment| segment.raw_end)
    }

    pub(in crate::tui) fn raw_cursor_for_vertical_display(
        &self,
        display_cursor: usize,
        moving_up: bool,
    ) -> usize {
        let display_cursor = clamp_to_char_boundary(&self.text, display_cursor);
        for segment in &self.segments {
            if segment.marker
                && display_cursor >= segment.display_start
                && display_cursor < segment.display_end
            {
                return if moving_up || display_cursor == segment.display_start {
                    segment.raw_start
                } else {
                    segment.raw_end
                };
            }
        }
        self.raw_cursor_for_display(display_cursor)
    }

    fn raw_block_for_display(&self, display_cursor: usize) -> Option<(usize, usize)> {
        let display_cursor = clamp_to_char_boundary(&self.text, display_cursor);
        self.segments
            .iter()
            .find(|segment| {
                segment.marker
                    && display_cursor >= segment.display_start
                    && display_cursor < segment.display_end
            })
            .map(|segment| (segment.raw_start, segment.raw_end))
    }

    fn raw_range_for_display_range(
        &self,
        display_start: usize,
        display_end: usize,
    ) -> Option<(usize, usize)> {
        if display_start >= display_end {
            return None;
        }
        self.segments
            .iter()
            .filter(|segment| !segment.marker)
            .find(|segment| {
                display_start >= segment.display_start && display_end <= segment.display_end
            })
            .and_then(|segment| {
                let text = &self.text[segment.display_start..segment.display_end];
                let start = segment.raw_start.saturating_add(clamp_to_char_boundary(
                    text,
                    display_start.saturating_sub(segment.display_start),
                ));
                let end = segment.raw_start.saturating_add(clamp_to_char_boundary(
                    text,
                    display_end.saturating_sub(segment.display_start),
                ));
                (start < end).then_some((start, end))
            })
    }

    pub(in crate::tui) fn display_ranges_for_raw_range(
        &self,
        raw_start: usize,
        raw_end: usize,
    ) -> Vec<(usize, usize)> {
        if raw_start >= raw_end {
            return Vec::new();
        }
        let mut ranges = Vec::new();
        for segment in &self.segments {
            if raw_start >= segment.raw_end || raw_end <= segment.raw_start {
                continue;
            }
            if segment.marker {
                ranges.push((segment.display_start, segment.display_end));
                continue;
            }
            let start_offset = raw_start
                .saturating_sub(segment.raw_start)
                .min(segment.raw_end.saturating_sub(segment.raw_start));
            let end_offset = raw_end
                .saturating_sub(segment.raw_start)
                .min(segment.raw_end.saturating_sub(segment.raw_start));
            let display_start = segment.display_start.saturating_add(clamp_to_char_boundary(
                &self.text[segment.display_start..segment.display_end],
                start_offset,
            ));
            let display_end = segment.display_start.saturating_add(clamp_to_char_boundary(
                &self.text[segment.display_start..segment.display_end],
                end_offset,
            ));
            if display_start < display_end {
                ranges.push((display_start, display_end));
            }
        }
        ranges
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct ComposerPromptRenderCacheKey {
    pub(in crate::tui) prompt: String,
    pub(in crate::tui) collapsed_pastes: Vec<CollapsedPasteBlock>,
    pub(in crate::tui) prompt_width: usize,
    pub(in crate::tui) workflow_ids: Vec<String>,
    pub(in crate::tui) skill_names: Vec<String>,
    pub(in crate::tui) empty_hint: Option<&'static str>,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct ComposerPromptRenderData {
    pub(in crate::tui) display_model: ComposerPromptDisplayModel,
    pub(in crate::tui) visual_rows: Vec<ComposerVisualRow>,
    pub(in crate::tui) mention_ranges: Vec<(usize, usize)>,
    pub(in crate::tui) syntax_ranges: Vec<ComposerSyntaxRange>,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct ComposerPromptRenderCache {
    pub(in crate::tui) key: ComposerPromptRenderCacheKey,
    pub(in crate::tui) data: ComposerPromptRenderData,
}

impl ComposerPromptRenderCache {
    pub(in crate::tui) fn matches(
        &self,
        prompt: &str,
        collapsed_pastes: &[CollapsedPasteBlock],
        prompt_width: usize,
        workflow_ids: &[String],
        skill_names: &[String],
        empty_hint: Option<&'static str>,
    ) -> bool {
        self.key.prompt == prompt
            && self.key.collapsed_pastes == collapsed_pastes
            && self.key.prompt_width == prompt_width
            && self.key.workflow_ids == workflow_ids
            && self.key.skill_names == skill_names
            && self.key.empty_hint == empty_hint
    }
}

pub(in crate::tui) fn composer_prompt_display_model(
    composer: &ComposerState,
) -> ComposerPromptDisplayModel {
    let mut text = String::new();
    let mut segments = Vec::new();
    let mut marker_ranges = Vec::new();
    let mut raw = 0;

    for block in composer_valid_collapsed_pastes(composer) {
        if raw < block.start {
            push_prompt_display_text_segment(
                &composer.prompt,
                raw,
                block.start,
                &mut text,
                &mut segments,
            );
        }

        let marker = format!("[{} lines pasted]", block.line_count);
        let display_start = text.len();
        text.push_str(&marker);
        let display_end = text.len();
        marker_ranges.push((display_start, display_end));
        segments.push(ComposerPromptDisplaySegment {
            display_start,
            display_end,
            raw_start: block.start,
            raw_end: block.end,
            marker: true,
        });
        raw = block.end;
    }

    if raw < composer.prompt.len() {
        push_prompt_display_text_segment(
            &composer.prompt,
            raw,
            composer.prompt.len(),
            &mut text,
            &mut segments,
        );
    }

    ComposerPromptDisplayModel {
        text,
        marker_ranges,
        segments,
    }
}

pub(in crate::tui) fn composer_valid_collapsed_pastes(
    composer: &ComposerState,
) -> Vec<CollapsedPasteBlock> {
    let mut blocks = composer
        .collapsed_pastes
        .iter()
        .filter(|block| {
            block.start < block.end
                && block.end <= composer.prompt.len()
                && composer.prompt.is_char_boundary(block.start)
                && composer.prompt.is_char_boundary(block.end)
        })
        .cloned()
        .collect::<Vec<_>>();
    blocks.sort_by_key(|block| (block.start, block.end));
    blocks
}

fn push_prompt_display_text_segment(
    prompt: &str,
    raw_start: usize,
    raw_end: usize,
    text: &mut String,
    segments: &mut Vec<ComposerPromptDisplaySegment>,
) {
    let display_start = text.len();
    text.push_str(&prompt[raw_start..raw_end]);
    let display_end = text.len();
    segments.push(ComposerPromptDisplaySegment {
        display_start,
        display_end,
        raw_start,
        raw_end,
        marker: false,
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct ComposerSyntaxRange {
    start: usize,
    end: usize,
    kind: ComposerSyntaxKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ComposerSyntaxKind {
    Command,
    Flag,
    Bracket,
    StringValue,
    Number,
    Placeholder,
}

#[derive(Debug, Clone, Copy)]
pub(in crate::tui) struct ComposerPromptStyles {
    base: Style,
    selection: Style,
    mention: Style,
    command: Style,
    flag: Style,
    bracket: Style,
    string_value: Style,
    number: Style,
    placeholder: Style,
}

impl ComposerPromptStyles {
    pub(in crate::tui) fn new(base: Style, palette: ThemePalette) -> Self {
        let bg = palette.composer_bg;
        Self {
            base,
            selection: palette.selection_style(),
            mention: palette.composer_accent_style(),
            command: Style::default()
                .fg(palette.accent)
                .bg(bg)
                .add_modifier(Modifier::BOLD),
            flag: Style::default().fg(palette.warning).bg(bg),
            bracket: Style::default().fg(palette.skipped).bg(bg),
            string_value: Style::default().fg(palette.success).bg(bg),
            number: Style::default().fg(palette.warning).bg(bg),
            placeholder: Style::default().fg(palette.renamed).bg(bg),
        }
    }

    fn syntax_style(self, kind: ComposerSyntaxKind) -> Style {
        match kind {
            ComposerSyntaxKind::Command => self.command,
            ComposerSyntaxKind::Flag => self.flag,
            ComposerSyntaxKind::Bracket => self.bracket,
            ComposerSyntaxKind::StringValue => self.string_value,
            ComposerSyntaxKind::Number => self.number,
            ComposerSyntaxKind::Placeholder => self.placeholder,
        }
    }
}

pub(in crate::tui) fn composer_prompt_syntax_ranges(
    prompt: &str,
    workflows: &[WorkflowSummary],
    skills: &[String],
    chat_modes: bool,
) -> Vec<ComposerSyntaxRange> {
    let leading_len = prompt.len().saturating_sub(prompt.trim_start().len());
    let line = &prompt[leading_len..];
    if !line.starts_with('/') {
        return Vec::new();
    }

    let (token, _) = split_slash_command_line(line);
    let mode = chat_modes.then(|| chat_mode_input(line, skills)).flatten();
    let mode_prefix = chat_modes
        && (CHAT_PICKERS
            .iter()
            .any(|(name, ..)| name.starts_with(token))
            || InteractivePreset::all().any(|preset| preset.id().starts_with(&token[1..])));
    if !mode_prefix && !slash_command_token_has_syntax_match(token, workflows, skills) {
        return Vec::new();
    }

    let mut ranges = Vec::new();
    push_composer_syntax_range(
        &mut ranges,
        leading_len,
        leading_len + token.len(),
        ComposerSyntaxKind::Command,
    );

    if let Some(mode) = mode {
        let (next, rest) = split_slash_command_line(mode.rest);
        if mode.skill.is_some()
            || (rest.is_empty()
                && next
                    .strip_prefix('/')
                    .is_some_and(|prefix| skills.iter().any(|skill| skill.starts_with(prefix))))
        {
            let start = prompt.len() - mode.rest.len();
            push_composer_syntax_range(
                &mut ranges,
                start,
                start + next.len(),
                ComposerSyntaxKind::Command,
            );
        }
        return ranges;
    }
    let rest_start = leading_len + token.len();
    if token == "/for-each" {
        push_for_each_syntax_ranges(prompt, rest_start, &mut ranges);
    } else {
        push_generic_option_syntax_ranges(prompt, rest_start, &mut ranges);
    }
    ranges.sort_by_key(|range| (range.start, range.end));
    ranges
}

fn slash_command_token_has_syntax_match(
    token: &str,
    workflows: &[WorkflowSummary],
    skills: &[String],
) -> bool {
    slash_command_entries_with_skills(workflows, skills)
        .into_iter()
        .any(|command| command.name == token || command.name.starts_with(token))
}

fn push_generic_option_syntax_ranges(
    prompt: &str,
    start: usize,
    ranges: &mut Vec<ComposerSyntaxRange>,
) {
    let mut cursor = start;
    while let Some(word) = next_composer_syntax_word(prompt, cursor) {
        let raw = &prompt[word.start..word.end];
        if raw.starts_with('-') && raw.len() > 1 {
            push_composer_syntax_range(ranges, word.start, word.end, ComposerSyntaxKind::Flag);
        }
        cursor = word.end;
    }
}

fn push_for_each_syntax_ranges(prompt: &str, start: usize, ranges: &mut Vec<ComposerSyntaxRange>) {
    for token in scan_for_each_tokens(prompt, start, true) {
        match token {
            ForEachToken::LeadingDependsOn { flag_span, value } => {
                push_composer_syntax_range(
                    ranges,
                    flag_span.start,
                    flag_span.end,
                    ComposerSyntaxKind::Flag,
                );
                if let Some(value) = value {
                    push_string_value_ranges_with_placeholders(
                        ranges,
                        prompt,
                        value.span.start,
                        value.span.end,
                    );
                }
            }
            ForEachToken::Items { flag_span, value } => {
                push_composer_syntax_range(
                    ranges,
                    flag_span.start,
                    flag_span.end,
                    ComposerSyntaxKind::Flag,
                );
                if let ForEachItemsValue::BracketList { span, .. } = value {
                    push_bracket_list_syntax_ranges(ranges, prompt, span.start, span.end);
                }
            }
            ForEachToken::PromptFlag {
                flag_span, value, ..
            } => {
                push_composer_syntax_range(
                    ranges,
                    flag_span.start,
                    flag_span.end,
                    ComposerSyntaxKind::Flag,
                );
                match value {
                    ForEachPromptValue::Quoted { raw_span, .. } => {
                        push_string_value_ranges_with_placeholders(
                            ranges,
                            prompt,
                            raw_span.start,
                            raw_span.end,
                        );
                    }
                    ForEachPromptValue::Unquoted { span: Some(span) } => {
                        push_string_value_ranges_with_placeholders(
                            ranges, prompt, span.start, span.end,
                        );
                    }
                    ForEachPromptValue::Unquoted { span: None } => {}
                    ForEachPromptValue::VerbatimAfterTerminator {
                        terminator_span,
                        span,
                    } => {
                        push_composer_syntax_range(
                            ranges,
                            terminator_span.start,
                            terminator_span.end,
                            ComposerSyntaxKind::Flag,
                        );
                        if let Some(span) = span {
                            push_string_value_ranges_with_placeholders(
                                ranges, prompt, span.start, span.end,
                            );
                        }
                    }
                }
            }
            ForEachToken::Serial { flag_span } => {
                push_composer_syntax_range(
                    ranges,
                    flag_span.start,
                    flag_span.end,
                    ComposerSyntaxKind::Flag,
                );
            }
            ForEachToken::MaxItems { flag_span, value } => {
                push_composer_syntax_range(
                    ranges,
                    flag_span.start,
                    flag_span.end,
                    ComposerSyntaxKind::Flag,
                );
                if let Some(value) = value
                    && value.quoted.is_none()
                    && !value.span.is_empty()
                    && value
                        .span
                        .slice(prompt)
                        .chars()
                        .all(|ch| ch.is_ascii_digit())
                {
                    push_composer_syntax_range(
                        ranges,
                        value.span.start,
                        value.span.end,
                        ComposerSyntaxKind::Number,
                    );
                }
            }
            ForEachToken::FlagPrefix { span } => {
                push_composer_syntax_range(ranges, span.start, span.end, ComposerSyntaxKind::Flag);
            }
            ForEachToken::Other { .. } => {}
        }
    }
    push_placeholder_syntax_ranges(ranges, prompt, start, prompt.len());
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ComposerSyntaxWord {
    start: usize,
    end: usize,
}

fn next_composer_syntax_word(prompt: &str, start: usize) -> Option<ComposerSyntaxWord> {
    let mut cursor = skip_composer_syntax_whitespace(prompt, start);
    if cursor >= prompt.len() {
        return None;
    }

    let word_start = cursor;
    let mut quote = None;
    while cursor < prompt.len() {
        let ch = prompt[cursor..]
            .chars()
            .next()
            .expect("cursor is within prompt");
        if let Some(quote_char) = quote {
            cursor += ch.len_utf8();
            if ch == quote_char {
                quote = None;
            } else if quote_char == '"'
                && ch == '\\'
                && let Some(escaped) = prompt[cursor..].chars().next()
            {
                cursor += escaped.len_utf8();
            }
            continue;
        }

        if ch.is_whitespace() {
            break;
        }
        cursor += ch.len_utf8();
        match ch {
            '\'' | '"' => quote = Some(ch),
            '\\' => {
                if let Some(escaped) = prompt[cursor..].chars().next() {
                    cursor += escaped.len_utf8();
                }
            }
            _ => {}
        }
    }

    Some(ComposerSyntaxWord {
        start: word_start,
        end: cursor,
    })
}

pub(in crate::tui) fn skip_composer_syntax_whitespace(prompt: &str, start: usize) -> usize {
    let mut cursor = start.min(prompt.len());
    while cursor < prompt.len() {
        let ch = prompt[cursor..]
            .chars()
            .next()
            .expect("cursor is within prompt");
        if !ch.is_whitespace() {
            break;
        }
        cursor += ch.len_utf8();
    }
    cursor
}

fn push_bracket_list_syntax_ranges(
    ranges: &mut Vec<ComposerSyntaxRange>,
    prompt: &str,
    start: usize,
    end: usize,
) {
    let mut item_start = start;
    let mut cursor = start;
    let mut escaped = false;
    while cursor < end {
        let ch = prompt[cursor..]
            .chars()
            .next()
            .expect("cursor is within bracket list");
        let ch_start = cursor;
        cursor += ch.len_utf8();
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if matches!(ch, '[' | ']' | ',') {
            push_trimmed_string_value_range(ranges, prompt, item_start, ch_start);
            push_composer_syntax_range(ranges, ch_start, cursor, ComposerSyntaxKind::Bracket);
            item_start = cursor;
        }
    }
    push_trimmed_string_value_range(ranges, prompt, item_start, end);
}

fn push_trimmed_string_value_range(
    ranges: &mut Vec<ComposerSyntaxRange>,
    prompt: &str,
    start: usize,
    end: usize,
) {
    let mut trimmed_start = start;
    while trimmed_start < end {
        let ch = prompt[trimmed_start..]
            .chars()
            .next()
            .expect("trim start is within prompt");
        if !ch.is_whitespace() {
            break;
        }
        trimmed_start += ch.len_utf8();
    }
    let mut trimmed_end = end;
    while trimmed_end > trimmed_start {
        let ch = prompt[..trimmed_end]
            .chars()
            .next_back()
            .expect("trim end is within prompt");
        if !ch.is_whitespace() {
            break;
        }
        trimmed_end -= ch.len_utf8();
    }
    push_string_value_ranges_with_placeholders(ranges, prompt, trimmed_start, trimmed_end);
}

fn push_string_value_ranges_with_placeholders(
    ranges: &mut Vec<ComposerSyntaxRange>,
    prompt: &str,
    start: usize,
    end: usize,
) {
    let mut cursor = start;
    while let Some((placeholder_start, placeholder_end)) =
        next_item_placeholder_range(prompt, cursor, end)
    {
        push_composer_syntax_range(
            ranges,
            cursor,
            placeholder_start,
            ComposerSyntaxKind::StringValue,
        );
        push_composer_syntax_range(
            ranges,
            placeholder_start,
            placeholder_end,
            ComposerSyntaxKind::Placeholder,
        );
        cursor = placeholder_end;
    }
    push_composer_syntax_range(ranges, cursor, end, ComposerSyntaxKind::StringValue);
}

fn push_placeholder_syntax_ranges(
    ranges: &mut Vec<ComposerSyntaxRange>,
    prompt: &str,
    start: usize,
    end: usize,
) {
    let mut cursor = start;
    while let Some((placeholder_start, placeholder_end)) =
        next_item_placeholder_range(prompt, cursor, end)
    {
        if !composer_syntax_ranges_overlap(ranges, placeholder_start, placeholder_end) {
            push_composer_syntax_range(
                ranges,
                placeholder_start,
                placeholder_end,
                ComposerSyntaxKind::Placeholder,
            );
        }
        cursor = placeholder_end;
    }
}

fn next_item_placeholder_range(prompt: &str, start: usize, end: usize) -> Option<(usize, usize)> {
    prompt[start..end]
        .find(FOR_EACH_ITEM_PLACEHOLDER)
        .map(|offset| {
            let range_start = start + offset;
            (range_start, range_start + FOR_EACH_ITEM_PLACEHOLDER.len())
        })
}

fn push_composer_syntax_range(
    ranges: &mut Vec<ComposerSyntaxRange>,
    start: usize,
    end: usize,
    kind: ComposerSyntaxKind,
) {
    if start < end {
        ranges.push(ComposerSyntaxRange { start, end, kind });
    }
}

fn composer_syntax_ranges_overlap(
    ranges: &[ComposerSyntaxRange],
    start: usize,
    end: usize,
) -> bool {
    ranges
        .iter()
        .any(|range| range.start < end && start < range.end)
}

#[derive(Debug, Clone, Copy)]
pub(in crate::tui) struct ComposerPromptSpanRanges<'a> {
    pub(in crate::tui) selection: &'a [(usize, usize)],
    pub(in crate::tui) marker: &'a [(usize, usize)],
    pub(in crate::tui) mention: &'a [(usize, usize)],
    pub(in crate::tui) syntax: &'a [ComposerSyntaxRange],
}

pub(in crate::tui) fn composer_prompt_spans(
    prompt: &str,
    start: usize,
    end: usize,
    styles: ComposerPromptStyles,
    ranges: ComposerPromptSpanRanges<'_>,
) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut cursor = start;
    while cursor < end {
        let next_selection_range = ranges
            .selection
            .iter()
            .copied()
            .find(|(_, selection_end)| *selection_end > cursor);
        if let Some((selection_start, selection_end)) = next_selection_range
            && selection_start < end
        {
            if cursor < selection_start {
                let normal_end = selection_start.min(end);
                spans.extend(composer_prompt_spans(
                    prompt,
                    cursor,
                    normal_end,
                    styles,
                    ComposerPromptSpanRanges {
                        selection: &[],
                        ..ranges
                    },
                ));
                cursor = normal_end;
                continue;
            }
            let styled_end = selection_end.min(end);
            spans.push(Span::styled(
                prompt[cursor..styled_end].to_owned(),
                styles.selection,
            ));
            cursor = styled_end;
            continue;
        }
        let next_marker_range = ranges
            .marker
            .iter()
            .copied()
            .find(|(_, marker_end)| *marker_end > cursor);
        if let Some((marker_start, marker_end)) = next_marker_range
            && marker_start < end
        {
            if cursor < marker_start {
                let normal_end = marker_start.min(end);
                spans.extend(composer_prompt_spans(
                    prompt,
                    cursor,
                    normal_end,
                    styles,
                    ComposerPromptSpanRanges {
                        selection: &[],
                        marker: &[],
                        ..ranges
                    },
                ));
                cursor = normal_end;
                continue;
            }
            let styled_end = marker_end.min(end);
            spans.push(Span::styled(
                prompt[cursor..styled_end].to_owned(),
                styles.mention,
            ));
            cursor = styled_end;
            continue;
        }
        let next_range = ranges
            .mention
            .iter()
            .copied()
            .find(|(_, mention_end)| *mention_end > cursor);
        if let Some((mention_start, mention_end)) = next_range
            && mention_start < end
        {
            if cursor < mention_start {
                let normal_end = mention_start.min(end);
                spans.extend(composer_prompt_spans(
                    prompt,
                    cursor,
                    normal_end,
                    styles,
                    ComposerPromptSpanRanges {
                        selection: &[],
                        marker: &[],
                        ..ranges
                    },
                ));
                cursor = normal_end;
                continue;
            }
            let styled_end = mention_end.min(end);
            spans.push(Span::styled(
                prompt[cursor..styled_end].to_owned(),
                styles.mention,
            ));
            cursor = styled_end;
            continue;
        }
        let next_syntax_range = ranges
            .syntax
            .iter()
            .copied()
            .find(|range| range.end > cursor);
        if let Some(syntax_range) = next_syntax_range
            && syntax_range.start < end
        {
            if cursor < syntax_range.start {
                let normal_end = syntax_range.start.min(end);
                spans.push(Span::styled(
                    prompt[cursor..normal_end].to_owned(),
                    styles.base,
                ));
                cursor = normal_end;
                continue;
            }
            let styled_end = syntax_range.end.min(end);
            spans.push(Span::styled(
                prompt[cursor..styled_end].to_owned(),
                styles.syntax_style(syntax_range.kind),
            ));
            cursor = styled_end;
        } else {
            spans.push(Span::styled(prompt[cursor..end].to_owned(), styles.base));
            break;
        }
    }
    spans
}

#[cfg(test)]
pub(in crate::tui) fn composer_prompt_viewport_with_rows(
    prompt: &str,
    prompt_width: usize,
    row_count: usize,
) -> ComposerPromptViewport {
    text_viewport_at(
        prompt,
        prompt_width,
        prompt.len(),
        Some(COMPOSER_HINT),
        row_count,
        true,
    )
}

pub(in crate::tui) fn dialog_text_viewport_at(
    text: &str,
    text_width: usize,
    cursor: usize,
) -> ComposerPromptViewport {
    three_row_text_viewport_at(text, text_width, cursor, None, true)
}

fn three_row_text_viewport_at(
    text: &str,
    text_width: usize,
    cursor: usize,
    empty_hint: Option<&str>,
    center_single_row: bool,
) -> ComposerPromptViewport {
    text_viewport_at(
        text,
        text_width,
        cursor,
        empty_hint,
        COMPOSER_PROMPT_ROW_COUNT,
        center_single_row,
    )
}

fn text_viewport_at(
    text: &str,
    text_width: usize,
    cursor: usize,
    empty_hint: Option<&str>,
    row_count: usize,
    center_single_row: bool,
) -> ComposerPromptViewport {
    let cursor = clamp_to_char_boundary(text, cursor);
    let visual_rows = prompt_visual_rows_for_viewport(text, text_width, empty_hint);
    composer_prompt_viewport_from_visual_rows(
        text,
        &visual_rows,
        cursor,
        row_count,
        center_single_row,
    )
}

pub(in crate::tui) fn prompt_visual_rows_for_viewport(
    text: &str,
    text_width: usize,
    empty_hint: Option<&str>,
) -> Vec<ComposerVisualRow> {
    if text.is_empty() {
        vec![ComposerVisualRow {
            text: empty_hint.unwrap_or_default().to_owned(),
            start: 0,
            end: 0,
            max_width: text_width,
        }]
    } else {
        prompt_visual_rows(text, text_width)
    }
}

pub(in crate::tui) fn composer_prompt_viewport_from_visual_rows(
    text: &str,
    visual_rows: &[ComposerVisualRow],
    cursor: usize,
    row_count: usize,
    center_single_row: bool,
) -> ComposerPromptViewport {
    let cursor = clamp_to_char_boundary(text, cursor);
    let mut rows = vec![String::new(); row_count];
    let mut row_ranges = vec![None; row_count];
    if row_count == 0 {
        return ComposerPromptViewport {
            rows,
            row_ranges,
            marker_row: 0,
            end_row: 0,
            cursor_row: 0,
            cursor_col: 0,
        };
    }
    let visual_len = visual_rows.len();
    let (cursor_visual_row, cursor_col) = cursor_visual_position(visual_rows, cursor);
    let (start, marker_row, end_row, cursor_row) = match visual_len {
        0 | 1 if center_single_row => {
            let row = (row_count / 2).min(row_count.saturating_sub(1));
            (0, row, row, row)
        }
        0 | 1 => (0, 0, 0, 0),
        len if len <= row_count => (
            0,
            0,
            len.saturating_sub(1),
            cursor_visual_row
                .min(len.saturating_sub(1))
                .min(row_count.saturating_sub(1)),
        ),
        len => {
            let latest_start = len - row_count;
            let start = cursor_visual_row.min(latest_start);
            (
                start,
                0,
                row_count.saturating_sub(1),
                cursor_visual_row
                    .saturating_sub(start)
                    .min(row_count.saturating_sub(1)),
            )
        }
    };

    for (target_row, visual_row) in visual_rows.iter().skip(start).take(row_count).enumerate() {
        let row_index = if visual_len == 1 && center_single_row {
            marker_row
        } else {
            target_row
        };
        if row_index < row_count {
            rows[row_index] = visual_row.text.clone();
            row_ranges[row_index] = Some((visual_row.start, visual_row.end));
        }
    }

    ComposerPromptViewport {
        rows,
        row_ranges,
        marker_row,
        end_row,
        cursor_row,
        cursor_col,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct ComposerVisualRow {
    text: String,
    start: usize,
    end: usize,
    max_width: usize,
}

impl ComposerVisualRow {
    fn new(text: &str, start: usize, max_width: usize) -> Self {
        Self {
            text: text.to_owned(),
            start,
            end: start + text.len(),
            max_width,
        }
    }
}

fn prompt_visual_rows(prompt: &str, max_width: usize) -> Vec<ComposerVisualRow> {
    let mut rows = Vec::new();
    let mut line_start = 0;
    for line in prompt.split('\n') {
        wrap_prompt_line(&mut rows, line, line_start, max_width);
        line_start += line.len() + 1;
    }

    // Only the end of the prompt needs a synthetic row. Earlier lines already
    // have a successor, including when a separator overflowed or Enter was used.
    if max_width > 0
        && let Some(last) = rows.last()
        && (last.end < prompt.len() || prompt_display_width(&last.text) >= max_width)
    {
        rows.push(ComposerVisualRow::new("", prompt.len(), max_width));
    }
    rows
}

fn wrap_prompt_line(
    rows: &mut Vec<ComposerVisualRow>,
    line: &str,
    line_start: usize,
    max_width: usize,
) {
    let first_row = rows.len();
    let mut start = 0;
    while max_width > 0 && start < line.len() {
        let (text, consumed) = next_prompt_row(&line[start..], max_width);
        if !text.is_empty() {
            rows.push(ComposerVisualRow::new(text, line_start + start, max_width));
        }
        start += consumed;
    }
    if rows.len() == first_row {
        rows.push(ComposerVisualRow::new("", line_start + start, max_width));
    }
}

// Return the visible slice and the number of source bytes it consumes.
fn next_prompt_row(line: &str, max_width: usize) -> (&str, usize) {
    let mut width = 0;
    let mut last_space = None;
    for (offset, grapheme) in line.grapheme_indices(true) {
        let cells = prompt_grapheme_width(grapheme);
        let space = grapheme.starts_with(char::is_whitespace);
        if offset > 0 && width + cells > max_width {
            // Hide only the overflowing separator. Spaces that already fit
            // still occupy cells, including on a row made entirely of spaces.
            if space {
                return (&line[..offset], offset + grapheme.len());
            }
            let (end, next) = last_space.unwrap_or((offset, offset));
            return (line[..end].trim_end(), next);
        }
        if space {
            last_space = Some((offset, offset + grapheme.len()));
        }
        width += cells;
    }
    (line, line.len())
}

pub(in crate::tui) fn cursor_visual_position(
    rows: &[ComposerVisualRow],
    cursor: usize,
) -> (usize, usize) {
    let index = rows
        .partition_point(|row| row.start <= cursor)
        .saturating_sub(1);
    let Some(row) = rows.get(index) else {
        return (0, 0);
    };
    // Left and Right can stop inside a grapheme whose visible cells already
    // fill the row, or before a hidden separator or newline.
    let offset = cursor.clamp(row.start, row.end) - row.start;
    let column = prompt_display_width(&row.text[..offset]);
    if index + 1 < rows.len() && row.max_width > 0 && column >= row.max_width {
        (index + 1, 0)
    } else {
        (index, column)
    }
}

fn prompt_grapheme_width(grapheme: &str) -> usize {
    if grapheme.starts_with(char::is_control) {
        0
    } else {
        display_width(grapheme)
    }
}

pub(in crate::tui) fn prompt_display_width(text: &str) -> usize {
    text.graphemes(true).map(prompt_grapheme_width).sum()
}

pub(in crate::tui) fn normalized_physical_line_count(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    let counted = text.strip_suffix('\n').unwrap_or(text);
    if counted.is_empty() {
        return 1;
    }
    counted.chars().filter(|ch| *ch == '\n').count() + 1
}

pub(in crate::tui) fn composer_cursor_for_click(
    prompt: &str,
    viewport: &ComposerPromptViewport,
    viewport_row: usize,
    column: usize,
) -> usize {
    if viewport.row_ranges.is_empty() {
        return prompt.len();
    }
    let clamped_row = viewport_row.min(viewport.row_ranges.len().saturating_sub(1));
    let row_index = if viewport.row_ranges[clamped_row].is_some() {
        clamped_row
    } else {
        viewport
            .row_ranges
            .iter()
            .enumerate()
            .filter_map(|(index, range)| range.map(|_| index))
            .min_by_key(|index| index.abs_diff(viewport_row))
            .unwrap_or(viewport.cursor_row)
    };
    let Some((start, end)) = viewport.row_ranges.get(row_index).copied().flatten() else {
        return prompt.len();
    };
    byte_index_for_display_column(prompt, start, end, column)
}

pub(in crate::tui) fn composer_cursor_for_visual_row_column(
    prompt: &str,
    visual_rows: &[ComposerVisualRow],
    row_index: usize,
    column: usize,
) -> usize {
    let Some(row) = visual_rows.get(row_index.min(visual_rows.len().saturating_sub(1))) else {
        return prompt.len();
    };
    let cursor = byte_index_for_display_column(prompt, row.start, row.end, column);
    // An out-of-viewport drag must land on the target row. Its end may
    // belong to the following row, even when the pointer is over a wide cell.
    if cursor == row.end && cursor_visual_position(visual_rows, cursor).0 > row_index {
        return row
            .text
            .grapheme_indices(true)
            .rev()
            .find(|(_, grapheme)| prompt_grapheme_width(grapheme) > 0)
            .map_or(row.start, |(offset, _)| row.start + offset);
    }
    cursor
}

pub(in crate::tui) fn composer_display_index_for_click_char(
    prompt: &str,
    viewport: &ComposerPromptViewport,
    viewport_row: usize,
    column: usize,
) -> Option<usize> {
    let (start, end) = viewport.row_ranges.get(viewport_row).copied().flatten()?;
    byte_index_for_display_character_at_column(prompt, start, end, column)
}

fn byte_index_for_display_column(
    prompt: &str,
    start: usize,
    end: usize,
    target_col: usize,
) -> usize {
    let mut col = 0;
    for (offset, grapheme) in prompt[start..end].grapheme_indices(true) {
        if target_col <= col {
            return start + offset;
        }
        col += prompt_grapheme_width(grapheme);
        if target_col <= col {
            return start + offset + grapheme.len();
        }
    }
    end
}

fn byte_index_for_display_character_at_column(
    prompt: &str,
    start: usize,
    end: usize,
    target_col: usize,
) -> Option<usize> {
    let mut col = 0usize;
    for (offset, grapheme) in prompt[start..end].grapheme_indices(true) {
        let width = prompt_grapheme_width(grapheme);
        if target_col < col.saturating_add(width.max(1)) {
            return Some(start + offset);
        }
        col = col.saturating_add(width);
    }
    None
}

pub(in crate::tui) fn composer_prompt_selection_target_for_display_index(
    model: &ComposerPromptDisplayModel,
    display_index: usize,
) -> Option<(usize, usize)> {
    if let Some(block) = model.raw_block_for_display(display_index) {
        return Some(block);
    }
    let ch = model.text[display_index..].chars().next()?;
    if !composer_core_word_char(ch) {
        return None;
    }

    let mut start = display_index;
    while let Some((previous, ch)) = model.text[..start].char_indices().last() {
        if !composer_core_word_char(ch) {
            break;
        }
        start = previous;
    }

    let mut end = display_index + ch.len_utf8();
    while end < model.text.len() {
        let Some(ch) = model.text[end..].chars().next() else {
            break;
        };
        if !composer_core_word_char(ch) {
            break;
        }
        end += ch.len_utf8();
    }

    model.raw_range_for_display_range(start, end)
}

fn composer_core_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '-')
}

pub(in crate::tui) fn clamp_to_char_boundary(value: &str, mut index: usize) -> usize {
    index = index.min(value.len());
    while index > 0 && !value.is_char_boundary(index) {
        index -= 1;
    }
    index
}

pub(in crate::tui) fn previous_char_boundary(value: &str, index: usize) -> Option<usize> {
    let index = clamp_to_char_boundary(value, index);
    value[..index].char_indices().last().map(|(index, _)| index)
}

pub(in crate::tui) fn next_char_boundary(value: &str, index: usize) -> Option<usize> {
    let index = clamp_to_char_boundary(value, index);
    value[index..]
        .chars()
        .next()
        .map(|ch| index + ch.len_utf8())
}

pub(in crate::tui) fn normalize_prompt_history(history: Vec<String>) -> Vec<String> {
    let mut normalized = Vec::new();
    for prompt in history {
        if prompt.trim().is_empty() {
            continue;
        }
        normalized.retain(|entry| entry != &prompt);
        normalized.push(prompt);
    }
    trim_prompt_history(&mut normalized);
    normalized
}

pub(in crate::tui) fn trim_prompt_history(history: &mut Vec<String>) {
    if history.len() > PROMPT_HISTORY_LIMIT {
        history.drain(..history.len() - PROMPT_HISTORY_LIMIT);
    }
}

pub(in crate::tui) fn composer_caret_visible(caret_epoch: Instant, now: Instant) -> bool {
    let elapsed = now
        .checked_duration_since(caret_epoch)
        .unwrap_or(Duration::ZERO);
    (elapsed.as_millis() / COMPOSER_CARET_BLINK_INTERVAL.as_millis()).is_multiple_of(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn syntax_ranges(prompt: &str) -> Vec<(usize, usize, ComposerSyntaxKind)> {
        composer_prompt_syntax_ranges(prompt, &[], &[], false)
            .into_iter()
            .map(|range| (range.start, range.end, range.kind))
            .collect()
    }

    fn kind_at(
        ranges: &[(usize, usize, ComposerSyntaxKind)],
        index: usize,
    ) -> Option<ComposerSyntaxKind> {
        ranges
            .iter()
            .find(|(start, end, _)| *start <= index && index < *end)
            .map(|(_, _, kind)| *kind)
    }

    fn kind_of_occurrence(
        prompt: &str,
        ranges: &[(usize, usize, ComposerSyntaxKind)],
        needle: &str,
        occurrence: usize,
    ) -> Option<ComposerSyntaxKind> {
        let index = prompt
            .match_indices(needle)
            .nth(occurrence)
            .unwrap_or_else(|| {
                panic!("missing occurrence {occurrence} of {needle:?} in {prompt:?}")
            })
            .0;
        kind_at(ranges, index)
    }

    fn assert_valid_ranges(prompt: &str, ranges: &[(usize, usize, ComposerSyntaxKind)]) {
        for &(start, end, _) in ranges {
            assert!(start < end, "{prompt:?} range {start}..{end}");
            assert!(end <= prompt.len(), "{prompt:?} range {start}..{end}");
            assert!(prompt.is_char_boundary(start), "{prompt:?} {start}");
            assert!(prompt.is_char_boundary(end), "{prompt:?} {end}");
        }
        for pair in ranges.windows(2) {
            assert!(
                pair[0].1 <= pair[1].0,
                "{prompt:?} overlapping ranges {:?} {:?}",
                pair[0],
                pair[1]
            );
        }
    }

    #[test]
    fn quote_free_for_each_prompt_highlights_values_placeholders_and_trailing_flags() {
        let prompt = "/for-each --items [auth, billing] --do Update {{item}}'s \"v1\" docs --serial --max-items 5";
        let ranges = syntax_ranges(prompt);
        assert_valid_ranges(prompt, &ranges);

        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "/for-each", 0),
            Some(ComposerSyntaxKind::Command)
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "--items", 0),
            Some(ComposerSyntaxKind::Flag)
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "auth", 0),
            Some(ComposerSyntaxKind::StringValue)
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "billing", 0),
            Some(ComposerSyntaxKind::StringValue)
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "--do", 0),
            Some(ComposerSyntaxKind::Flag)
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "Update", 0),
            Some(ComposerSyntaxKind::StringValue)
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "{{item}}", 0),
            Some(ComposerSyntaxKind::Placeholder)
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "'s \"v1\" docs", 0),
            Some(ComposerSyntaxKind::StringValue)
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "--serial", 0),
            Some(ComposerSyntaxKind::Flag)
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "--max-items", 0),
            Some(ComposerSyntaxKind::Flag)
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "5", 0),
            Some(ComposerSyntaxKind::Number)
        );
    }

    #[test]
    fn leading_depends_on_and_quote_free_values_highlight_consistently() {
        let prompt = "/for-each --depends-on 11111111-1111-1111-1111-111111111111 --from-prompt List crates --do Do {{item}}";
        let ranges = syntax_ranges(prompt);
        assert_valid_ranges(prompt, &ranges);

        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "--depends-on", 0),
            Some(ComposerSyntaxKind::Flag)
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "11111111-1111-1111-1111-111111111111", 0),
            Some(ComposerSyntaxKind::StringValue)
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "--from-prompt", 0),
            Some(ComposerSyntaxKind::Flag)
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "List crates", 0),
            Some(ComposerSyntaxKind::StringValue)
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "--do", 0),
            Some(ComposerSyntaxKind::Flag)
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "Do", 0),
            Some(ComposerSyntaxKind::StringValue)
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "{{item}}", 0),
            Some(ComposerSyntaxKind::Placeholder)
        );
    }

    #[test]
    fn already_seen_flags_inside_unquoted_prompt_values_stay_string_values() {
        let prompt = "/for-each --serial --max-items 5 --items [a] --do Handle --serial, --max-items, --from-prompt, and --do for {{item}}";
        let ranges = syntax_ranges(prompt);
        assert_valid_ranges(prompt, &ranges);

        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "--serial", 0),
            Some(ComposerSyntaxKind::Flag)
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "--serial", 1),
            Some(ComposerSyntaxKind::StringValue)
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "--max-items", 0),
            Some(ComposerSyntaxKind::Flag)
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "--max-items", 1),
            Some(ComposerSyntaxKind::StringValue)
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "--from-prompt", 0),
            Some(ComposerSyntaxKind::StringValue)
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "--do", 0),
            Some(ComposerSyntaxKind::Flag)
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "--do", 1),
            Some(ComposerSyntaxKind::StringValue)
        );
    }

    #[test]
    fn live_flag_prefixes_highlight_only_at_top_level() {
        for prefix in ["--dep", "--it", "--fr", "--d", "--ser", "--max"] {
            let prompt = format!("/for-each {prefix}");
            let ranges = syntax_ranges(&prompt);
            assert_valid_ranges(&prompt, &ranges);
            assert_eq!(
                kind_of_occurrence(&prompt, &ranges, prefix, 0),
                Some(ComposerSyntaxKind::Flag),
                "{prefix}"
            );
        }

        let partial = "/for-each --items [a] --do Do {{item}} --ser";
        let ranges = syntax_ranges(partial);
        assert_valid_ranges(partial, &ranges);
        assert_eq!(
            kind_of_occurrence(partial, &ranges, "--ser", 0),
            Some(ComposerSyntaxKind::StringValue)
        );

        let complete = "/for-each --items [a] --do Do {{item}} --serial";
        let ranges = syntax_ranges(complete);
        assert_valid_ranges(complete, &ranges);
        assert_eq!(
            kind_of_occurrence(complete, &ranges, "--serial", 0),
            Some(ComposerSyntaxKind::Flag)
        );
    }

    #[test]
    fn backticked_flags_highlight_as_string_values_unless_unmatched() {
        let inline = "/for-each --from-prompt List `--serial` forms --do Do {{item}}";
        let ranges = syntax_ranges(inline);
        assert_valid_ranges(inline, &ranges);
        assert_eq!(
            kind_of_occurrence(inline, &ranges, "--serial", 0),
            Some(ComposerSyntaxKind::StringValue)
        );
        assert_eq!(
            kind_of_occurrence(inline, &ranges, "--do", 0),
            Some(ComposerSyntaxKind::Flag)
        );
        assert_eq!(
            kind_of_occurrence(inline, &ranges, "{{item}}", 0),
            Some(ComposerSyntaxKind::Placeholder)
        );

        let fenced = "/for-each --from-prompt ```\n--serial\n```\nList crates --do Do {{item}}";
        let ranges = syntax_ranges(fenced);
        assert_valid_ranges(fenced, &ranges);
        assert_eq!(
            kind_of_occurrence(fenced, &ranges, "--serial", 0),
            Some(ComposerSyntaxKind::StringValue)
        );
        assert_eq!(
            kind_of_occurrence(fenced, &ranges, "--do", 0),
            Some(ComposerSyntaxKind::Flag)
        );

        let unmatched = "/for-each --from-prompt List ` stray --serial --do Do {{item}}";
        let ranges = syntax_ranges(unmatched);
        assert_valid_ranges(unmatched, &ranges);
        assert_eq!(
            kind_of_occurrence(unmatched, &ranges, "--serial", 0),
            Some(ComposerSyntaxKind::Flag)
        );
        assert_eq!(
            kind_of_occurrence(unmatched, &ranges, "--do", 0),
            Some(ComposerSyntaxKind::Flag)
        );
    }

    #[test]
    fn standalone_terminator_highlights_as_flag_and_rest_as_string_value() {
        let prompt = "/for-each --items [a] --do -- Fix --serial and \"quoted\" {{item}}";
        let ranges = syntax_ranges(prompt);
        assert_valid_ranges(prompt, &ranges);

        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "--do", 0),
            Some(ComposerSyntaxKind::Flag)
        );
        assert!(
            ranges
                .iter()
                .any(|&(start, end, kind)| &prompt[start..end] == "--"
                    && kind == ComposerSyntaxKind::Flag),
            "{ranges:?}"
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "--serial", 0),
            Some(ComposerSyntaxKind::StringValue)
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "\"quoted\"", 0),
            Some(ComposerSyntaxKind::StringValue)
        );
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "{{item}}", 0),
            Some(ComposerSyntaxKind::Placeholder)
        );
    }

    #[test]
    fn missing_values_before_next_flag_keep_later_flags_highlighted() {
        for (prompt, flag) in [
            ("/for-each --from-prompt  --do Do {{item}}", "--from-prompt"),
            ("/for-each --max-items  --do Do {{item}}", "--max-items"),
            ("/for-each --items  --do Do {{item}}", "--items"),
        ] {
            let ranges = syntax_ranges(prompt);
            assert_valid_ranges(prompt, &ranges);
            assert_eq!(
                kind_of_occurrence(prompt, &ranges, flag, 0),
                Some(ComposerSyntaxKind::Flag),
                "{prompt:?}"
            );
            assert_eq!(
                kind_of_occurrence(prompt, &ranges, "--do", 0),
                Some(ComposerSyntaxKind::Flag),
                "{prompt:?}"
            );
            assert_eq!(
                kind_of_occurrence(prompt, &ranges, "Do", 0),
                Some(ComposerSyntaxKind::StringValue),
                "{prompt:?}"
            );
            assert_eq!(
                kind_of_occurrence(prompt, &ranges, "{{item}}", 0),
                Some(ComposerSyntaxKind::Placeholder),
                "{prompt:?}"
            );
        }
    }

    #[test]
    fn unclosed_drafts_and_multibyte_prompts_have_valid_syntax_ranges() {
        for prompt in [
            "",
            "/",
            "/for",
            "/for-each",
            "/for-each --items [one",
            "/for-each --items [é",
            "/for-each --do 'Do {{item}}",
            "/for-each --do \"Do {{item}}",
            "/for-each --from-prompt café 日本語 🎉 “smart” --serial",
            "/for-each --do -- Fix café 🎉 {{item}}",
            "/for-each --max-items 5é --do Do {{item}}",
            "/for-each --depends-on café --do Do {{item}}",
        ] {
            let ranges = syntax_ranges(prompt);
            assert_valid_ranges(prompt, &ranges);
        }

        let prompt = "/for-each --from-prompt café 日本語 🎉 “smart” --serial";
        let ranges = syntax_ranges(prompt);
        assert_eq!(
            kind_of_occurrence(prompt, &ranges, "--serial", 0),
            Some(ComposerSyntaxKind::Flag)
        );
    }

    #[test]
    fn two_line_for_each_templates_highlight_both_lines() {
        for (prompt, source_flag, source_value, do_prefix) in [
            (
                "/for-each --items []\n--do Do {{item}}",
                "--items",
                None,
                "Do ",
            ),
            (
                "/for-each --items [auth, billing]\n--do Update {{item}}",
                "--items",
                Some("auth"),
                "Update ",
            ),
            (
                "/for-each --from-prompt \n--do Do {{item}}",
                "--from-prompt",
                None,
                "Do ",
            ),
            (
                "/for-each --from-prompt List crates\n--do Update {{item}}",
                "--from-prompt",
                Some("List crates"),
                "Update ",
            ),
        ] {
            let ranges = syntax_ranges(prompt);
            assert_valid_ranges(prompt, &ranges);
            assert_eq!(
                kind_of_occurrence(prompt, &ranges, "/for-each", 0),
                Some(ComposerSyntaxKind::Command),
                "{prompt:?}"
            );
            assert_eq!(
                kind_of_occurrence(prompt, &ranges, source_flag, 0),
                Some(ComposerSyntaxKind::Flag),
                "{prompt:?}"
            );
            if let Some(value) = source_value {
                assert_eq!(
                    kind_of_occurrence(prompt, &ranges, value, 0),
                    Some(ComposerSyntaxKind::StringValue),
                    "{prompt:?}"
                );
            }
            assert_eq!(
                kind_of_occurrence(prompt, &ranges, "--do", 0),
                Some(ComposerSyntaxKind::Flag),
                "{prompt:?}"
            );
            assert_eq!(
                kind_of_occurrence(prompt, &ranges, do_prefix, 0),
                Some(ComposerSyntaxKind::StringValue),
                "{prompt:?}"
            );
            assert_eq!(
                kind_of_occurrence(prompt, &ranges, "{{item}}", 0),
                Some(ComposerSyntaxKind::Placeholder),
                "{prompt:?}"
            );
        }
    }
}
