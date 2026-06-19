use super::deps::*;
use super::*;

const HEADLESS_CURSOR_POSITION_QUERY: &[u8] = b"\x1b[6n";
const HEADLESS_CURSOR_POSITION_RESPONSE: &[u8] = b"\x1b[1;1R";

#[derive(Debug, Default)]
pub(super) struct HeadlessTerminalQueryHandler {
    pending: Vec<u8>,
}

impl HeadlessTerminalQueryHandler {
    pub(super) fn handle_chunk<W: std::io::Write>(
        &mut self,
        chunk: &[u8],
        writer: &mut W,
    ) -> Result<Vec<u8>> {
        self.pending.extend_from_slice(chunk);
        let mut visible = Vec::with_capacity(self.pending.len());
        let mut consumed = 0;

        while consumed < self.pending.len() {
            let remaining = &self.pending[consumed..];
            if remaining.starts_with(HEADLESS_CURSOR_POSITION_QUERY) {
                writer
                    .write_all(HEADLESS_CURSOR_POSITION_RESPONSE)
                    .with_context(|| "answering terminal cursor position query")?;
                writer
                    .flush()
                    .with_context(|| "flushing terminal cursor position response")?;
                consumed += HEADLESS_CURSOR_POSITION_QUERY.len();
            } else if HEADLESS_CURSOR_POSITION_QUERY.starts_with(remaining) {
                break;
            } else {
                visible.push(self.pending[consumed]);
                consumed += 1;
            }
        }

        if consumed > 0 {
            self.pending.drain(..consumed);
        }
        Ok(visible)
    }

    pub(super) fn flush_pending(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.pending)
    }
}

pub(super) fn resize_headless_pty_if_needed(
    request: &mut HarnessRequest,
    master: &dyn MasterPty,
) -> Result<()> {
    let Some(receiver) = request.execution.terminal.terminal_resize_receiver.as_mut() else {
        return Ok(());
    };
    let terminal_size = *receiver.borrow_and_update();
    if terminal_size == request.execution.terminal.terminal_size {
        return Ok(());
    }
    request.execution.terminal.terminal_size = terminal_size;
    master
        .resize(headless_pty_size(request))
        .with_context(|| "resizing headless pty")?;
    Ok(())
}

pub(super) fn headless_pty_size(request: &HarnessRequest) -> PtySize {
    PtySize {
        rows: request.execution.terminal.terminal_size.rows.max(1),
        cols: request.execution.terminal.terminal_size.cols.max(1),
        pixel_width: 0,
        pixel_height: 0,
    }
}

pub(super) fn replay_headless_terminal_text(size: HarnessTerminalSize, bytes: &[u8]) -> String {
    let mut parser = vt100::Parser::new(size.rows.max(1), size.cols.max(1), 10_000);
    parser.process(bytes);
    normalize_terminal_screen_text(&parser.screen().contents())
}

fn normalize_terminal_screen_text(text: &str) -> String {
    text.lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

pub(super) fn normalize_plain_text(text: &str) -> String {
    let mut normalized = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            normalize_escape_sequence(&mut chars, &mut normalized);
            continue;
        }
        if ch == '^' && chars.peek() == Some(&'[') {
            chars.next();
            if chars.peek() == Some(&'[') {
                chars.next();
                normalize_csi_sequence(&mut chars, &mut normalized);
                continue;
            }
            normalized.push('^');
            normalized.push('[');
            continue;
        }
        match ch {
            '\r' | '\n' => normalized.push('\n'),
            '\t' => normalized.push('\t'),
            ch if ch.is_control() => {}
            ch => normalized.push(ch),
        }
    }
    normalized
}

fn normalize_escape_sequence<I>(chars: &mut std::iter::Peekable<I>, normalized: &mut String)
where
    I: Iterator<Item = char>,
{
    match chars.next() {
        Some('[') => normalize_csi_sequence(chars, normalized),
        Some(']' | 'P' | '^' | '_') => consume_string_control_sequence(chars),
        Some('(' | ')') => {
            chars.next();
        }
        Some(_) | None => {}
    }
}

fn normalize_csi_sequence<I>(chars: &mut I, normalized: &mut String)
where
    I: Iterator<Item = char>,
{
    let mut final_code = None;
    for code in chars.by_ref() {
        if ('\u{40}'..='\u{7e}').contains(&code) {
            final_code = Some(code);
            break;
        }
    }
    if matches!(final_code, Some('H' | 'f' | 'E' | 'F')) && !normalized.ends_with('\n') {
        normalized.push('\n');
    }
}

fn consume_string_control_sequence<I>(chars: &mut std::iter::Peekable<I>)
where
    I: Iterator<Item = char>,
{
    while let Some(ch) = chars.next() {
        if ch == '\u{7}' {
            return;
        }
        if ch == '\u{1b}' && chars.peek() == Some(&'\\') {
            chars.next();
            return;
        }
    }
}
