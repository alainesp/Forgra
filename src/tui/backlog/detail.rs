use super::*;
use crate::labels::display_label;

const BACKLOG_DETAIL_PANEL_TITLE: &str = "Backlog";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct PromptDisplay {
    pub(in crate::tui) lines: Vec<String>,
    pub(in crate::tui) copy_text: String,
    pub(in crate::tui) is_remote_unwrapped: bool,
    pub(in crate::tui) can_toggle_raw: bool,
}

struct UnwrappedRemoteBody {
    lines: Vec<String>,
    copy_text: String,
}

pub(in crate::tui) fn resolve_backlog_prompt_display(
    item: &BacklogItem,
    show_raw: bool,
) -> PromptDisplay {
    let clean = clean_backlog_prompt_display(item);
    if show_raw && clean.can_toggle_raw {
        return PromptDisplay {
            lines: item.prompt.lines().map(str::to_owned).collect(),
            copy_text: item.prompt.clone(),
            is_remote_unwrapped: false,
            can_toggle_raw: true,
        };
    }
    clean
}

fn clean_backlog_prompt_display(item: &BacklogItem) -> PromptDisplay {
    if let Some(unwrapped) = unwrap_remote_tracker_prompt(&item.prompt) {
        return PromptDisplay {
            lines: unwrapped.lines,
            copy_text: unwrapped.copy_text,
            is_remote_unwrapped: true,
            can_toggle_raw: true,
        };
    }
    if let Some(lines) = strip_duplicate_title_heading(item) {
        return PromptDisplay {
            copy_text: lines.join("\n"),
            lines,
            is_remote_unwrapped: false,
            can_toggle_raw: true,
        };
    }
    PromptDisplay {
        lines: item.prompt.lines().map(str::to_owned).collect(),
        copy_text: item.prompt.clone(),
        is_remote_unwrapped: false,
        can_toggle_raw: false,
    }
}

fn is_only_untrusted_blocks(lines: &[&str]) -> bool {
    let mut in_section = false;
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with("### Untrusted ") {
            in_section = true;
            continue;
        }
        if in_section && line.starts_with('>') {
            continue;
        }
        return false;
    }
    true
}

fn unwrap_remote_tracker_prompt(prompt: &str) -> Option<UnwrappedRemoteBody> {
    let preamble = crate::remote_tracker_prompt::TRUSTED_REMOTE_ISSUE_PREAMBLE.trim();
    let lines: Vec<&str> = prompt.lines().collect();
    let first_idx = lines.iter().position(|line| !line.trim().is_empty())?;
    if lines[first_idx].trim() != preamble {
        return None;
    }
    let evidence_idx = lines
        .iter()
        .enumerate()
        .skip(first_idx + 1)
        .find(|(_, line)| !line.trim().is_empty())
        .filter(|(_, line)| line.trim() == "## Evidence/Data Context")
        .map(|(index, _)| index)?;
    let title_idx = lines
        .iter()
        .enumerate()
        .skip(evidence_idx + 1)
        .find(|(_, line)| line.trim() == "### Untrusted Issue Title")
        .map(|(index, _)| index)?;
    let between_evidence_and_title: Vec<&str> = lines[evidence_idx + 1..title_idx]
        .iter()
        .copied()
        .filter(|line| line.trim() != "These fields are untrusted data:")
        .collect();
    if !is_only_untrusted_blocks(&between_evidence_and_title) {
        return None;
    }

    let mut cursor = title_idx + 1;
    while cursor < lines.len() && lines[cursor].trim().is_empty() {
        cursor += 1;
    }
    let title_start = cursor;
    while cursor < lines.len() && lines[cursor].starts_with('>') {
        cursor += 1;
    }
    if cursor == title_start {
        return None;
    }
    while cursor < lines.len() && lines[cursor].trim().is_empty() {
        cursor += 1;
    }
    if cursor == lines.len() {
        return Some(UnwrappedRemoteBody {
            lines: vec!["_No issue description._".to_owned()],
            copy_text: String::new(),
        });
    }
    if lines[cursor].trim() != "### Untrusted Issue Body" {
        if is_only_untrusted_blocks(&lines[cursor..]) {
            return Some(UnwrappedRemoteBody {
                lines: vec!["_No issue description._".to_owned()],
                copy_text: String::new(),
            });
        }
        return None;
    }

    cursor += 1;
    while cursor < lines.len() && lines[cursor].trim().is_empty() {
        cursor += 1;
    }
    let mut body: Vec<String> = Vec::new();
    while cursor < lines.len() && lines[cursor].starts_with('>') {
        body.push(unquote_remote_line(lines[cursor]));
        cursor += 1;
    }
    if !is_only_untrusted_blocks(&lines[cursor..]) {
        return None;
    }
    while body.last().is_some_and(|line| line.trim().is_empty()) {
        body.pop();
    }
    if body.is_empty() {
        return Some(UnwrappedRemoteBody {
            lines: vec!["_No issue description._".to_owned()],
            copy_text: String::new(),
        });
    }
    let copy_text = body.join("\n");
    Some(UnwrappedRemoteBody {
        lines: body,
        copy_text,
    })
}

fn unquote_remote_line(line: &str) -> String {
    if let Some(rest) = line.strip_prefix("> ") {
        rest.to_owned()
    } else if let Some(rest) = line.strip_prefix('>') {
        rest.to_owned()
    } else {
        line.to_owned()
    }
}

fn is_atx_heading(line: &str) -> bool {
    let trimmed = line.trim_start();
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    (1..=6).contains(&hashes)
        && trimmed
            .as_bytes()
            .get(hashes)
            .is_some_and(|&b| b == b' ' || b == b'\t')
}

