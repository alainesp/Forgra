use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span, Text};
use time::OffsetDateTime;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::IconMode;

pub(in crate::tui) fn composer_text_char(key: KeyEvent) -> Option<char> {
    match key.code {
        KeyCode::Char(ch)
            if !ch.is_control()
                && (!key.modifiers.contains(KeyModifiers::CONTROL)
                    || key.modifiers.contains(KeyModifiers::ALT)) =>
        {
            Some(ch)
        }
        _ => None,
    }
}

pub(in crate::tui) fn normalize_multiline_paste(text: &str) -> String {
    let mut normalized = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                normalized.push('\n');
            }
            '\n' | '\t' => normalized.push(ch),
            ch if !ch.is_control() => normalized.push(ch),
            _ => {}
        }
    }
    normalized
}

pub(in crate::tui) fn normalize_single_line_paste(text: &str) -> String {
    normalize_multiline_paste(text)
        .chars()
        .map(|ch| if ch == '\n' { ' ' } else { ch })
        .collect()
}

pub(in crate::tui) fn sanitize_plain_text(text: &str) -> String {
    sanitize_plain_text_with_skips(text, |_| {})
}

pub(in crate::tui) fn sanitize_plain_text_with_skips(
    text: &str,
    mut skip: impl FnMut(std::ops::Range<usize>),
) -> String {
    let mut sanitized = String::with_capacity(text.len());
    let mut index = 0;

    while index < text.len() {
        let rest = &text[index..];
        let ch = rest
            .chars()
            .next()
            .expect("index always points at a character boundary");

        if let Some(len) = terminal_control_sequence_len(rest) {
            skip(index..index + len);
            index += len;
            continue;
        }

        match ch {
            '\r' => {
                index += ch.len_utf8();
                if text[index..].starts_with('\n') {
                    skip(index..index + 1);
                    index += '\n'.len_utf8();
                }
                sanitized.push('\n');
            }
            '\n' | '\t' => {
                sanitized.push(ch);
                index += ch.len_utf8();
            }
            ch if ch.is_control() => {
                skip(index..index + ch.len_utf8());
                index += ch.len_utf8();
            }
            ch => {
                sanitized.push(ch);
                index += ch.len_utf8();
            }
        }
    }

    sanitized
}

fn terminal_control_sequence_len(rest: &str) -> Option<usize> {
    let ch = rest.chars().next()?;
    let after_prefix = &rest[ch.len_utf8()..];
    match ch {
        '\u{1b}' => Some(ch.len_utf8() + terminal_escape_sequence_len(after_prefix)),
        '\u{9b}' => Some(ch.len_utf8() + csi_sequence_len(after_prefix)),
        '\u{90}' | '\u{98}' | '\u{9d}' | '\u{9e}' | '\u{9f}' => {
            Some(ch.len_utf8() + string_control_sequence_len(after_prefix))
        }
        '^' => caret_escape_sequence_len(rest),
        _ => None,
    }
}

fn terminal_escape_sequence_len(rest: &str) -> usize {
    let Some((_, introducer)) = rest.char_indices().next() else {
        return 0;
    };
    let after_introducer = &rest[introducer.len_utf8()..];
    match introducer {
        '[' => introducer.len_utf8() + csi_sequence_len(after_introducer),
        ']' | 'P' | 'X' | '^' | '_' => {
            introducer.len_utf8() + string_control_sequence_len(after_introducer)
        }
        '(' | ')' | '*' | '+' | '-' | '.' | '/' => {
            introducer.len_utf8()
                + after_introducer
                    .chars()
                    .next()
                    .map(char::len_utf8)
                    .unwrap_or_default()
        }
        _ => introducer.len_utf8(),
    }
}

fn csi_sequence_len(rest: &str) -> usize {
    for (offset, ch) in rest.char_indices() {
        if is_csi_final_byte(ch) {
            return offset + ch.len_utf8();
        }
    }
    rest.len()
}

