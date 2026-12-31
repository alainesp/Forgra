use std::borrow::Cow;
use std::collections::HashSet;

use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag, TagEnd};

use super::renderer::markdown_options;

/// Parser-only shadow source produced by fence recovery.
///
/// The shadow has exactly the same byte length and line layout as the
/// original source; only the fence characters of accepted outer openers
/// (and their intended closers) are replaced with the other fence
/// character. Parser ranges over the shadow therefore map directly onto
/// the original source, which stays authoritative for display and copy.
#[derive(Debug)]
pub(super) struct RecoveredSource<'a> {
    pub(super) source: Cow<'a, str>,
    /// Source-line indices of accepted outer blocks with no intended
    /// closing fence. Their last line is content even when it looks like
    /// a bare fence, which the generic whole-block copy path in
    /// `layout.rs` would otherwise mistake for a closer.
    pub(super) unclosed_starts: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    BlockQuote,
    List { offset: usize },
}

#[derive(Debug, Clone, Copy)]
struct FenceLine {
    ch: u8,
    len: usize,
    info_empty: bool,
    start_in_line: usize,
    /// Only spaces follow the run, so pulldown-cmark recognizes the
    /// line as a closing fence (it does not accept a trailing tab).
    closeable: bool,
}

#[derive(Debug, Clone, Copy)]
struct SrcLine<'a> {
    start: usize,
    core: &'a str,
}

fn next_tab(col: usize) -> usize {
    (col / 4 + 1) * 4
}

fn advance_indent(bytes: &[u8], mut idx: usize, mut col: usize) -> (usize, usize) {
    while idx < bytes.len() && matches!(bytes[idx], b' ' | b'\t') {
        col = if bytes[idx] == b'\t' {
            next_tab(col)
        } else {
            col + 1
        };
        idx += 1;
    }
    (idx, col)
}

/// Consume indent up to three columns past `start_col`.
fn advance_indent_upto(
    bytes: &[u8],
    mut idx: usize,
    mut col: usize,
    start_col: usize,
) -> (usize, usize) {
    while idx < bytes.len() && matches!(bytes[idx], b' ' | b'\t') {
        let next = if bytes[idx] == b'\t' {
            next_tab(col)
        } else {
            col + 1
        };
        if next > start_col + 3 {
            break;
        }
        idx += 1;
        col = next;
    }
    (idx, col)
}

/// Parse a fence line at the candidate block's container level.
///
/// Returns the fence run details when the line, after the container
/// prefix shared with the outer opener and at most three columns of
/// fence indentation, is a run of at least three backticks or tildes.
fn fence_at_level(line: &str, levels: &[Level]) -> Option<FenceLine> {
    let bytes = line.as_bytes();
    let mut idx = 0;
    let mut col = 0;
    for level in levels {
        match *level {
            Level::BlockQuote => {
                let start_col = col;
                (idx, col) = advance_indent_upto(bytes, idx, col, start_col);
                if bytes.get(idx) != Some(&b'>') {
                    return None;
                }
                idx += 1;
                col += 1;
                if matches!(bytes.get(idx), Some(b' ')) {
                    idx += 1;
                    col += 1;
                } else if matches!(bytes.get(idx), Some(b'\t')) {
                    idx += 1;
                    col = next_tab(col);
                }
            }
            Level::List { offset } => {
                let target = col + offset;
                while col < target {
                    match bytes.get(idx) {
                        Some(b' ') => {
                            idx += 1;
                            col += 1;
                        }
                        Some(b'\t') => {
                            idx += 1;
                            col = next_tab(col);
                        }
                        _ => return None,
                    }
                }
            }
        }
    }
    let content_col = col;
    (idx, _) = advance_indent_upto(bytes, idx, col, content_col);
    let ch = *bytes.get(idx)?;
    if ch != b'`' && ch != b'~' {
        return None;
    }
    let mut len = 0;
    while bytes.get(idx + len) == Some(&ch) {
        len += 1;
    }
    if len < 3 {
        return None;
    }
    let rest = &line[idx + len..];
    // A backtick fence whose info string contains a backtick is not a
    // fence at all in CommonMark; tilde fences have no such restriction
    // in pulldown-cmark.
    if ch == b'`' && rest.contains('`') {
        return None;
    }
    let info_empty = rest
        .trim_matches(|c: char| c == ' ' || c == '\t' || c == '\r')
        .is_empty();
    Some(FenceLine {
        ch,
        len,
        info_empty,
        start_in_line: idx,
        closeable: rest.bytes().all(|b| b == b' '),
    })
}