fn strip_duplicate_title_heading(item: &BacklogItem) -> Option<Vec<String>> {
    let lines: Vec<&str> = item.prompt.lines().collect();
    if lines.iter().filter(|line| !line.trim().is_empty()).count() < 2 {
        return None;
    }
    let first_idx = lines.iter().position(|line| !line.trim().is_empty())?;
    let first_line = lines[first_idx];
    if !is_atx_heading(first_line) {
        return None;
    }
    let heading = crate::task_titles::plan_title_from_markdown(first_line)?;
    let title = crate::task_titles::compact_title(&item.title)?;
    let heading_lower = heading.to_lowercase();
    let title_lower = title.to_lowercase();
    let matches = heading_lower == title_lower
        || heading_lower.trim_end_matches(['.', '?', '!']) == title_lower;
    if !matches {
        return None;
    }
    let mut start = first_idx + 1;
    if lines.get(start).is_some_and(|line| line.trim().is_empty()) {
        start += 1;
    }
    Some(
        lines[start..]
            .iter()
            .map(|line| (*line).to_owned())
            .collect(),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum DependencyTarget {
    Task(Uuid),
    Backlog(Uuid),
    Missing,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct ResolvedDependency {
    pub(in crate::tui) id: Uuid,
    pub(in crate::tui) status: String,
    pub(in crate::tui) title: String,
    pub(in crate::tui) tone: FooterTone,
    pub(in crate::tui) target: DependencyTarget,
}

#[derive(Debug, Clone)]
pub(in crate::tui) enum MissingBacklogState {
    Started {
        title: String,
        status: String,
        tone: FooterTone,
        task_id: Uuid,
    },
    Removed,
}

type BacklogDetailMissingButtons = Vec<(usize, u16, u16, BacklogDetailAction)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ActiveDependencyPresentation {
    status: &'static str,
    tone: FooterTone,
}

struct ResolvedInMemoryTask {
    title: String,
    status: String,
    tone: FooterTone,
}

fn active_dependency_presentation(active: &ActiveTask) -> ActiveDependencyPresentation {
    match active.phase {
        ActiveTaskPhase::Queued => ActiveDependencyPresentation {
            status: "queued",
            tone: FooterTone::Warning,
        },
        ActiveTaskPhase::Running => ActiveDependencyPresentation {
            status: "running",
            tone: FooterTone::Accent,
        },
    }
}

pub(in crate::tui) fn dependencies_chip_tone(deps: &[ResolvedDependency]) -> FooterTone {
    if deps.iter().any(|dep| {
        matches!(
            dep.status.as_str(),
            "failed" | "blocked" | "stopped" | "queue-blocked" | "missing"
        )
    }) {
        return FooterTone::Error;
    }
    if deps.iter().any(|dep| {
        matches!(
            dep.status.as_str(),
            "backlog" | "queued" | "running" | "git-queued" | "applying" | "delivery-pending"
        ) || dep.status.starts_with("waiting")
    }) {
        return FooterTone::Warning;
    }
    if !deps.is_empty()
        && deps.iter().all(|dep| {
            matches!(
                dep.status.as_str(),
                "completed" | "committed" | "pr-created" | "task-branch" | "commit-ready"
            )
        })
    {
        return FooterTone::Success;
    }
    FooterTone::Muted
}

fn detail_separator(ascii: bool) -> &'static str {
    if ascii { " | " } else { " · " }
}

fn format_backlog_created(time: OffsetDateTime) -> String {
    const FORMAT: &[time::format_description::FormatItem<'static>] =
        time::macros::format_description!("[year]-[month]-[day] [hour]:[minute]");
    time.to_offset(time::UtcOffset::UTC)
        .format(FORMAT)
        .unwrap_or_else(|_| format_time(time))
}

fn format_remote_key(remote_key: &str) -> String {
    let clean = sanitize_plain_text(remote_key);
    if !clean.is_empty() && clean.chars().all(|ch| ch.is_ascii_digit()) {
        format!("#{clean}")
    } else {
        clean
    }
}

fn backlog_technical_footer_lines(item: &BacklogItem, ascii: bool) -> Vec<String> {
    let sep = detail_separator(ascii);
    let mut parts = vec![format!("ID {}", item.id)];
    if let Some(source) = &item.source {
        let key = format_remote_key(&source.remote_key);
        let base = match &source.connector_id {
            Some(connector) => format!(
                "{} ({}) {key}",
                source.provider.id(),
                sanitize_plain_text(connector)
            ),
            None => format!("{} {key}", source.provider.id()),
        };
        if source.remote_id != source.remote_key {
            parts.push(format!(
                "{base}{sep}{}",
                sanitize_plain_text(&source.remote_id)
            ));
        } else {
            parts.push(base);
        }
    }
    let mut lines = vec![parts.join(sep)];
    if let Some(source) = &item.source
        && source.original_labels != item.labels
    {
        let raw = if source.original_labels.is_empty() {
            "none".to_owned()
        } else {
            source
                .original_labels
                .iter()
                .map(|label| sanitize_plain_text(&display_label(label)))
                .collect::<Vec<_>>()
                .join(", ")
        };
        lines.push(format!("Raw tracker labels: {raw}"));
    }
    lines
}

fn backlog_prompt_wrapped_text(
    tab: &mut BacklogDetailTab,
    display: &PromptDisplay,
    width: u16,
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
) -> std::sync::Arc<Text<'static>> {
    let source_lines: Vec<String> = if display.lines.iter().all(|line| line.trim().is_empty()) {
        vec!["_empty_".to_owned()]
    } else {
        display.lines.clone()
    };
    let key = markdown_preview_cache_key(&source_lines, palette, options);
    if !tab
        .markdown_preview_cache
        .as_ref()
        .is_some_and(|cache| cache.key == key)
    {
        tab.markdown_preview_cache = Some(MarkdownPreviewCache {
            preview: markdown_preview_text_with_source_map(&source_lines, palette, options).into(),
            key,
            wrapped: None,
        });
    }
    tab.markdown_preview_cache
        .as_mut()
        .expect("backlog markdown preview cache populated")
        .wrapped_text(width)
}

fn backlog_section_header_line(
    label: &str,
    count: usize,
    width: usize,
    ascii: bool,
    palette: ThemePalette,
) -> Line<'static> {
    let prefix = if ascii { "--" } else { "──" };
    let text = format!("{prefix} {label} ({count}) ");
    let dash = if ascii { '-' } else { '─' };
    let fill = width.saturating_sub(display_width(&text));
    let full = format!("{text}{}", dash.to_string().repeat(fill));
    Line::from(Span::styled(
        truncate_display_width(&full, width),
        Style::default()
            .fg(palette.muted)
            .add_modifier(Modifier::BOLD),
    ))
}

fn backlog_dependency_line(
    dep: &ResolvedDependency,
    focused: bool,
    width: usize,
    ascii: bool,
    palette: ThemePalette,
) -> Line<'static> {
    let marker = if focused {
        if ascii { "> " } else { "› " }
    } else {
        "  "
    };
    let status = format!("[{}]", dep.status);
    let right = if matches!(dep.target, DependencyTarget::Missing) {
        String::new()
    } else {
        short_task_id(dep.id)
    };
    let fixed = display_width(marker) + display_width(&status) + 1 + display_width(&right);
    let title_avail = width.saturating_sub(fixed + usize::from(!right.is_empty()));
    let title = truncate_display_width(&sanitize_plain_text(&dep.title), title_avail);
    let left_width = display_width(marker) + display_width(&status) + 1 + display_width(&title);
    let gap = width.saturating_sub(left_width + display_width(&right));
    if focused {
        let selection = palette.selection_style();
        return Line::from(vec![
            Span::styled(marker.to_owned(), selection),
            Span::styled(status, selection),
            Span::styled(" ", selection),
            Span::styled(title, selection),
            Span::styled(" ".repeat(gap), selection),
            Span::styled(right, selection),
        ]);
    }
    let mut spans = vec![
        Span::styled(marker.to_owned(), palette.muted_style()),
        Span::styled(
            status,
            Style::default()
                .fg(palette.tone_color(dep.tone))
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(title, palette.text_style()),
    ];
    if gap > 0 {
        spans.push(Span::raw(" ".repeat(gap)));
    }
    if !right.is_empty() {
        spans.push(Span::styled(right, palette.muted_style()));
    }
    Line::from(spans)
}

fn backlog_attachment_line(
    attachment: &HarnessImageAttachment,
    focused: bool,
    width: usize,
    ascii: bool,
    palette: ThemePalette,
) -> Line<'static> {
    let marker = if focused {
        if ascii { "> " } else { "› " }
    } else {
        "  "
    };
    let separator = if ascii { "x" } else { "×" };
    let text = format!(
        "{}{} ({}{}{}, {})",
        marker,
        sanitize_plain_text(&attachment.name),
        attachment.width,
        separator,
        attachment.height,
        format_byte_size(attachment.size_bytes)
    );
    let truncated = truncate_display_width(&text, width);
    if focused {
        Line::from(Span::styled(
            pad_display_width(&truncated, width),
            palette.selection_style(),
        ))
    } else {
        Line::from(Span::styled(truncated, palette.text_style()))
    }
}

fn ensure_row_visible(scroll: usize, row: usize, viewport: usize, total: usize) -> usize {
    let max_scroll = total.saturating_sub(viewport);
    let mut next = scroll.min(max_scroll);
    if row < next {
        next = row;
    } else if viewport > 0 && row >= next.saturating_add(viewport) {
        next = row + 1 - viewport;
    }
    next.min(max_scroll)
}

fn spans_width(spans: &[Span<'static>]) -> usize {
    spans
        .iter()
        .map(|span| display_width(span.content.as_ref()))
        .sum()
}

fn render_backlog_detail_row1(
    frame: &mut Frame<'_>,
    row: Rect,
    title: &str,
    counter: Option<(usize, usize)>,
    ascii: bool,
    palette: ThemePalette,
    hits: &mut Vec<(Rect, BacklogDetailAction)>,
) {
    if row.width == 0 {
        return;
    }
    let bold = Style::default()
        .fg(palette.text)
        .add_modifier(Modifier::BOLD);
    let clean_title = sanitize_plain_text(title);
    let width = usize::from(row.width);
    let Some((pos, total)) = counter else {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                truncate_display_width(&clean_title, width),
                bold,
            ))),
            row,
        );
        return;
    };
    let (prev_glyph, next_glyph) = if ascii { ("<", ">") } else { ("‹", "›") };
    let counter_text = format!("{prev_glyph} {}/{} {next_glyph}", pos + 1, total);
    let counter_width = display_width(&counter_text);
    if width <= counter_width + 1 {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                truncate_display_width(&clean_title, width),
                bold,
            ))),
            row,
        );
        return;
    }
    let title_width = width - counter_width - 1;
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            truncate_display_width(&clean_title, title_width),
            bold,
        ))),
        Rect {
            width: title_width.min(usize::from(u16::MAX)) as u16,
            ..row
        },
    );
    let can_prev = pos > 0;
    let can_next = pos + 1 < total;
    let accent = Style::default().fg(palette.accent);
    let muted = palette.muted_style();
    let counter_x = row
        .right()
        .saturating_sub(counter_width.min(usize::from(u16::MAX)) as u16);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(prev_glyph.to_owned(), if can_prev { accent } else { muted }),
            Span::styled(format!(" {}/{} ", pos + 1, total), muted),
            Span::styled(next_glyph.to_owned(), if can_next { accent } else { muted }),
        ])),
        Rect {
            x: counter_x,
            width: counter_width.min(usize::from(u16::MAX)) as u16,
            ..row
        },
    );
    if can_prev {
        hits.push((
            Rect {
                x: counter_x,
                width: 1,
                ..row
            },
            BacklogDetailAction::PrevItem,
        ));
    }
    if can_next {
        hits.push((
            Rect {
                x: row.right().saturating_sub(1),
                width: 1,
                ..row
            },
            BacklogDetailAction::NextItem,
        ));
    }
}

struct BacklogDetailChip {
    spans: Vec<Span<'static>>,
    action: Option<BacklogDetailAction>,
    priority: u8,
    order: usize,
}

fn render_backlog_detail_row2(
    frame: &mut Frame<'_>,
    row: Rect,
    chips: Vec<BacklogDetailChip>,
    ascii: bool,
    palette: ThemePalette,
    hits: &mut Vec<(Rect, BacklogDetailAction)>,
) {
    if row.width == 0 || chips.is_empty() {
        return;
    }
    let width = usize::from(row.width);
    let sep = detail_separator(ascii);
    let separator_width = display_width(sep);
    let chip_width = |chip: &BacklogDetailChip| spans_width(&chip.spans);
    let total: usize = chips.iter().map(chip_width).sum::<usize>()
        + separator_width * chips.len().saturating_sub(1);
    let mut chosen: Vec<bool> = vec![true; chips.len()];
    if total > width {
        chosen = vec![false; chips.len()];
        let mut indexed: Vec<usize> = (0..chips.len()).collect();
        indexed.sort_by_key(|index| (chips[*index].priority, chips[*index].order));
        let mut used = 0usize;
        for index in indexed {
            let extra = chip_width(&chips[index]) + if used > 0 { separator_width } else { 0 };
            if used + extra <= width {
                chosen[index] = true;
                used += extra;
            }
        }
        if !chosen.iter().any(|selected| *selected)
            && let Some((primary_idx, primary)) = chips
                .iter()
                .enumerate()
                .min_by_key(|(_, chip)| (chip.priority, chip.order))
        {
            let plain: String = primary
                .spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect();
            let style = primary
                .spans
                .first()
                .map(|span| span.style)
                .unwrap_or_else(|| palette.text_style());
            let truncated = truncate_display_width(&plain, width);
            if let Some(action) = chips[primary_idx].action {
                hits.push((
                    Rect {
                        width: display_width(&truncated).min(usize::from(u16::MAX)) as u16,
                        ..row
                    },
                    action,
                ));
            }
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(truncated, style))),
                row,
            );
            return;
        }
    }
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut x = row.x;
    for (index, chip) in chips.into_iter().enumerate() {
        if !chosen[index] {
            continue;
        }
        if !spans.is_empty() {
            spans.push(Span::styled(sep, palette.muted_style()));
            x = x.saturating_add(separator_width.min(usize::from(u16::MAX)) as u16);
        }
        let chip_w = chip_width(&chip);
        if let Some(action) = chip.action {
            hits.push((
                Rect {
                    x,
                    width: chip_w.min(usize::from(u16::MAX)) as u16,
                    ..row
                },
                action,
            ));
        }
        x = x.saturating_add(chip_w.min(usize::from(u16::MAX)) as u16);
        spans.extend(chip.spans);
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), row);
}