fn string_control_sequence_len(rest: &str) -> usize {
    let mut iter = rest.char_indices().peekable();
    while let Some((offset, ch)) = iter.next() {
        if ch == '\u{7}' || ch == '\u{9c}' {
            return offset + ch.len_utf8();
        }
        if ch == '\u{1b}' && iter.peek().is_some_and(|(_, next)| *next == '\\') {
            return offset + ch.len_utf8() + '\\'.len_utf8();
        }
    }
    rest.len()
}

fn caret_escape_sequence_len(rest: &str) -> Option<usize> {
    let after_prefix = rest.strip_prefix("^[[")?;
    Some("^[[".len().saturating_add(csi_sequence_len(after_prefix)))
}

fn is_csi_final_byte(ch: char) -> bool {
    ('\u{40}'..='\u{7e}').contains(&ch)
}

pub(in crate::tui) fn next_optional_index(current: Option<usize>, len: usize) -> Option<usize> {
    if len == 0 {
        None
    } else {
        Some(current.map_or(0, |index| (index + 1).min(len - 1)))
    }
}

pub(in crate::tui) fn previous_optional_index(current: Option<usize>, len: usize) -> Option<usize> {
    if len == 0 {
        None
    } else {
        Some(current.map_or(len - 1, |index| index.saturating_sub(1)))
    }
}

pub(in crate::tui) fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

pub(in crate::tui) fn soft_wrap_text(text: &Text<'static>, width: u16) -> Text<'static> {
    let mut lines = Vec::new();
    for line in &text.lines {
        lines.extend(soft_wrap_line(line, width));
    }
    if lines.is_empty() {
        Text::from("")
    } else {
        Text::from(lines)
    }
}

pub(in crate::tui) fn soft_wrap_text_with_gutter(
    text: &Text<'static>,
    width: u16,
    gutter_width: usize,
) -> Text<'static> {
    let mut lines = Vec::new();
    for line in &text.lines {
        lines.extend(soft_wrap_line_with_gutter(line, width, gutter_width));
    }
    if lines.is_empty() {
        Text::from("")
    } else {
        Text::from(lines)
    }
}

pub(in crate::tui) fn soft_wrap_line(line: &Line<'static>, width: u16) -> Vec<Line<'static>> {
    soft_wrap_with_offsets(line, width, |_| {})
}

pub(in crate::tui) fn soft_wrap_with_offsets(
    line: &Line<'static>,
    width: u16,
    record: impl FnMut(usize),
) -> Vec<Line<'static>> {
    let max_width = usize::from(width);
    if max_width == 0 {
        return vec![empty_wrapped_line(line)];
    }
    let chars = styled_wrap_chars(line);
    soft_wrap_styled_chars(&chars, max_width, line, record)
}

pub(in crate::tui) fn soft_wrap_line_with_gutter(
    line: &Line<'static>,
    width: u16,
    gutter_width: usize,
) -> Vec<Line<'static>> {
    let max_width = usize::from(width);
    if max_width == 0 {
        return vec![empty_wrapped_line(line)];
    }
    if gutter_width == 0 {
        return soft_wrap_line(line, width);
    }
    let (gutter, content) = split_line_at_display_width(line, gutter_width);
    let content_width = max_width.saturating_sub(gutter_width);
    let content_rows = soft_wrap_line(&content, content_width.min(usize::from(u16::MAX)) as u16);
    let continuation_gutter = blank_gutter_spans(&gutter, gutter_width);
    content_rows
        .into_iter()
        .enumerate()
        .map(|(index, content_row)| {
            let mut spans = if index == 0 {
                gutter.clone()
            } else {
                continuation_gutter.clone()
            };
            spans.extend(content_row.spans);
            let mut wrapped = Line::from(spans);
            wrapped.style = line.style;
            wrapped.alignment = line.alignment;
            wrapped
        })
        .collect()
}

#[derive(Clone)]
struct StyledWrapChar {
    ch: char,
    style: Style,
    width: usize,
}