/// Derive the container levels from the text preceding an opening fence
/// on its source line (list markers, blockquote markers, and indent).
/// Also returns the column after the last parsed container and the
/// column of the fence itself.
fn levels_from_prefix(prefix: &str) -> Option<(Vec<Level>, usize, usize)> {
    let bytes = prefix.as_bytes();
    let mut levels = Vec::new();
    let mut idx = 0;
    let mut col = 0;
    let mut level_start = 0;
    while idx < bytes.len() {
        (idx, col) = advance_indent(bytes, idx, col);
        if idx >= bytes.len() {
            break;
        }
        if col > level_start + 3 {
            return None;
        }
        let b = bytes[idx];
        if b == b'>' {
            levels.push(Level::BlockQuote);
            idx += 1;
            col += 1;
            if matches!(bytes.get(idx), Some(b' ')) {
                idx += 1;
                col += 1;
            } else if matches!(bytes.get(idx), Some(b'\t')) {
                idx += 1;
                col = next_tab(col);
            }
            level_start = col;
            continue;
        }
        let marker_len = if b.is_ascii_digit() {
            let mut j = idx;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j < bytes.len() && matches!(bytes[j], b'.' | b')') {
                j + 1 - idx
            } else {
                return None;
            }
        } else if matches!(b, b'-' | b'+' | b'*') {
            1
        } else {
            return None;
        };
        idx += marker_len;
        col += marker_len;
        let marker_end_col = col;
        let follow_start_idx = idx;
        let follow_start_col = col;
        let (_, follow_end_col) = advance_indent(bytes, idx, col);
        let follow_width = follow_end_col - marker_end_col;
        if follow_width == 0 {
            return None;
        }
        // CommonMark caps the content column at marker plus one space
        // when five or more columns follow the marker; the remaining
        // indent then belongs to the nested content.
        let content_col = if follow_width >= 5 {
            marker_end_col + 1
        } else {
            follow_end_col
        };
        levels.push(Level::List {
            offset: content_col - level_start,
        });
        idx = follow_start_idx;
        col = follow_start_col;
        while col < content_col && idx < bytes.len() {
            match bytes[idx] {
                b' ' => {
                    idx += 1;
                    col += 1;
                }
                b'\t' => {
                    idx += 1;
                    col = next_tab(col);
                }
                _ => break,
            }
        }
        level_start = col;
    }
    Some((levels, level_start, col))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Container {
    BlockQuote,
    List,
}

impl From<Level> for Container {
    fn from(level: Level) -> Self {
        match level {
            Level::BlockQuote => Container::BlockQuote,
            Level::List { .. } => Container::List,
        }
    }
}

/// Combine the markers parsed from the opener line with the container
/// stack enclosing the block in the candidate parse. A list marker is
/// absent when the opener sits on its own continuation line; the
/// indent on that line stands in for the missing levels, so the first
/// missing level takes the remaining indent to the fence.
fn levels_for_candidate(prefix: &str, containers: &[Container]) -> Option<Vec<Level>> {
    let (parsed, after_col, fence_col) = levels_from_prefix(prefix)?;
    let mut levels: Vec<Level> = Vec::new();
    let mut parsed_iter = parsed.into_iter().peekable();
    let mut first_missing: Option<usize> = None;
    for container in containers {
        if parsed_iter
            .peek()
            .is_some_and(|level| Container::from(*level) == *container)
        {
            levels.push(parsed_iter.next().unwrap());
        } else if *container == Container::List {
            if first_missing.is_none() {
                first_missing = Some(levels.len());
            }
            levels.push(Level::List { offset: 0 });
        } else {
            return None;
        }
    }
    if parsed_iter.next().is_some() {
        return None;
    }
    if let Some(index) = first_missing {
        let remaining = fence_col.saturating_sub(after_col);
        if let Level::List { offset } = &mut levels[index] {
            *offset = remaining;
        }
    }
    Some(levels)
}

struct Walk {
    intended_close: Option<(usize, FenceLine)>,
    protected: bool,
}

/// Walk lines after the outer opener, pairing labeled inner blocks
/// immediately from the available text.
fn walk_inner(
    lines: &[SrcLine<'_>],
    opener_idx: usize,
    outer_ch: u8,
    outer_len: usize,
    levels: &[Level],
) -> Walk {
    let mut inner: Option<(u8, usize)> = None;
    let mut protected = false;
    for (line_idx, line) in lines.iter().enumerate().skip(opener_idx + 1) {
        let Some(fence) = fence_at_level(line.core, levels) else {
            continue;
        };
        let would_close_outer = fence.info_empty && fence.ch == outer_ch && fence.len >= outer_len;
        if let Some((inner_ch, inner_len)) = inner {
            protected |= would_close_outer;
            if fence.info_empty && fence.ch == inner_ch && fence.len >= inner_len {
                inner = None;
            }
        } else if would_close_outer {
            return Walk {
                intended_close: Some((line_idx, fence)),
                protected,
            };
        } else if !fence.info_empty {
            inner = Some((fence.ch, fence.len));
        }
    }
    Walk {
        intended_close: None,
        protected,
    }
}

fn is_markdown_token(token: Option<&str>) -> bool {
    token.is_some_and(|token| {
        token.eq_ignore_ascii_case("markdown") || token.eq_ignore_ascii_case("md")
    })
}

/// Starts of fenced blocks with a `markdown`/`md` info token in a
/// normal parse of `source`, with the blockquote/list container stack
/// enclosing each one. Fence-looking text inside another block never
/// produces a candidate.
fn source_might_contain_markdown_fence(source: &str) -> bool {
    for line in source.lines() {
        let bytes = line.as_bytes();
        let mut index = 0;
        while index < bytes.len() {
            let ch = bytes[index];
            if ch != b'`' && ch != b'~' {
                index += 1;
                continue;
            }
            let run_start = index;
            while index < bytes.len() && bytes[index] == ch {
                index += 1;
            }
            if index - run_start < 3 {
                continue;
            }
            let rest = line[index..].trim_start();
            if let Some(token) = rest.split_whitespace().next()
                && is_markdown_token(Some(token))
            {
                return true;
            }
        }
    }
    false
}

fn find_candidates(source: &str) -> Vec<(usize, Vec<Container>)> {
    let mut candidates = Vec::new();
    let mut containers: Vec<Container> = Vec::new();
    let pop = |containers: &mut Vec<Container>, kind: Container| {
        if let Some(index) = containers.iter().rposition(|c| *c == kind) {
            containers.remove(index);
        }
    };
    for (event, range) in Parser::new_ext(source, markdown_options()).into_offset_iter() {
        match &event {
            Event::Start(Tag::BlockQuote(_)) => containers.push(Container::BlockQuote),
            Event::End(TagEnd::BlockQuote(_)) => pop(&mut containers, Container::BlockQuote),
            Event::Start(Tag::Item) => containers.push(Container::List),
            Event::End(TagEnd::Item) => pop(&mut containers, Container::List),
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info)))
                if is_markdown_token(info.split_whitespace().next()) =>
            {
                candidates.push((range.start, containers.clone()));
            }
            _ => {}
        }
    }
    candidates
}