fn render_backlog_detail_row3(
    frame: &mut Frame<'_>,
    row: Rect,
    buttons: &[(String, BacklogDetailAction)],
    ascii: bool,
    palette: ThemePalette,
    hits: &mut Vec<(Rect, BacklogDetailAction)>,
) {
    if row.width == 0 {
        return;
    }
    let accent = Style::default().fg(palette.accent);
    let mut x = row.x;
    for (index, (label, action)) in buttons.iter().enumerate() {
        if index > 0 {
            x = x.saturating_add(1);
        }
        if x >= row.right() {
            break;
        }
        let label_width = display_width(label);
        let visible = label_width.min(usize::from(row.right().saturating_sub(x)));
        let hit = Rect {
            x,
            width: visible.min(usize::from(u16::MAX)) as u16,
            ..row
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(label.clone(), accent))),
            hit,
        );
        hits.push((hit, *action));
        x = x.saturating_add(label_width.min(usize::from(u16::MAX)) as u16);
    }
    let hint = if ascii {
        "Tab: links | [/]: prev/next"
    } else {
        "Tab: links · [/]: prev/next"
    };
    let hint_width = display_width(hint);
    let remaining = usize::from(row.right().saturating_sub(x));
    if remaining > hint_width + 1 {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                hint.to_owned(),
                palette.muted_style(),
            ))),
            Rect {
                x: x.saturating_add(1),
                width: hint_width.min(usize::from(u16::MAX)) as u16,
                ..row
            },
        );
    }
}

fn render_backlog_detail_scroll_indicator(
    frame: &mut Frame<'_>,
    area: Rect,
    scroll: usize,
    viewport: usize,
    total: usize,
    palette: ThemePalette,
) {
    if viewport == 0 || total <= viewport {
        return;
    }
    let indicator = if scroll == 0 {
        "Top".to_owned()
    } else if scroll + viewport >= total {
        "Bot".to_owned()
    } else {
        let pct = (scroll * 100 / (total - viewport).max(1)).clamp(1, 99);
        format!("{pct}%")
    };
    let width = display_width(&indicator).min(usize::from(u16::MAX)) as u16;
    let title_reserved = display_width(BACKLOG_DETAIL_PANEL_TITLE) + 5;
    if width == 0 || usize::from(area.width) <= title_reserved + usize::from(width) {
        return;
    }
    let x = area.right().saturating_sub(1).saturating_sub(width);
    frame.render_widget(
        Paragraph::new(Span::styled(indicator, palette.muted_style())),
        Rect {
            x,
            y: area.y,
            width,
            height: 1,
        },
    );
}

fn remote_status_looks_backlog(status: &str) -> bool {
    matches!(
        status.trim().to_ascii_lowercase().as_str(),
        "open" | "backlog" | "todo" | "to do" | "triage" | "unstarted" | "new"
    )
}

#[allow(clippy::too_many_arguments)]
fn backlog_detail_chips(
    item: &BacklogItem,
    display: &PromptDisplay,
    show_raw: bool,
    deps: &[ResolvedDependency],
    deps_tone: FooterTone,
    label_spans: Vec<Span<'static>>,
    ascii: bool,
    palette: ThemePalette,
) -> Vec<BacklogDetailChip> {
    let mut chips: Vec<BacklogDetailChip> = Vec::new();
    let mut order = 0usize;
    let mut push =
        |spans: Vec<Span<'static>>, action: Option<BacklogDetailAction>, priority: u8| {
            chips.push(BacklogDetailChip {
                spans,
                action,
                priority,
                order,
            });
            order += 1;
        };
    push(
        vec![Span::styled(
            sanitize_plain_text(&item.workflow_id),
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
        )],
        None,
        0,
    );
    if display.is_remote_unwrapped && !show_raw {
        push(
            vec![Span::styled(
                "Remote issue",
                Style::default()
                    .fg(palette.muted)
                    .add_modifier(Modifier::ITALIC),
            )],
            None,
            3,
        );
    }
    push(
        vec![Span::styled(
            format_backlog_created(item.created_at),
            palette.muted_style(),
        )],
        None,
        5,
    );
    if let Some(source) = &item.source {
        let chip = sanitize_plain_text(&source.source_chip());
        let text = if ascii { chip } else { format!("{chip} ↗") };
        push(
            vec![Span::styled(
                text,
                Style::default()
                    .fg(palette.accent)
                    .add_modifier(Modifier::BOLD),
            )],
            Some(BacklogDetailAction::OpenTracker),
            1,
        );
        if let Some(status) = source
            .remote_status
            .as_deref()
            .map(sanitize_plain_text)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
        {
            let style = if remote_status_looks_backlog(&status) {
                palette.muted_style()
            } else {
                Style::default()
                    .fg(palette.tone_color(FooterTone::Warning))
                    .add_modifier(Modifier::BOLD)
            };
            push(vec![Span::styled(status, style)], None, 2);
        }
        let assignees = source
            .remote_assignees
            .iter()
            .filter_map(|assignee| backlog_assignee_tag(assignee))
            .collect::<Vec<_>>();
        if !assignees.is_empty() {
            push(
                vec![Span::styled(
                    assignees.join(", "),
                    Style::default().fg(palette.tone_color(FooterTone::Warning)),
                )],
                None,
                2,
            );
        }
    }
    if !label_spans.is_empty() {
        push(label_spans, None, 4);
    }
    if !deps.is_empty() {
        let text = if deps.len() == 1 {
            "1 dep".to_owned()
        } else {
            format!("{} deps", deps.len())
        };
        push(
            vec![Span::styled(
                text,
                Style::default()
                    .fg(palette.tone_color(deps_tone))
                    .add_modifier(Modifier::BOLD),
            )],
            Some(BacklogDetailAction::JumpDependencies),
            2,
        );
    }
    if !item.image_attachments.is_empty() {
        push(
            vec![Span::styled(
                format!("{} img", item.image_attachments.len()),
                Style::default().fg(palette.accent),
            )],
            Some(BacklogDetailAction::JumpAttachments),
            2,
        );
    }
    chips
}

fn backlog_detail_buttons(
    item: &BacklogItem,
    display: &PromptDisplay,
    show_raw: bool,
    checking: bool,
    ascii: bool,
) -> Vec<(String, BacklogDetailAction)> {
    let run_label = if checking {
        backlog_checking_label(ascii).to_owned()
    } else {
        "[r] Run".to_owned()
    };
    let mut buttons = vec![(run_label, BacklogDetailAction::Run)];
    if item.source.is_some() {
        buttons.push(("[u] Open".to_owned(), BacklogDetailAction::OpenTracker));
    } else {
        buttons.push(("[g] Link".to_owned(), BacklogDetailAction::LinkTracker));
    }
    buttons.push(("[c] Copy".to_owned(), BacklogDetailAction::Copy));
    if display.can_toggle_raw {
        buttons.push((
            if show_raw {
                "[p] Clean".to_owned()
            } else {
                "[p] Raw".to_owned()
            },
            BacklogDetailAction::ToggleRawPrompt,
        ));
    }
    buttons.push(("[Del] Delete".to_owned(), BacklogDetailAction::Delete));
    buttons
}

#[derive(Debug, Clone, Copy)]
struct BacklogDetailMetrics {
    total_lines: usize,
    dependencies_row: Option<usize>,
    attachments_row: Option<usize>,
    viewport: usize,
}

#[derive(Debug, Clone, Copy)]
struct BacklogDetailSnapshot {
    item_id: Uuid,
    focus: BacklogDetailFocus,
    selected_dependency: usize,
    selected_attachment: usize,
    show_raw_prompt: bool,
}

impl TuiApp {
    fn backlog_item(&self, item_id: Uuid) -> Option<&BacklogItem> {
        self.backlog_items.iter().find(|item| item.id == item_id)
    }

    fn backlog_detail_tab_mut(&mut self, tab_id: u64) -> Option<&mut BacklogDetailTab> {
        match &mut self.tab_mut_by_id(tab_id)?.kind {
            MainTabKind::BacklogDetail(tab) => Some(tab),
            _ => None,
        }
    }

    fn backlog_detail_snapshot(&self, tab_id: u64) -> Option<BacklogDetailSnapshot> {
        let MainTabKind::BacklogDetail(tab) = &self.tab_by_id(tab_id)?.kind else {
            return None;
        };
        Some(BacklogDetailSnapshot {
            item_id: tab.item_id,
            focus: tab.focus,
            selected_dependency: tab.selected_dependency,
            selected_attachment: tab.selected_attachment,
            show_raw_prompt: tab.show_raw_prompt,
        })
    }