fn soft_wrap_styled_chars(
    chars: &[StyledWrapChar],
    max_width: usize,
    source: &Line<'static>,
    mut record: impl FnMut(usize),
) -> Vec<Line<'static>> {
    if chars.is_empty() {
        return vec![empty_wrapped_line(source)];
    }
    let indent_len = chars
        .iter()
        .take_while(|unit| unit.ch == ' ' || unit.ch == '\t')
        .count();
    let indent_width = chars
        .iter()
        .take(indent_len)
        .map(|unit| unit.width)
        .sum::<usize>();
    let continuation_prefix = if indent_len > 0 && indent_width < max_width {
        chars[..indent_len].to_vec()
    } else {
        Vec::new()
    };
    let continuation_prefix_width = continuation_prefix
        .iter()
        .map(|unit| unit.width)
        .sum::<usize>();
    let mut rows = Vec::new();
    let mut position = 0_usize;
    let mut first_row = true;
    while position < chars.len() {
        let prefix = if first_row {
            Vec::new()
        } else {
            continuation_prefix.clone()
        };
        let prefix_width = if first_row {
            0
        } else {
            continuation_prefix_width
        };
        let mut row_width = prefix_width;
        let row_start = position;
        record(row_start);
        let mut cursor = position;
        let mut last_break = None;
        while cursor < chars.len() {
            let char_width = chars[cursor].width;
            if row_width.saturating_add(char_width) > max_width {
                if cursor == row_start {
                    cursor = cursor.saturating_add(1);
                }
                break;
            }
            row_width = row_width.saturating_add(char_width);
            cursor += 1;
            if chars[cursor.saturating_sub(1)].ch.is_whitespace() {
                last_break = Some(cursor);
            }
            if row_width == max_width {
                break;
            }
        }
        if cursor <= row_start {
            cursor = row_start.saturating_add(1).min(chars.len());
        }
        let mut row_end = cursor;
        let mut next_position = cursor;
        if cursor < chars.len()
            && let Some(break_after) = last_break.filter(|break_after| *break_after > row_start)
        {
            row_end = break_after;
            while row_end > row_start && chars[row_end - 1].ch.is_whitespace() {
                row_end -= 1;
            }
            next_position = break_after;
            while next_position < chars.len() && chars[next_position].ch.is_whitespace() {
                next_position += 1;
            }
        }
        if row_end <= row_start {
            row_end = cursor;
            next_position = cursor;
        }
        let mut row_chars = prefix;
        row_chars.extend_from_slice(&chars[row_start..row_end]);
        rows.push(line_from_styled_wrap_chars(row_chars, source));
        position = next_position;
        first_row = false;
    }
    rows
}

fn styled_wrap_chars(line: &Line<'static>) -> Vec<StyledWrapChar> {
    let mut chars = Vec::new();
    let mut column = 0_usize;
    for span in &line.spans {
        for ch in span.content.as_ref().chars() {
            let width = wrap_char_width_at(ch, column);
            chars.push(StyledWrapChar {
                ch,
                style: span.style,
                width,
            });
            column = column.saturating_add(width);
        }
    }
    chars
}

fn line_from_styled_wrap_chars(
    chars: Vec<StyledWrapChar>,
    source: &Line<'static>,
) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    for unit in chars {
        if unit.ch == '\t' {
            if let Some(last) = spans.last_mut()
                && last.style == unit.style
            {
                for _ in 0..unit.width {
                    last.content.to_mut().push(' ');
                }
            } else {
                spans.push(Span::styled(" ".repeat(unit.width), unit.style));
            }
            continue;
        }
        if let Some(last) = spans.last_mut()
            && last.style == unit.style
        {
            last.content.to_mut().push(unit.ch);
            continue;
        }
        spans.push(Span::styled(unit.ch.to_string(), unit.style));
    }
    let mut line = Line::from(spans);
    line.style = source.style;
    line.alignment = source.alignment;
    line
}