pub(super) fn recover_nested_fences(source: &str) -> RecoveredSource<'_> {
    let borrowed = || RecoveredSource {
        source: Cow::Borrowed(source),
        unclosed_starts: Vec::new(),
    };
    if !source.contains("```") && !source.contains("~~~") {
        return borrowed();
    }
    if !source_might_contain_markdown_fence(source) {
        return borrowed();
    }
    let mut lines: Vec<SrcLine<'_>> = Vec::new();
    let mut start = 0;
    for chunk in source.split_inclusive('\n') {
        let core = chunk.strip_suffix('\n').unwrap_or(chunk);
        let core = core.strip_suffix('\r').unwrap_or(core);
        lines.push(SrcLine { start, core });
        start += chunk.len();
    }
    let line_starts: Vec<usize> = lines.iter().map(|line| line.start).collect();

    let mut unclosed_starts: Vec<usize> = Vec::new();
    let mut accepted_starts: HashSet<usize> = HashSet::new();
    let mut shadow: Option<String> = None;
    // One pass repairs every candidate visible in the current text.
    // Accepting a repair can expose a later outer block that the
    // broken parse hid inside a neighbouring block, so repeat on the
    // shadow until a pass accepts nothing new. Each accepting pass
    // adds at least one new opener start, so this terminates.
    loop {
        let current: &str = shadow.as_deref().unwrap_or(source);
        let candidates = find_candidates(current);
        if candidates.is_empty() {
            break;
        }
        let mut replacements: Vec<(usize, usize, u8)> = Vec::new();
        let mut covered_until = 0usize;
        for (cand_start, containers) in candidates {
            if accepted_starts.contains(&cand_start) || cand_start < covered_until {
                continue;
            }
            let opener_idx = match line_starts.binary_search(&cand_start) {
                Ok(index) => index,
                Err(index) => index.saturating_sub(1),
            };
            let Some(opener_line) = lines.get(opener_idx) else {
                continue;
            };
            let Some(rel) = cand_start.checked_sub(opener_line.start) else {
                continue;
            };
            let bytes = opener_line.core.as_bytes();
            let Some(&outer_ch) = bytes.get(rel) else {
                continue;
            };
            if outer_ch != b'`' && outer_ch != b'~' {
                continue;
            }
            let mut outer_len = 0;
            while bytes.get(rel + outer_len) == Some(&outer_ch) {
                outer_len += 1;
            }
            if outer_len < 3 {
                continue;
            }
            let info_rest = &opener_line.core[rel + outer_len..];
            if !is_markdown_token(info_rest.split_whitespace().next()) {
                continue;
            }
            let Some(levels) = levels_for_candidate(&opener_line.core[..rel], &containers) else {
                continue;
            };
            let walk = walk_inner(&lines, opener_idx, outer_ch, outer_len, &levels);
            if !walk.protected {
                continue;
            }
            let alt_ch = if outer_ch == b'`' { b'~' } else { b'`' };
            if alt_ch == b'`' && info_rest.contains('`') {
                continue;
            }
            if walk
                .intended_close
                .is_some_and(|(_, fence)| !fence.closeable)
            {
                continue;
            }
            let covered_end = walk
                .intended_close
                .map_or(lines.len(), |(close_idx, _)| close_idx);
            let collision = lines[opener_idx + 1..covered_end].iter().any(|line| {
                fence_at_level(line.core, &levels).is_some_and(|fence| {
                    fence.info_empty && fence.ch == alt_ch && fence.len >= outer_len
                })
            });
            if collision {
                continue;
            }
            replacements.push((cand_start, outer_len, alt_ch));
            accepted_starts.insert(cand_start);
            if let Some((close_idx, close_fence)) = walk.intended_close {
                let close_start = lines[close_idx].start + close_fence.start_in_line;
                replacements.push((close_start, close_fence.len, alt_ch));
                covered_until = lines
                    .get(close_idx + 1)
                    .map_or(source.len(), |line| line.start);
            } else {
                unclosed_starts.push(opener_idx);
                covered_until = source.len();
            }
        }
        if replacements.is_empty() {
            break;
        }
        let mut bytes = shadow.as_deref().unwrap_or(source).as_bytes().to_vec();
        for (start, len, alt_ch) in replacements {
            for byte in bytes[start..start + len].iter_mut() {
                *byte = alt_ch;
            }
        }
        match String::from_utf8(bytes) {
            Ok(updated) => shadow = Some(updated),
            Err(_) => break,
        }
    }

    match shadow {
        Some(shadow) => RecoveredSource {
            source: Cow::Owned(shadow),
            unclosed_starts,
        },
        None => borrowed(),
    }
}