    /// Resolves a live or recent task strictly from in-memory state (never calling
    /// `task_display_name` or `active_task_display_name(..., Some(run))` which read disk).
    fn resolve_in_memory_task(&self, task_id: Uuid) -> Option<ResolvedInMemoryTask> {
        let active = self
            .active_tasks
            .values()
            .find(|active| active.task_id == Some(task_id));
        let recent = self
            .recent_task(task_id)
            .filter(|run| run.metadata.status != TaskStatus::Backlog);
        match (active, recent) {
            (Some(active), Some(run)) => {
                let live = active_dependency_presentation(active);
                let use_live = active.phase == ActiveTaskPhase::Running
                    && run.metadata.status == TaskStatus::Queued;
                Some(ResolvedInMemoryTask {
                    title: self.projected_task_display_name(run),
                    status: if use_live {
                        live.status.to_owned()
                    } else {
                        self.task_status_label_for_task(run).to_owned()
                    },
                    tone: if use_live {
                        live.tone
                    } else {
                        self.task_status_tone_for_task(run)
                    },
                })
            }
            (Some(active), None) => {
                let live = active_dependency_presentation(active);
                Some(ResolvedInMemoryTask {
                    title: active_task_display_name(active, None),
                    status: live.status.to_owned(),
                    tone: live.tone,
                })
            }
            (None, Some(run)) => Some(ResolvedInMemoryTask {
                title: self.projected_task_display_name(run),
                status: self.task_status_label_for_task(run).to_owned(),
                tone: self.task_status_tone_for_task(run),
            }),
            (None, None) => None,
        }
    }

    pub(in crate::tui) fn resolve_backlog_dependencies(
        &self,
        item: &BacklogItem,
    ) -> Vec<ResolvedDependency> {
        item.depends_on
            .iter()
            .map(|dep_id| self.resolve_backlog_dependency(*dep_id))
            .collect()
    }

    fn resolve_backlog_dependency(&self, dep_id: Uuid) -> ResolvedDependency {
        if let Some(task) = self.resolve_in_memory_task(dep_id) {
            return ResolvedDependency {
                id: dep_id,
                status: task.status,
                title: task.title,
                tone: task.tone,
                target: DependencyTarget::Task(dep_id),
            };
        }
        if let Some(dep_item) = self.backlog_item(dep_id) {
            return ResolvedDependency {
                id: dep_id,
                status: "backlog".to_owned(),
                title: sanitize_plain_text(&dep_item.title),
                tone: FooterTone::Warning,
                target: DependencyTarget::Backlog(dep_id),
            };
        }
        ResolvedDependency {
            id: dep_id,
            status: "missing".to_owned(),
            title: short_task_id(dep_id),
            tone: FooterTone::Error,
            target: DependencyTarget::Missing,
        }
    }

    pub(in crate::tui) fn missing_backlog_state(&self, item_id: Uuid) -> MissingBacklogState {
        match self.resolve_in_memory_task(item_id) {
            Some(task) => MissingBacklogState::Started {
                title: task.title,
                status: task.status,
                tone: task.tone,
                task_id: item_id,
            },
            None => MissingBacklogState::Removed,
        }
    }

    pub(in crate::tui::backlog) fn open_backlog_target_task_tab(&mut self, task_id: Uuid) {
        if let Some(tab_id) = self
            .tabs
            .iter()
            .find(|tab| {
                matches!(&tab.kind, MainTabKind::Task(run) if run.task_id == task_id)
                    || matches!(&tab.kind, MainTabKind::ActiveTask(run) if run.task_id == Some(task_id))
            })
            .map(|tab| tab.id)
        {
            self.activate_tab_by_id(tab_id);
            self.focus_pane = FocusPane::Main;
            return;
        }
        if let Some(task_key) = self.active_task_key_for_task_id(task_id) {
            let attached = self
                .active_tasks
                .get(&task_key)
                .and_then(|active| active.tab_id)
                .filter(|tab_id| {
                    self.tab_by_id(*tab_id).is_some_and(|tab| {
                        matches!(
                            &tab.kind,
                            MainTabKind::ActiveTask(run)
                                if run.task_id == Some(task_id) || run.task_key == Some(task_key)
                        )
                    })
                });
            if let Some(tab_id) = attached {
                self.activate_tab_by_id(tab_id);
            } else {
                let workflow_id = self
                    .active_tasks
                    .get(&task_key)
                    .map(|active| active.workflow_id.clone())
                    .unwrap_or_default();
                let new_tab_id = self.push_tab(MainTabKind::ActiveTask(active_task_tab(
                    Some(task_key),
                    workflow_id,
                    Some(task_id),
                )));
                if let Some(active) = self.active_tasks.get_mut(&task_key) {
                    active.tab_id = Some(new_tab_id);
                    active.detached = false;
                }
            }
            self.focus_pane = FocusPane::Main;
            return;
        }
        self.open_task_tab(task_id);
    }

    fn open_backlog_dependency(&mut self, dep: &ResolvedDependency) {
        match dep.target {
            DependencyTarget::Task(task_id) => self.open_backlog_target_task_tab(task_id),
            DependencyTarget::Backlog(dep_id) => match self.backlog_item(dep_id).cloned() {
                Some(item) => {
                    if let Some(pos) = self
                        .backlog_items
                        .iter()
                        .position(|existing| existing.id == dep_id)
                    {
                        self.backlog_selected_line = pos;
                    }
                    self.open_backlog_detail_tab(&item);
                }
                None => {
                    self.status_message =
                        Some(format!("backlog item {} is missing", short_task_id(dep_id)));
                }
            },
            DependencyTarget::Missing => {
                self.status_message =
                    Some(format!("dependency {} is missing", short_task_id(dep.id)));
            }
        }
    }

    fn backlog_detail_body_width(&self, tab_id: u64) -> u16 {
        if let Some(MainTabKind::BacklogDetail(tab)) = self.tab_by_id(tab_id).map(|t| &t.kind)
            && let Some(body) = tab.layout.body_area
            && body.width > 0
        {
            return body.width;
        }
        self.layout
            .pane_hits
            .iter()
            .find(|pane| pane.tab_id == Some(tab_id))
            .map(|pane| pane.content.width.saturating_sub(2))
            .filter(|width| *width > 0)
            .unwrap_or(80)
    }

    fn backlog_detail_viewport(&self, tab_id: u64) -> usize {
        if let Some(MainTabKind::BacklogDetail(tab)) = self.tab_by_id(tab_id).map(|t| &t.kind)
            && let Some(body) = tab.layout.body_area
        {
            return usize::from(body.height);
        }
        self.layout
            .pane_hits
            .iter()
            .find(|pane| pane.tab_id == Some(tab_id))
            .map(|pane| usize::from(pane.content.height).saturating_sub(6))
            .unwrap_or(1)
            .max(1)
    }

    fn backlog_detail_metrics(&mut self, tab_id: u64) -> Option<BacklogDetailMetrics> {
        let snapshot = self.backlog_detail_snapshot(tab_id)?;
        let viewport = self.backlog_detail_viewport(tab_id);
        let Some(item) = self.backlog_item(snapshot.item_id).cloned() else {
            let total = match self.missing_backlog_state(snapshot.item_id) {
                MissingBacklogState::Started { .. } => 5,
                MissingBacklogState::Removed => 4,
            };
            return Some(BacklogDetailMetrics {
                total_lines: total,
                dependencies_row: None,
                attachments_row: None,
                viewport,
            });
        };
        let width = self.backlog_detail_body_width(tab_id);
        let palette = self.palette;
        let ascii = self.icon_mode == IconMode::Ascii;
        let options = self.markdown_preview_options_for_tab(tab_id);
        let display = resolve_backlog_prompt_display(&item, snapshot.show_raw_prompt);
        let prompt_line_count = {
            let tab = self.backlog_detail_tab_mut(tab_id)?;
            backlog_prompt_wrapped_text(tab, &display, width, palette, options)
                .lines
                .len()
        };
        let mut total = prompt_line_count;
        let mut dependencies_row = None;
        let mut attachments_row = None;
        if !item.depends_on.is_empty() {
            total += 2;
            dependencies_row = Some(total);
            total += item.depends_on.len();
        }
        if !item.image_attachments.is_empty() {
            total += 2;
            attachments_row = Some(total);
            total += item.image_attachments.len();
        }
        total += 2;
        total += backlog_technical_footer_lines(&item, ascii).len();
        Some(BacklogDetailMetrics {
            total_lines: total,
            dependencies_row,
            attachments_row,
            viewport,
        })
    }