fn empty_wrapped_line(source: &Line<'static>) -> Line<'static> {
    let mut empty = Line::from(Vec::<Span<'static>>::new());
    empty.style = source.style;
    empty.alignment = source.alignment;
    empty
}

fn split_line_at_display_width(
    line: &Line<'static>,
    width: usize,
) -> (Vec<Span<'static>>, Line<'static>) {
    let mut remaining = width;
    let mut column = 0_usize;
    let mut prefix = Vec::new();
    let mut suffix = Vec::new();
    let mut in_suffix = false;
    for span in &line.spans {
        let content = span.content.as_ref();
        if in_suffix {
            suffix.push(Span::styled(content.to_owned(), span.style));
            continue;
        }
        if !content.contains('\t') {
            let span_width = content
                .chars()
                .map(|ch| wrap_char_width_at(ch, column))
                .sum::<usize>();
            if span_width <= remaining {
                remaining = remaining.saturating_sub(span_width);
                column = column.saturating_add(span_width);
                prefix.push(Span::styled(content.to_owned(), span.style));
                continue;
            }
        }
        let mut prefix_text = String::new();
        let mut suffix_text = String::new();
        for ch in content.chars() {
            let char_width = wrap_char_width_at(ch, column);
            if in_suffix {
                suffix_text.push(ch);
            } else if char_width <= remaining {
                if ch == '\t' {
                    for _ in 0..char_width {
                        prefix_text.push(' ');
                    }
                } else {
                    prefix_text.push(ch);
                }
                remaining -= char_width;
                column = column.saturating_add(char_width);
            } else if ch == '\t' && remaining > 0 {
                for _ in 0..remaining {
                    prefix_text.push(' ');
                }
                let overflow = char_width.saturating_sub(remaining);
                column = column.saturating_add(remaining);
                remaining = 0;
                for _ in 0..overflow {
                    suffix_text.push(' ');
                }
                in_suffix = true;
            } else {
                suffix_text.push(ch);
                in_suffix = true;
            }
        }
        if !prefix_text.is_empty() {
            prefix.push(Span::styled(prefix_text, span.style));
        }
        if !suffix_text.is_empty() {
            suffix.push(Span::styled(suffix_text, span.style));
        }
    }

    if remaining > 0 {
        let style = prefix.last().map_or(Style::default(), |span| span.style);
        prefix.push(Span::styled(" ".repeat(remaining), style));
    }
    let mut suffix_line = Line::from(suffix);
    suffix_line.style = line.style;
    suffix_line.alignment = line.alignment;
    (prefix, suffix_line)
}

fn blank_gutter_spans(gutter: &[Span<'static>], width: usize) -> Vec<Span<'static>> {
    let style = gutter.first().map_or(Style::default(), |span| span.style);
    vec![Span::styled(" ".repeat(width), style)]
}

const TAB_STOP_WIDTH: usize = 4;

fn tab_stop_spaces(column: usize) -> usize {
    TAB_STOP_WIDTH - (column % TAB_STOP_WIDTH)
}

fn wrap_char_width_at(ch: char, column: usize) -> usize {
    if ch == '\t' {
        tab_stop_spaces(column)
    } else {
        UnicodeWidthChar::width(ch).unwrap_or(0)
    }
}

pub(in crate::tui) fn format_byte_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit_index = 0;
    while value >= 1024.0 && unit_index < UNITS.len() - 1 {
        value /= 1024.0;
        unit_index += 1;
    }
    format!("{value:.1} {}", UNITS[unit_index])
}

#[cfg(test)]
thread_local! {
    static RUNNING_STATUS_FRAME_OVERRIDE: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(super) struct RunningStatusFrameOverride {
    previous: Option<usize>,
}

#[cfg(test)]
pub(super) fn override_tui_running_status_frame(frame: usize) -> RunningStatusFrameOverride {
    let previous = RUNNING_STATUS_FRAME_OVERRIDE.with(|slot| slot.replace(Some(frame % 4)));
    RunningStatusFrameOverride { previous }
}

#[cfg(test)]
impl Drop for RunningStatusFrameOverride {
    fn drop(&mut self) {
        RUNNING_STATUS_FRAME_OVERRIDE.with(|slot| slot.set(self.previous));
    }
}

pub(super) fn tui_running_status_frame() -> usize {
    #[cfg(test)]
    if let Some(frame) = RUNNING_STATUS_FRAME_OVERRIDE.with(std::cell::Cell::get) {
        return frame;
    }
    let nanos = OffsetDateTime::now_utc()
        .unix_timestamp_nanos()
        .unsigned_abs();
    ((nanos / 250_000_000) % 4) as usize
}

pub(super) fn tui_success_status_icon(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Ascii => "+",
        IconMode::Unicode => "✓",
        IconMode::Nerd => "",
    }
}

pub(super) fn tui_running_status_icon(mode: IconMode, frame: usize) -> &'static str {
    const ASCII: [&str; 4] = ["-", "\\", "|", "/"];
    const UNICODE: [&str; 4] = ["◐", "◓", "◑", "◒"];
    match mode {
        IconMode::Ascii => ASCII[frame % ASCII.len()],
        IconMode::Unicode | IconMode::Nerd => UNICODE[frame % UNICODE.len()],
    }
}

pub(super) fn tui_unexecuted_step_style() -> Style {
    Style::default().fg(Color::DarkGray)
}

pub(super) fn tui_failure_status_icon(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Ascii | IconMode::Unicode => "!",
        IconMode::Nerd => "",
    }
}

pub(super) fn tui_command_failure_icon(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Ascii => "x",
        IconMode::Unicode => "✗",
        IconMode::Nerd => tui_failure_status_icon(mode),
    }
}

pub(in crate::tui) fn wrap_display_columns(text: &str, width: usize) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    if width == 0 {
        return vec![String::new()];
    }

    let mut lines = Vec::new();
    for source_line in text.lines() {
        let mut remaining = source_line.trim();
        while !remaining.is_empty() && display_width(remaining) > width {
            let mut current_width: usize = 0;
            let mut end = 0;
            let mut last_break = None;
            for (byte_index, ch) in remaining.char_indices() {
                let next_width = current_width.saturating_add(char_display_width(ch));
                if next_width > width {
                    break;
                }
                current_width = next_width;
                end = byte_index + ch.len_utf8();
                if ch.is_whitespace() {
                    last_break = Some(byte_index);
                }
            }

            let split = last_break.filter(|index| *index > 0).unwrap_or(end);
            if split == 0 {
                break;
            }
            let line = remaining[..split].trim_end();
            if !line.is_empty() {
                lines.push(line.to_owned());
            }
            remaining = remaining[split..].trim_start();
        }
        if !remaining.is_empty() || lines.is_empty() {
            lines.push(remaining.to_owned());
        }
    }

    lines
}

pub(in crate::tui) fn char_display_width(ch: char) -> usize {
    let mut buffer = [0; 4];
    display_width(ch.encode_utf8(&mut buffer))
}

pub(in crate::tui) fn pad_display_width(text: &str, width: usize) -> String {
    let mut value = text.to_owned();
    let padding = width.saturating_sub(display_width(text));
    if padding > 0 {
        value.push_str(&" ".repeat(padding));
    }
    value
}

pub(in crate::tui) fn truncate_display_width(text: &str, max_width: usize) -> String {
    truncate_display_width_with_ellipsis(text, max_width, "…")
}

pub(in crate::tui) fn truncate_display_width_ascii(text: &str, max_width: usize) -> String {
    truncate_display_width_with_ellipsis(text, max_width, "...")
}