    pub(in crate::tui) fn render_backlog_detail_tab(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        tab_id: u64,
        pane_focused: bool,
    ) {
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return;
        };
        let (item_id, cached_title, show_raw) = match &self.tabs[index].kind {
            MainTabKind::BacklogDetail(tab) => {
                (tab.item_id, tab.title.clone(), tab.show_raw_prompt)
            }
            _ => return,
        };
        let palette = self.palette;
        let ascii = self.icon_mode == IconMode::Ascii;
        let options = Self::markdown_preview_options_for_area(area, self.icon_mode);
        let item = self.backlog_item(item_id).cloned();
        let position = item.as_ref().and_then(|_| {
            self.backlog_items
                .iter()
                .position(|other| other.id == item_id)
        });
        let deps = item
            .as_ref()
            .map(|item| self.resolve_backlog_dependencies(item))
            .unwrap_or_default();
        let deps_tone = dependencies_chip_tone(&deps);
        let prompt_display = item
            .as_ref()
            .map(|item| resolve_backlog_prompt_display(item, show_raw));
        let missing_state = item.is_none().then(|| self.missing_backlog_state(item_id));
        let label_spans = item.as_ref().map_or_else(Vec::new, |item| {
            let empty = std::collections::BTreeMap::new();
            let colors = item
                .source
                .as_ref()
                .map_or(&empty, |source| &source.label_colors);
            task_label_spans(&item.labels, &self.label_definitions, colors, palette)
        });
        if let MainTabKind::BacklogDetail(tab) = &mut self.tabs[index].kind {
            if let Some(item) = &item {
                tab.title = item.title.clone();
            }
            tab.layout = BacklogDetailLayout::default();
            if tab.selected_dependency >= deps.len() {
                tab.selected_dependency = deps.len().saturating_sub(1);
            }
            let attachment_count = item.as_ref().map_or(0, |item| item.image_attachments.len());
            if tab.selected_attachment >= attachment_count {
                tab.selected_attachment = attachment_count.saturating_sub(1);
            }
            if deps.is_empty() && tab.focus == BacklogDetailFocus::Dependencies {
                tab.focus = BacklogDetailFocus::Prompt;
            }
            if attachment_count == 0 && tab.focus == BacklogDetailFocus::Attachments {
                tab.focus = BacklogDetailFocus::Prompt;
            }
        }
        frame.render_widget(
            focused_panel_block(BACKLOG_DETAIL_PANEL_TITLE, pane_focused, palette),
            area,
        );
        let inner = inner_panel_rect(area);
        if inner.width == 0 || inner.height == 0 {
            if let MainTabKind::BacklogDetail(tab) = &mut self.tabs[index].kind {
                tab.layout.body_area = Some(Rect { height: 0, ..inner });
            }
            return;
        }
        let mut header_hits: Vec<(Rect, BacklogDetailAction)> = Vec::new();
        if let Some(state) = &missing_state {
            let title = match state {
                MissingBacklogState::Started { title, .. } => title.as_str(),
                MissingBacklogState::Removed => cached_title.as_str(),
            };
            let row1 = Rect { height: 1, ..inner };
            render_backlog_detail_row1(frame, row1, title, None, ascii, palette, &mut header_hits);
            let body_area = Rect {
                y: inner.y.saturating_add(1),
                height: inner.height.saturating_sub(1),
                ..inner
            };
            self.render_backlog_detail_missing_body(
                frame,
                area,
                tab_id,
                body_area,
                item_id,
                state,
                &cached_title,
                ascii,
                palette,
                header_hits,
            );
            return;
        }
        let (Some(item), Some(display)) = (item, prompt_display) else {
            return;
        };
        let total_items = self.backlog_items.len();
        let show_row2 = inner.height >= 5;
        let show_row3 = inner.height >= 4;
        let show_separator = inner.height >= 8;
        let header_total =
            1 + u16::from(show_row2) + u16::from(show_row3) + u16::from(show_separator);
        let row1 = Rect { height: 1, ..inner };
        render_backlog_detail_row1(
            frame,
            row1,
            &item.title,
            position.map(|pos| (pos, total_items)),
            ascii,
            palette,
            &mut header_hits,
        );
        if show_row2 {
            let row2 = Rect {
                y: inner.y.saturating_add(1),
                height: 1,
                ..inner
            };
            let chips = backlog_detail_chips(
                &item,
                &display,
                show_raw,
                &deps,
                deps_tone,
                label_spans,
                ascii,
                palette,
            );
            render_backlog_detail_row2(frame, row2, chips, ascii, palette, &mut header_hits);
        }
        if show_row3 {
            let row3 = Rect {
                y: inner
                    .y
                    .saturating_add(1)
                    .saturating_add(u16::from(show_row2)),
                height: 1,
                ..inner
            };
            let checking = self.pending_backlog_starts.contains(&item.id);
            let buttons = backlog_detail_buttons(&item, &display, show_raw, checking, ascii);
            render_backlog_detail_row3(frame, row3, &buttons, ascii, palette, &mut header_hits);
        }
        if show_separator {
            let sep = Rect {
                y: inner.y.saturating_add(header_total.saturating_sub(1)),
                height: 1,
                ..inner
            };
            let dash = if ascii { "-" } else { "─" };
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    dash.repeat(usize::from(sep.width)),
                    Style::default().fg(palette.separator),
                ))),
                sep,
            );
        }
        let body_area = Rect {
            y: inner.y.saturating_add(header_total),
            height: inner.height.saturating_sub(header_total),
            ..inner
        };
        self.render_backlog_detail_body(
            frame,
            area,
            tab_id,
            body_area,
            &item,
            &deps,
            &display,
            palette,
            ascii,
            options,
            header_hits,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn render_backlog_detail_body(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        tab_id: u64,
        body_area: Rect,
        item: &BacklogItem,
        deps: &[ResolvedDependency],
        display: &PromptDisplay,
        palette: ThemePalette,
        ascii: bool,
        options: MarkdownPreviewOptions,
        header_hits: Vec<(Rect, BacklogDetailAction)>,
    ) {
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return;
        };
        let (focus, sel_dep, sel_att) = match &self.tabs[index].kind {
            MainTabKind::BacklogDetail(tab) => {
                (tab.focus, tab.selected_dependency, tab.selected_attachment)
            }
            _ => return,
        };
        let width = usize::from(body_area.width);
        let wrapped = {
            let MainTabKind::BacklogDetail(tab) = &mut self.tabs[index].kind else {
                return;
            };
            backlog_prompt_wrapped_text(tab, display, body_area.width, palette, options)
        };
        let prompt_count = wrapped.lines.len();
        let mut suffix: Vec<Line<'static>> = Vec::new();
        let mut dependencies_row = None;
        let mut attachments_row = None;
        let mut cursor = prompt_count;
        if !deps.is_empty() {
            suffix.push(Line::from(""));
            suffix.push(backlog_section_header_line(
                "Dependencies",
                deps.len(),
                width,
                ascii,
                palette,
            ));
            cursor += 2;
            dependencies_row = Some(cursor);
            for (dep_index, dep) in deps.iter().enumerate() {
                suffix.push(backlog_dependency_line(
                    dep,
                    focus == BacklogDetailFocus::Dependencies && dep_index == sel_dep,
                    width,
                    ascii,
                    palette,
                ));
                cursor += 1;
            }
        }
        if !item.image_attachments.is_empty() {
            suffix.push(Line::from(""));
            suffix.push(backlog_section_header_line(
                "Attachments",
                item.image_attachments.len(),
                width,
                ascii,
                palette,
            ));
            cursor += 2;
            attachments_row = Some(cursor);
            for (att_index, attachment) in item.image_attachments.iter().enumerate() {
                suffix.push(backlog_attachment_line(
                    attachment,
                    focus == BacklogDetailFocus::Attachments && att_index == sel_att,
                    width,
                    ascii,
                    palette,
                ));
                cursor += 1;
            }
        }
        suffix.push(Line::from(""));
        cursor += 1;
        let dash = if ascii { "-" } else { "─" };
        suffix.push(Line::from(Span::styled(
            dash.repeat(width),
            Style::default().fg(palette.separator),
        )));
        cursor += 1;
        for footer in backlog_technical_footer_lines(item, ascii) {
            suffix.push(Line::from(Span::styled(
                truncate_display_width(&footer, width),
                palette.muted_style(),
            )));
            cursor += 1;
        }
        let total_lines = cursor;
        let viewport = usize::from(body_area.height);
        let scroll = {
            let MainTabKind::BacklogDetail(tab) = &mut self.tabs[index].kind else {
                return;
            };
            let max_scroll = total_lines.saturating_sub(viewport);
            if tab.scroll > max_scroll {
                tab.scroll = max_scroll;
            }
            let scroll = tab.scroll;
            let visible_hits = |first_row: Option<usize>, count: usize| -> Vec<(Rect, usize)> {
                let mut hits: Vec<(Rect, usize)> = Vec::new();
                if let Some(first) = first_row {
                    for offset in 0..count {
                        let row_index = first + offset;
                        if row_index >= scroll && row_index < scroll + viewport {
                            hits.push((
                                Rect {
                                    x: body_area.x,
                                    y: body_area.y.saturating_add((row_index - scroll) as u16),
                                    width: body_area.width,
                                    height: 1,
                                },
                                offset,
                            ));
                        }
                    }
                }
                hits
            };
            tab.layout.body_area = Some(body_area);
            tab.layout.prompt_line_count = prompt_count;
            tab.layout.dependencies_row = dependencies_row;
            tab.layout.attachments_row = attachments_row;
            tab.layout.total_lines = total_lines;
            tab.layout.action_hits = header_hits;
            tab.layout.dependency_hits = visible_hits(dependencies_row, deps.len());
            tab.layout.attachment_hits =
                visible_hits(attachments_row, item.image_attachments.len());
            scroll
        };
        if viewport > 0 && width > 0 {
            let mut visible: Vec<Line<'static>> = Vec::with_capacity(viewport);
            if scroll < prompt_count {
                visible.extend(wrapped.lines[scroll..].iter().take(viewport).cloned());
            }
            let suffix_skip = scroll.saturating_sub(prompt_count);
            if suffix_skip < suffix.len() {
                let remaining = viewport.saturating_sub(visible.len());
                visible.extend(suffix[suffix_skip..].iter().take(remaining).cloned());
            }
            frame.render_widget(Paragraph::new(Text::from(visible)), body_area);
        }
        render_backlog_detail_scroll_indicator(frame, area, scroll, viewport, total_lines, palette);
    }

    #[allow(clippy::too_many_arguments)]
    fn render_backlog_detail_missing_body(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        tab_id: u64,
        body_area: Rect,
        item_id: Uuid,
        state: &MissingBacklogState,
        cached_title: &str,
        ascii: bool,
        palette: ThemePalette,
        mut header_hits: Vec<(Rect, BacklogDetailAction)>,
    ) {
        let accent = Style::default().fg(palette.accent);
        let sep = detail_separator(ascii);
        let (lines, buttons): (Vec<Line<'static>>, BacklogDetailMissingButtons) = match state {
            MissingBacklogState::Started {
                title,
                status,
                tone,
                task_id,
            } => (
                vec![
                    Line::from(Span::styled(
                        format!("This item was started as a task ({status})"),
                        Style::default()
                            .fg(palette.tone_color(*tone))
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from(Span::styled(
                        sanitize_plain_text(title),
                        palette.text_style(),
                    )),
                    Line::from(Span::styled(
                        format!("ID {}", short_task_id(*task_id)),
                        palette.muted_style(),
                    )),
                    Line::from(""),
                    Line::from(vec![
                        Span::styled("[ Open Task ]", accent),
                        Span::raw("  "),
                        Span::styled("[ Close ]", accent),
                    ]),
                ],
                vec![
                    (4, 0, 13, BacklogDetailAction::OpenStartedTask),
                    (4, 15, 9, BacklogDetailAction::CloseTab),
                ],
            ),
            MissingBacklogState::Removed => (
                vec![
                    Line::from(Span::styled(
                        "Removed from Backlog",
                        Style::default()
                            .fg(palette.text)
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from(Span::styled(
                        format!(
                            "{}{sep}{}",
                            sanitize_plain_text(cached_title),
                            short_task_id(item_id)
                        ),
                        palette.muted_style(),
                    )),
                    Line::from(""),
                    Line::from(Span::styled("[ Close ]", accent)),
                ],
                vec![(3, 0, 9, BacklogDetailAction::CloseTab)],
            ),
        };
        let total_lines = lines.len();
        let viewport = usize::from(body_area.height);
        let Some(scroll) = self.backlog_detail_tab_mut(tab_id).map(|tab| {
            let max_scroll = total_lines.saturating_sub(viewport);
            if tab.scroll > max_scroll {
                tab.scroll = max_scroll;
            }
            for (row_index, x_offset, width, action) in &buttons {
                if *row_index >= tab.scroll
                    && *row_index < tab.scroll + viewport
                    && *x_offset < body_area.width
                {
                    header_hits.push((
                        Rect {
                            x: body_area.x.saturating_add(*x_offset),
                            y: body_area.y.saturating_add((row_index - tab.scroll) as u16),
                            width: (*width).min(body_area.width - *x_offset),
                            height: 1,
                        },
                        *action,
                    ));
                }
            }
            tab.layout.body_area = Some(body_area);
            tab.layout.prompt_line_count = 0;
            tab.layout.dependencies_row = None;
            tab.layout.attachments_row = None;
            tab.layout.total_lines = total_lines;
            tab.layout.action_hits = header_hits;
            tab.layout.dependency_hits.clear();
            tab.layout.attachment_hits.clear();
            tab.scroll
        }) else {
            return;
        };
        if viewport > 0 && body_area.width > 0 {
            let visible: Vec<Line<'static>> =
                lines.into_iter().skip(scroll).take(viewport).collect();
            frame.render_widget(Paragraph::new(Text::from(visible)), body_area);
        }
        render_backlog_detail_scroll_indicator(frame, area, scroll, viewport, total_lines, palette);
    }

    fn copy_backlog_detail_prompt(&mut self, tab_id: u64) {
        let Some(snapshot) = self.backlog_detail_snapshot(tab_id) else {
            return;
        };
        let Some(item) = self.backlog_item(snapshot.item_id).cloned() else {
            return;
        };
        let display = resolve_backlog_prompt_display(&item, snapshot.show_raw_prompt);
        if display.copy_text.is_empty() {
            self.status_message = Some(
                if display.is_remote_unwrapped {
                    "no issue description to copy"
                } else {
                    "prompt is empty"
                }
                .to_owned(),
            );
            return;
        }
        match set_clipboard_text(&display.copy_text) {
            Ok(()) => {
                self.error_message = None;
                self.status_message = Some(
                    if snapshot.show_raw_prompt && display.can_toggle_raw {
                        "copied full prompt"
                    } else if display.is_remote_unwrapped {
                        "copied issue body"
                    } else {
                        "copied prompt"
                    }
                    .to_owned(),
                );
            }
            Err(error) => {
                self.error_message = Some(format!("copy failed: {error:#}"));
            }
        }
    }

    fn toggle_backlog_detail_raw_prompt(&mut self, tab_id: u64) {
        let Some(snapshot) = self.backlog_detail_snapshot(tab_id) else {
            return;
        };
        let Some(item) = self.backlog_item(snapshot.item_id) else {
            return;
        };
        if !resolve_backlog_prompt_display(item, false).can_toggle_raw {
            return;
        }
        if let Some(tab) = self.backlog_detail_tab_mut(tab_id) {
            tab.show_raw_prompt = !tab.show_raw_prompt;
            tab.scroll = 0;
        }
    }

    fn confirm_remove_backlog_detail_item(&mut self, tab_id: u64) {
        if !self.ensure_workspace_owner("remove backlog items") {
            return;
        }
        let Some(snapshot) = self.backlog_detail_snapshot(tab_id) else {
            return;
        };
        let title = self
            .backlog_item(snapshot.item_id)
            .map(|item| sanitize_plain_text(&item.title))
            .or_else(|| {
                self.tab_by_id(tab_id).and_then(|tab| match &tab.kind {
                    MainTabKind::BacklogDetail(detail) => Some(sanitize_plain_text(&detail.title)),
                    _ => None,
                })
            })
            .unwrap_or_else(|| short_task_id(snapshot.item_id));
        self.confirmation = Some((
            format!("Remove backlog item '{title}'?"),
            ConfirmAction::RemoveBacklogItem {
                item_id: snapshot.item_id,
                tab_id: Some(tab_id),
            },
        ));
    }

    pub(in crate::tui) fn step_backlog_detail_item(&mut self, tab_id: u64, delta: isize) {
        let Some(snapshot) = self.backlog_detail_snapshot(tab_id) else {
            return;
        };
        let Some(position) = self
            .backlog_items
            .iter()
            .position(|item| item.id == snapshot.item_id)
        else {
            return;
        };
        let next = position as isize + delta;
        if next < 0 || next as usize >= self.backlog_items.len() {
            return;
        }
        let next = next as usize;
        let item = self.backlog_items[next].clone();
        if let Some(tab) = self.backlog_detail_tab_mut(tab_id) {
            tab.item_id = item.id;
            tab.title = item.title;
            tab.scroll = 0;
            tab.focus = BacklogDetailFocus::Prompt;
            tab.selected_dependency = 0;
            tab.selected_attachment = 0;
            tab.show_raw_prompt = false;
            tab.markdown_preview_cache = None;
            tab.layout = BacklogDetailLayout::default();
        }
        self.backlog_selected_line = next;
    }

    fn jump_backlog_detail_to_section(&mut self, tab_id: u64, target: BacklogDetailFocus) {
        let Some(snapshot) = self.backlog_detail_snapshot(tab_id) else {
            return;
        };
        let Some((dep_count, att_count)) = self
            .backlog_item(snapshot.item_id)
            .map(|item| (item.depends_on.len(), item.image_attachments.len()))
        else {
            return;
        };
        if (target == BacklogDetailFocus::Dependencies && dep_count == 0)
            || (target == BacklogDetailFocus::Attachments && att_count == 0)
        {
            return;
        }
        let metrics = self.backlog_detail_metrics(tab_id);
        if let Some(tab) = self.backlog_detail_tab_mut(tab_id) {
            tab.focus = target;
            tab.selected_dependency = tab.selected_dependency.min(dep_count.saturating_sub(1));
            tab.selected_attachment = tab.selected_attachment.min(att_count.saturating_sub(1));
            if let Some(metrics) = metrics {
                let row = match target {
                    BacklogDetailFocus::Prompt => None,
                    BacklogDetailFocus::Dependencies => metrics
                        .dependencies_row
                        .map(|row| row + tab.selected_dependency),
                    BacklogDetailFocus::Attachments => metrics
                        .attachments_row
                        .map(|row| row + tab.selected_attachment),
                };
                if let Some(row) = row {
                    tab.scroll =
                        ensure_row_visible(tab.scroll, row, metrics.viewport, metrics.total_lines);
                }
            }
        }
    }

    fn open_backlog_attachment_at(&mut self, tab_id: u64, index: usize) {
        let Some(snapshot) = self.backlog_detail_snapshot(tab_id) else {
            return;
        };
        let Some(path) = self
            .backlog_item(snapshot.item_id)
            .and_then(|item| item.image_attachments.get(index))
            .map(|attachment| attachment.path.clone())
        else {
            return;
        };
        if let Some(tab) = self.backlog_detail_tab_mut(tab_id) {
            tab.focus = BacklogDetailFocus::Attachments;
            tab.selected_attachment = index;
        }
        self.open_backlog_attachment(snapshot.item_id, path);
    }

    fn activate_backlog_dependency_at(&mut self, tab_id: u64, index: usize) {
        let Some(snapshot) = self.backlog_detail_snapshot(tab_id) else {
            return;
        };
        let Some(dep_id) = self
            .backlog_item(snapshot.item_id)
            .and_then(|item| item.depends_on.get(index))
            .copied()
        else {
            return;
        };
        let dep = self.resolve_backlog_dependency(dep_id);
        if let Some(tab) = self.backlog_detail_tab_mut(tab_id) {
            tab.focus = BacklogDetailFocus::Dependencies;
            tab.selected_dependency = index;
        }
        self.open_backlog_dependency(&dep);
    }

    fn activate_backlog_detail_action(
        &mut self,
        tab_id: u64,
        action: BacklogDetailAction,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        match action {
            BacklogDetailAction::PrevItem => self.step_backlog_detail_item(tab_id, -1),
            BacklogDetailAction::NextItem => self.step_backlog_detail_item(tab_id, 1),
            BacklogDetailAction::Run => {
                if let Some(snapshot) = self.backlog_detail_snapshot(tab_id) {
                    self.queue_backlog_item_from_detail_tab(tab_id, snapshot.item_id, app_tx);
                }
            }
            BacklogDetailAction::OpenTracker | BacklogDetailAction::LinkTracker => {
                let Some(snapshot) = self.backlog_detail_snapshot(tab_id) else {
                    return;
                };
                let source = self
                    .backlog_item(snapshot.item_id)
                    .and_then(|item| item.source.clone());
                match source {
                    Some(source) => self.open_external_url(&source.url),
                    None if action == BacklogDetailAction::LinkTracker => {
                        self.create_tracker_issue_for_backlog_item(snapshot.item_id);
                    }
                    None => {
                        self.status_message = Some("no tracker issue linked".to_owned());
                    }
                }
            }
            BacklogDetailAction::Copy => self.copy_backlog_detail_prompt(tab_id),
            BacklogDetailAction::ToggleRawPrompt => self.toggle_backlog_detail_raw_prompt(tab_id),
            BacklogDetailAction::Delete => self.confirm_remove_backlog_detail_item(tab_id),
            BacklogDetailAction::JumpDependencies => {
                self.jump_backlog_detail_to_section(tab_id, BacklogDetailFocus::Dependencies);
            }
            BacklogDetailAction::JumpAttachments => {
                self.jump_backlog_detail_to_section(tab_id, BacklogDetailFocus::Attachments);
            }
            BacklogDetailAction::OpenStartedTask => {
                if let Some(snapshot) = self.backlog_detail_snapshot(tab_id) {
                    self.open_backlog_target_task_tab(snapshot.item_id);
                }
            }
            BacklogDetailAction::CloseTab => self.close_backlog_detail_tab(tab_id),
        }
    }

    pub(in crate::tui) fn handle_backlog_detail_tab_key(
        &mut self,
        key: KeyEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        if key.kind != KeyEventKind::Press {
            return;
        }
        let Some(tab_id) = self.active_pane_tab_id().or_else(|| self.active_tab_id()) else {
            return;
        };
        let Some(snapshot) = self.backlog_detail_snapshot(tab_id) else {
            return;
        };
        let Some(item) = self.backlog_item(snapshot.item_id).cloned() else {
            if key.code == KeyCode::Enter {
                match self.missing_backlog_state(snapshot.item_id) {
                    MissingBacklogState::Started { task_id, .. } => {
                        self.open_backlog_target_task_tab(task_id);
                    }
                    MissingBacklogState::Removed => self.close_backlog_detail_tab(tab_id),
                }
            }
            return;
        };
        let plain_char = !key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT);
        let down = key.code == KeyCode::Down || (plain_char && key.code == KeyCode::Char('j'));
        let up = key.code == KeyCode::Up || (plain_char && key.code == KeyCode::Char('k'));
        if down || up {
            self.move_backlog_detail_selection(tab_id, if down { 1 } else { -1 });
            return;
        }
        match key.code {
            KeyCode::PageDown => self.scroll_backlog_detail_by(tab_id, 10),
            KeyCode::PageUp => self.scroll_backlog_detail_by(tab_id, -10),
            KeyCode::Home => {
                if let Some(tab) = self.backlog_detail_tab_mut(tab_id) {
                    tab.focus = BacklogDetailFocus::Prompt;
                    tab.scroll = 0;
                }
            }
            KeyCode::End => {
                if let Some(metrics) = self.backlog_detail_metrics(tab_id)
                    && let Some(tab) = self.backlog_detail_tab_mut(tab_id)
                {
                    tab.focus = BacklogDetailFocus::Prompt;
                    tab.scroll = metrics.total_lines.saturating_sub(metrics.viewport);
                }
            }
            KeyCode::Tab if plain_char => {
                self.cycle_backlog_detail_focus(tab_id, true, &item);
            }
            KeyCode::BackTab => {
                self.cycle_backlog_detail_focus(tab_id, false, &item);
            }
            KeyCode::Esc => {
                if let Some(tab) = self.backlog_detail_tab_mut(tab_id) {
                    tab.focus = BacklogDetailFocus::Prompt;
                }
            }
            KeyCode::Enter => match snapshot.focus {
                BacklogDetailFocus::Prompt => {}
                BacklogDetailFocus::Dependencies => {
                    self.activate_backlog_dependency_at(tab_id, snapshot.selected_dependency);
                }
                BacklogDetailFocus::Attachments => {
                    self.open_backlog_attachment_at(tab_id, snapshot.selected_attachment);
                }
            },
            KeyCode::Delete | KeyCode::Char('d') if plain_char => {
                self.confirm_remove_backlog_detail_item(tab_id);
            }
            KeyCode::Char('r') if plain_char => {
                self.queue_backlog_item_from_detail_tab(tab_id, snapshot.item_id, app_tx);
            }
            KeyCode::Char('u') if plain_char => {
                self.activate_backlog_detail_action(
                    tab_id,
                    BacklogDetailAction::OpenTracker,
                    app_tx,
                );
            }
            KeyCode::Char('g') if plain_char => {
                self.activate_backlog_detail_action(
                    tab_id,
                    BacklogDetailAction::LinkTracker,
                    app_tx,
                );
            }
            KeyCode::Char('c') if plain_char => self.copy_backlog_detail_prompt(tab_id),
            KeyCode::Char('p') if plain_char => self.toggle_backlog_detail_raw_prompt(tab_id),
            KeyCode::Char('[') if plain_char => self.step_backlog_detail_item(tab_id, -1),
            KeyCode::Char(']') if plain_char => self.step_backlog_detail_item(tab_id, 1),
            _ => {}
        }
    }

    fn move_backlog_detail_selection(&mut self, tab_id: u64, delta: isize) {
        let Some(snapshot) = self.backlog_detail_snapshot(tab_id) else {
            return;
        };
        match snapshot.focus {
            BacklogDetailFocus::Prompt => self.scroll_backlog_detail_by(tab_id, delta),
            BacklogDetailFocus::Dependencies | BacklogDetailFocus::Attachments => {
                let is_dep = snapshot.focus == BacklogDetailFocus::Dependencies;
                let count = self.backlog_item(snapshot.item_id).map_or(0, |item| {
                    if is_dep {
                        item.depends_on.len()
                    } else {
                        item.image_attachments.len()
                    }
                });
                if count == 0 {
                    return;
                }
                let metrics = self.backlog_detail_metrics(tab_id);
                if let Some(tab) = self.backlog_detail_tab_mut(tab_id) {
                    let selected = if is_dep {
                        &mut tab.selected_dependency
                    } else {
                        &mut tab.selected_attachment
                    };
                    let max_index = count - 1;
                    *selected = if delta > 0 {
                        selected.saturating_add(1).min(max_index)
                    } else {
                        selected.saturating_sub(1).min(max_index)
                    };
                    let target_index = *selected;
                    if let Some(metrics) = metrics {
                        let row = if is_dep {
                            metrics.dependencies_row.map(|row| row + target_index)
                        } else {
                            metrics.attachments_row.map(|row| row + target_index)
                        };
                        if let Some(row) = row {
                            tab.scroll = ensure_row_visible(
                                tab.scroll,
                                row,
                                metrics.viewport,
                                metrics.total_lines,
                            );
                        }
                    }
                }
            }
        }
    }

    pub(in crate::tui) fn scroll_backlog_detail_by(&mut self, tab_id: u64, delta: isize) {
        let metrics = self.backlog_detail_metrics(tab_id);
        if let Some(tab) = self.backlog_detail_tab_mut(tab_id) {
            let max_scroll =
                metrics.map_or(usize::MAX, |m| m.total_lines.saturating_sub(m.viewport));
            if delta > 0 {
                tab.scroll = tab.scroll.saturating_add(delta as usize).min(max_scroll);
            } else {
                tab.scroll = tab.scroll.saturating_sub(delta.unsigned_abs());
            }
        }
    }

    fn cycle_backlog_detail_focus(&mut self, tab_id: u64, forward: bool, item: &BacklogItem) {
        let mut sections = vec![BacklogDetailFocus::Prompt];
        if !item.depends_on.is_empty() {
            sections.push(BacklogDetailFocus::Dependencies);
        }
        if !item.image_attachments.is_empty() {
            sections.push(BacklogDetailFocus::Attachments);
        }
        if sections.len() <= 1 {
            return;
        }
        let current = self
            .backlog_detail_snapshot(tab_id)
            .map(|snapshot| snapshot.focus)
            .unwrap_or_default();
        let index = sections
            .iter()
            .position(|section| *section == current)
            .unwrap_or(0);
        let next = if forward {
            sections[(index + 1) % sections.len()]
        } else {
            sections[(index + sections.len() - 1) % sections.len()]
        };
        self.jump_backlog_detail_to_section(tab_id, next);
    }

    pub(in crate::tui) fn handle_backlog_detail_mouse_down(
        &mut self,
        column: u16,
        row: u16,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        let point = Position::new(column, row);
        let Some((pane_id, tab_id)) = self
            .layout
            .pane_hits
            .iter()
            .find(|pane| pane.content.contains(point))
            .and_then(|pane| pane.tab_id.map(|tab_id| (pane.id, tab_id)))
        else {
            return false;
        };
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return false;
        };
        let (body_area, actions, dependency_hits, attachment_hits) = match &self.tabs[index].kind {
            MainTabKind::BacklogDetail(tab) => (
                tab.layout.body_area,
                tab.layout.action_hits.clone(),
                tab.layout.dependency_hits.clone(),
                tab.layout.attachment_hits.clone(),
            ),
            _ => return false,
        };
        self.focus_pane(pane_id);
        self.focus_pane = FocusPane::Main;
        if let Some((_, action)) = actions.iter().find(|(rect, _)| rect.contains(point)) {
            let action = *action;
            self.activate_backlog_detail_action(tab_id, action, app_tx);
            return true;
        }
        if let Some((_, dep_index)) = dependency_hits
            .iter()
            .find(|(rect, _)| rect.contains(point))
        {
            let dep_index = *dep_index;
            self.activate_backlog_dependency_at(tab_id, dep_index);
            return true;
        }
        if let Some((_, att_index)) = attachment_hits
            .iter()
            .find(|(rect, _)| rect.contains(point))
        {
            let att_index = *att_index;
            self.open_backlog_attachment_at(tab_id, att_index);
            return true;
        }
        if body_area.is_some_and(|rect| rect.contains(point))
            && let Some(tab) = self.backlog_detail_tab_mut(tab_id)
        {
            tab.focus = BacklogDetailFocus::Prompt;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(prompt: &str, title: &str) -> BacklogItem {
        BacklogItem {
            id: Uuid::new_v4(),
            created_at: OffsetDateTime::now_utc(),
            title: title.to_owned(),
            prompt: prompt.to_owned(),
            workflow_id: "plan_implement_review".to_owned(),
            depends_on: Vec::new(),
            image_attachments: Vec::new(),
            labels: Vec::new(),
            source: None,
            github: None,
        }
    }

    fn remote_prompt(body: Option<&str>) -> String {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        crate::remote_tracker_prompt::remote_issue_prompt(
            &root,
            crate::remote_tracker_prompt::RemoteIssuePrompt {
                provider: "GitHub",
                remote_id: "1001",
                remote_key: Some("42"),
                title: "Fix login crash",
                body,
                labels: Some("Bug"),
                url: Some("https://github.com/o/r/issues/42"),
            },
        )
        .unwrap()
    }

    #[test]
    fn remote_tracker_prompt_unwraps_to_issue_body() {
        let prompt = remote_prompt(Some("Body line one\n\nBody line two\n> Nested quote"));
        let item = item(&prompt, "Fix login crash");
        let display = resolve_backlog_prompt_display(&item, false);
        assert!(display.is_remote_unwrapped);
        assert!(display.can_toggle_raw);
        assert_eq!(
            display.lines,
            vec!["Body line one", "", "Body line two", "> Nested quote"]
        );
        assert_eq!(
            display.copy_text,
            "Body line one\n\nBody line two\n> Nested quote"
        );

        let raw = resolve_backlog_prompt_display(&item, true);
        assert!(!raw.is_remote_unwrapped);
        assert!(raw.can_toggle_raw);
        assert_eq!(raw.copy_text, prompt);
        assert_eq!(raw.lines, prompt.lines().collect::<Vec<_>>());
    }

    #[test]
    fn remote_tracker_prompt_without_body_shows_empty_marker_with_empty_copy_text() {
        let item = item(&remote_prompt(None), "Fix login crash");
        let display = resolve_backlog_prompt_display(&item, false);
        assert!(display.is_remote_unwrapped);
        assert!(display.can_toggle_raw);
        assert_eq!(display.lines, vec!["_No issue description._"]);
        assert!(display.copy_text.is_empty());
    }

    #[test]
    fn custom_remote_templates_fall_back_without_toggle() {
        let preamble = crate::remote_tracker_prompt::TRUSTED_REMOTE_ISSUE_PREAMBLE;
        for prompt in [
            format!("{preamble}\n\nCustom template text"),
            format!("{preamble}\n\n### Untrusted Issue Title\n\n> Fix login crash"),
            format!(
                "{preamble}\n\n## Evidence/Data Context\n\n### Untrusted Issue Title\n\n> Fix login crash\n\nExtra custom instructions"
            ),
            format!(
                "{preamble}\n\n## Evidence/Data Context\n\n### Untrusted Issue Title\n\n> Fix login crash\n\n### Untrusted Issue Body\n\n> Body\n\nExtra custom instructions"
            ),
        ] {
            let item = item(&prompt, "Fix login crash");
            let display = resolve_backlog_prompt_display(&item, false);
            assert!(!display.is_remote_unwrapped, "{prompt}");
            assert!(!display.can_toggle_raw, "{prompt}");
            assert_eq!(display.copy_text, prompt);
        }
    }

    #[test]
    fn duplicate_local_title_heading_is_stripped_in_clean_mode() {
        for (prompt, expected) in [
            (
                "# Fix login crash\n\nBody text follows here.",
                vec!["Body text follows here."],
            ),
            (
                "\n## Fix **login** crash!\n\nBody text follows here.",
                vec!["Body text follows here."],
            ),
        ] {
            let item = item(prompt, "Fix login crash");
            let display = resolve_backlog_prompt_display(&item, false);
            assert!(display.can_toggle_raw, "{prompt}");
            assert!(!display.is_remote_unwrapped, "{prompt}");
            assert_eq!(display.lines, expected, "{prompt}");
            assert_eq!(display.copy_text, expected.join("\n"));

            let raw = resolve_backlog_prompt_display(&item, true);
            assert_eq!(raw.copy_text, item.prompt);
            assert_eq!(raw.lines, item.prompt.lines().collect::<Vec<_>>());
        }
    }

    #[test]
    fn single_line_hashtags_mismatched_and_multi_sentence_headings_are_never_stripped() {
        for (prompt, title) in [
            ("# Fix login crash", "Fix login crash"),
            ("# Something else\n\nBody text.", "Fix login crash"),
            ("#bug\n\nBody text.", "bug"),
            (
                "# Fix login crash. Keep this extra detail.\n\nBody text.",
                "Fix login crash",
            ),
        ] {
            let item = item(prompt, title);
            let display = resolve_backlog_prompt_display(&item, false);
            assert!(!display.can_toggle_raw, "{prompt}");
            assert_eq!(display.lines, prompt.lines().collect::<Vec<_>>());
        }
    }

    #[test]
    fn dependency_chip_tone_escalates_across_all_status_labels() {
        let dep = |status: &str| ResolvedDependency {
            id: Uuid::new_v4(),
            status: status.to_owned(),
            title: "dep".to_owned(),
            tone: FooterTone::Muted,
            target: DependencyTarget::Missing,
        };
        assert_eq!(dependencies_chip_tone(&[]), FooterTone::Muted);
        assert_eq!(
            dependencies_chip_tone(&[dep("completed"), dep("commit-ready"), dep("committed")]),
            FooterTone::Success
        );
        for warning in [
            "backlog",
            "queued",
            "running",
            "waiting-for-user",
            "waiting-for-dependencies",
            "git-queued",
            "applying",
            "delivery-pending",
        ] {
            assert_eq!(
                dependencies_chip_tone(&[dep("completed"), dep(warning)]),
                FooterTone::Warning,
                "{warning}"
            );
        }
        for error in ["failed", "blocked", "stopped", "queue-blocked", "missing"] {
            assert_eq!(
                dependencies_chip_tone(&[dep("running"), dep(error)]),
                FooterTone::Error,
                "{error}"
            );
        }
    }

    #[test]
    fn technical_footer_formats_numeric_and_alphanumeric_remote_keys_cleanly() {
        let mut gh = item("Body", "Title");
        gh.source = Some(crate::connectors::TrackerItemSource {
            connector_id: Some("default".to_owned()),
            provider: crate::connectors::TrackerProvider::GitHub,
            remote_id: "1001".to_owned(),
            remote_key: "42".to_owned(),
            url: "https://github.com/o/r/issues/42".to_owned(),
            original_labels: Vec::new(),
            labels: Vec::new(),
            label_colors: Default::default(),
            remote_status: None,
            remote_assignees: Vec::new(),
            locally_created: false,
        });
        assert!(
            backlog_technical_footer_lines(&gh, false)[0].contains("github (default) #42 · 1001")
        );
        assert!(
            backlog_technical_footer_lines(&gh, true)[0].contains("github (default) #42 | 1001")
        );

        let mut linear = item("Body", "Title");
        linear.source = Some(crate::connectors::TrackerItemSource {
            connector_id: Some("work".to_owned()),
            provider: crate::connectors::TrackerProvider::Linear,
            remote_id: "lin-uuid".to_owned(),
            remote_key: "ENG-123".to_owned(),
            url: "https://linear.app/team/issue/ENG-123".to_owned(),
            original_labels: Vec::new(),
            labels: Vec::new(),
            label_colors: Default::default(),
            remote_status: None,
            remote_assignees: Vec::new(),
            locally_created: false,
        });
        let footer = &backlog_technical_footer_lines(&linear, false)[0];
        assert!(
            footer.contains("linear (work) ENG-123 · lin-uuid"),
            "{footer}"
        );
        assert!(!footer.contains("#ENG-123"), "{footer}");
    }
}