fn truncate_display_width_with_ellipsis(text: &str, max_width: usize, ellipsis: &str) -> String {
    if display_width(text) <= max_width {
        return text.to_owned();
    }
    if max_width == 0 {
        return String::new();
    }
    let ellipsis_width = display_width(ellipsis);
    if max_width <= ellipsis_width {
        return ellipsis.chars().take(max_width).collect();
    }

    let target_width = max_width.saturating_sub(ellipsis_width);
    let mut truncated = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let char_width = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + char_width > target_width {
            break;
        }
        truncated.push(ch);
        used += char_width;
    }
    truncated.push_str(ellipsis);
    truncated
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_plain_text_strips_terminal_control_sequences() {
        assert_eq!(
            sanitize_plain_text(
                "ready \u{1b}[31mred\u{1b}[0m \u{1b}]0;title\u{7}done \u{1b}P1;2|payload\u{1b}\\ok \u{9b}2Kclear \u{9d}0;hidden\u{9c}tail ^[[2Kright"
            ),
            "ready red done ok clear tail right"
        );
    }

    #[test]
    fn sanitize_plain_text_preserves_bare_terminal_looking_text() {
        let text = "left;40H [1;40H ?2004h [?25l 40H";

        assert_eq!(sanitize_plain_text(text), text);
    }

    #[test]
    fn sanitize_plain_text_strips_raw_controls_but_preserves_text_whitespace() {
        assert_eq!(
            sanitize_plain_text("alpha\x00 beta\tgamma\r\ndelta\nomega\x08"),
            "alpha beta\tgamma\ndelta\nomega"
        );
    }

    fn wrapped_text(row: &Line<'static>) -> String {
        row.spans.iter().map(|span| span.content.as_ref()).collect()
    }

    fn wrap_text(line: &Line<'static>, width: u16) -> Vec<String> {
        soft_wrap_line(line, width)
            .into_iter()
            .map(|row| wrapped_text(&row))
            .collect()
    }

    #[test]
    fn soft_wrap_expands_tabs_to_four_column_stops() {
        for (source, expected) in [
            ("\tx", "    x"),
            ("\t\tx", "        x"),
            ("\t  x", "      x"),
            ("  \tx", "    x"),
            ("a\tb", "a   b"),
            ("ab\tc", "ab  c"),
            ("abc\td", "abc d"),
            ("abcd\te", "abcd    e"),
            ("界\tx", "界  x"),
        ] {
            let rows = wrap_text(&Line::from(source), 40);
            assert_eq!(rows, [expected], "{source:?}");
            assert!(rows.iter().all(|row| !row.contains('\t')), "{source:?}");
        }

        let styled = Line::from(vec![
            Span::styled("#define ", Style::default().fg(Color::Yellow)),
            Span::styled("DCC_MAX_KEY_LENGHT", Style::default().fg(Color::Cyan)),
            Span::styled("\t27", Style::default().fg(Color::White)),
        ]);
        let rows = soft_wrap_line(&styled, 60);
        let text = wrapped_text(&rows[0]);
        assert_eq!(text, "#define DCC_MAX_KEY_LENGHT  27");
        assert_eq!(
            UnicodeWidthStr::width(&text[..text.find("27").unwrap()]),
            28
        );
        assert!(
            rows.iter()
                .all(|row| { row.spans.iter().all(|span| !span.content.contains('\t')) })
        );
    }

    #[test]
    fn soft_wrap_aligns_inline_tabs_across_styled_spans() {
        let lines = [
            "#define DCC_MAX_KEY_LENGHT\t27",
            "#define BINARY_SIZE\t\t\t16",
            "#define SALT_SIZE\t\t\t(11*4)",
        ];
        let mut value_columns = Vec::new();
        for source in lines {
            let (directive, rest) = source.split_at("#define ".len());
            let (name, tail) = rest.split_once('\t').unwrap();
            let extra_tabs = tail.chars().take_while(|ch| *ch == '\t').count();
            let value = &tail[extra_tabs..];
            let line = Line::from(vec![
                Span::styled(directive, Style::default().fg(Color::Magenta)),
                Span::styled(name, Style::default().fg(Color::Cyan)),
                Span::styled("\t".repeat(extra_tabs + 1), Style::default()),
                Span::styled(value, Style::default().fg(Color::Green)),
            ]);
            let rows = soft_wrap_line(&line, 80);
            assert_eq!(rows.len(), 1, "{source}");
            let text = wrapped_text(&rows[0]);
            assert!(!text.contains('\t'), "{source:?} -> {text:?}");
            value_columns.push(UnicodeWidthStr::width(&text[..text.find(value).unwrap()]));
        }
        assert_eq!(value_columns, [28, 28, 28]);
    }

    #[test]
    fn soft_wrap_with_offsets_records_source_character_offsets_for_tabs() {
        let line = Line::from(vec![
            Span::styled("\t", Style::default()),
            Span::styled("abcdefghijkl", Style::default().fg(Color::Green)),
        ]);
        let mut starts = Vec::new();
        let rows = soft_wrap_with_offsets(&line, 8, |offset| starts.push(offset));
        let texts = rows.iter().map(wrapped_text).collect::<Vec<_>>();

        assert_eq!(texts, ["    abcd", "    efgh", "    ijkl"]);
        assert_eq!(starts, [0, 5, 9]);
        assert!(texts.iter().all(|row| !row.contains('\t')));
    }

    #[test]
    fn soft_wrap_with_gutter_exposes_tab_indentation_and_continuation_indent() {
        let line = Line::from(vec![
            Span::styled("1 ", Style::default().fg(Color::DarkGray)),
            Span::styled("\tabcdefghij", Style::default().fg(Color::Green)),
        ]);
        let rows = soft_wrap_line_with_gutter(&line, 10, 2);
        let texts = rows.iter().map(wrapped_text).collect::<Vec<_>>();

        assert_eq!(texts, ["1     abcd", "      efgh", "      ij"]);
        assert!(texts.iter().all(|row| !row.contains('\t')));
        assert!(rows[1].spans[0].content.starts_with("  "));
        assert_ne!(rows[1].spans[0].style, Style::default().fg(Color::Green));
    }

    #[test]
    fn soft_wrap_with_gutter_expands_tabs_inside_gutter_prefix() {
        let line = Line::from(vec![Span::raw("\tfoo")]);
        let rows = soft_wrap_line_with_gutter(&line, 10, 4);
        let texts = rows.iter().map(wrapped_text).collect::<Vec<_>>();
        assert_eq!(texts, ["    foo"]);
        assert!(texts.iter().all(|row| !row.contains('\t')));

        let overflow = soft_wrap_line_with_gutter(&line, 10, 2);
        let overflow_texts = overflow.iter().map(wrapped_text).collect::<Vec<_>>();
        assert_eq!(overflow_texts, ["    foo"]);
        assert!(overflow_texts.iter().all(|row| !row.contains('\t')));
    }

    #[test]
    fn soft_wrap_narrow_panes_never_emit_raw_tabs_or_loop() {
        for width in [0_u16, 1, 2, 3, 4, 5] {
            for source in ["\tfoo", "a\tb", "\t\t", "\t", "  \tx", "\t\tx y\tz"] {
                let rows = soft_wrap_line(&Line::from(source), width);
                assert!(!rows.is_empty(), "{source:?} at width {width}");
                for row in rows {
                    let text = wrapped_text(&row);
                    assert!(
                        !text.contains('\t'),
                        "raw tab leaked for {source:?} at width {width}: {text:?}"
                    );
                }
            }
            let gutter_line = Line::from(vec![Span::raw("1 "), Span::raw("\tfoo")]);
            for row in soft_wrap_line_with_gutter(&gutter_line, width, 2) {
                let text = wrapped_text(&row);
                assert!(
                    !text.contains('\t'),
                    "raw tab leaked from gutter for width {width}: {text:?}"
                );
            }
        }
    }
}
