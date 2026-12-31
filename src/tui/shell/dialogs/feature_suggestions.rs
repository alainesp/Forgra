//! Feature Suggestions dialog: view model, responsive layout, and rendering.
//!
//! The list and the selected detail document are built once per frame from
//! in-memory data. Generated chrome stays separate from model-provided
//! Markdown: each rationale/evidence field is rendered as its own Markdown
//! block with the active palette, so model fences or headings cannot swallow
//! or alter the generated labels.
use super::*;
use crate::workflows::types::ResearchEvidenceKind;

pub(super) const SPLIT_MIN_INNER_WIDTH: usize = 88;
pub(super) const SPLIT_LIST_MIN_WIDTH: usize = 34;
pub(super) const SPLIT_LIST_MAX_WIDTH: usize = 40;
pub(super) const SPLIT_GUTTER_WIDTH: usize = 3;
pub(super) const SPLIT_DETAIL_MIN_WIDTH: usize = 50;
pub(super) const DIALOG_MAX_HEIGHT: u16 = 36;

fn action_labels() -> (usize, usize) {
    (
        display_width(FEATURE_SUGGESTIONS_ADD_LABEL),
        display_width(FEATURE_SUGGESTIONS_ADDED_LABEL),
    )
}

/// Width reserved for the widest action label so Add -> Added never reflows.
pub(super) fn reserved_action_width() -> usize {
    let (add, added) = action_labels();
    add.max(added)
}

pub(super) fn action_label(added: bool) -> &'static str {
    if added {
        FEATURE_SUGGESTIONS_ADDED_LABEL
    } else {
        FEATURE_SUGGESTIONS_ADD_LABEL
    }
}

/// Split geometry for an inner width: `Some((list, detail))` when at least
/// 34 list columns, a 3-column gutter, and 50 detail columns fit.
pub(super) fn split_layout(inner_width: usize) -> Option<(usize, usize)> {
    if inner_width < SPLIT_MIN_INNER_WIDTH {
        return None;
    }
    let list = (inner_width / 3).clamp(SPLIT_LIST_MIN_WIDTH, SPLIT_LIST_MAX_WIDTH);
    let detail = inner_width
        .saturating_sub(list)
        .saturating_sub(SPLIT_GUTTER_WIDTH);
    if detail < SPLIT_DETAIL_MIN_WIDTH {
        return None;
    }
    Some((list, detail))
}

pub(super) fn stable_width(area_width: u16) -> u16 {
    if area_width == 0 {
        return 0;
    }
    area_width
        .saturating_sub(4)
        .clamp(
            FEATURE_SUGGESTIONS_DIALOG_MIN_WIDTH,
            FEATURE_SUGGESTIONS_DIALOG_MAX_WIDTH,
        )
        .min(area_width)
}

/// Preferred height from the terminal area only, capped at a readable target.
/// Never derived from the selected suggestion's content.
pub(super) fn stable_height(area_height: u16) -> u16 {
    if area_height == 0 {
        return 0;
    }
    area_height
        .saturating_sub(4)
        .clamp(1, DIALOG_MAX_HEIGHT)
        .min(area_height)
}

pub(super) fn stable_popup_rect(area: Rect, anchor: Option<&DialogAnchor>) -> Rect {
    let rect = centered_rect(stable_width(area.width), stable_height(area.height), area);
    if let Some(anchor) = anchor
        && let Some(placed) = anchored_popup_rect(area, anchor.card_area, rect)
    {
        return placed;
    }
    rect
}

pub(super) fn is_visible(
    filter: FeatureSuggestionFilter,
    item: &FeatureSuggestionDialogItem,
) -> bool {
    match filter {
        FeatureSuggestionFilter::All => true,
        FeatureSuggestionFilter::Sourced => item
            .suggestion
            .evidence
            .iter()
            .any(|evidence| evidence.url.is_some()),
    }
}

pub(super) fn visible_indices(dialog: &FeatureSuggestionsDialog) -> Vec<usize> {
    dialog
        .features
        .iter()
        .enumerate()
        .filter_map(|(index, item)| is_visible(dialog.filter, item).then_some(index))
        .collect()
}

pub(super) fn sourced_count(dialog: &FeatureSuggestionsDialog) -> usize {
    dialog
        .features
        .iter()
        .filter(|item| {
            item.suggestion
                .evidence
                .iter()
                .any(|evidence| evidence.url.is_some())
        })
        .count()
}

pub(super) fn visible_unadded_count(dialog: &FeatureSuggestionsDialog) -> usize {
    visible_indices(dialog)
        .into_iter()
        .filter(|index| dialog.features.get(*index).is_some_and(|item| !item.added))
        .count()
}

pub(super) fn source_category(item: &FeatureSuggestionDialogItem) -> &'static str {
    if item
        .suggestion
        .evidence
        .iter()
        .any(|evidence| evidence.url.is_some())
    {
        "Sourced"
    } else {
        "Local"
    }
}

pub(super) fn evidence_kind_label(kind: ResearchEvidenceKind) -> &'static str {
    match kind {
        ResearchEvidenceKind::External => "External source",
        ResearchEvidenceKind::LocalInference => "Local inference",
    }
}

pub(super) fn metadata_text(item: &FeatureSuggestionDialogItem) -> String {
    format!(
        "{} · {} evidence",
        source_category(item),
        item.suggestion.evidence.len()
    )
}

pub(super) fn detail_metadata_text(item: &FeatureSuggestionDialogItem) -> String {
    format!(
        "Score {}/100 · {}",
        item.suggestion.score.clamp(1, 100),
        metadata_text(item)
    )
}

/// Human-readable counts for the interior header.
pub(super) fn header_counts(dialog: &FeatureSuggestionsDialog) -> String {
    let total = dialog.features.len();
    let shown = visible_indices(dialog).len();
    let added = dialog.features.iter().filter(|item| item.added).count();
    let noun = if total == 1 {
        "suggestion"
    } else {
        "suggestions"
    };
    format!("{total} {noun} · {shown} shown · {added} added")
}

pub(super) fn clamp_scroll(scroll: usize, row_count: usize, viewport: usize) -> usize {
    scroll.min(max_scroll(row_count, viewport))
}

pub(super) fn max_scroll(row_count: usize, viewport: usize) -> usize {
    if viewport == 0 {
        return row_count;
    }
    row_count.saturating_sub(viewport)
}

pub(super) fn scroll_by(scroll: usize, delta: isize, row_count: usize, viewport: usize) -> usize {
    let max = max_scroll(row_count, viewport);
    if delta < 0 {
        scroll.saturating_sub(delta.unsigned_abs())
    } else {
        scroll.saturating_add(delta as usize).min(max)
    }
}

/// Keep `[start, end)` visible, preferring to show the start when the range
/// is taller than the viewport.
pub(super) fn ensure_visible(scroll: usize, viewport: usize, start: usize, end: usize) -> usize {
    let viewport = viewport.max(1);
    if end <= start {
        return scroll;
    }
    if start < scroll {
        return start;
    }
    if end - start >= viewport {
        return start;
    }
    if end > scroll.saturating_add(viewport) {
        return end.saturating_sub(viewport);
    }
    scroll
}

/// `(thumb_start, thumb_len)` inside a viewport of `viewport` rows, or
/// `None` when everything fits and no scrollbar is shown.
pub(super) fn scrollbar_geometry(
    viewport: usize,
    row_count: usize,
    scroll: usize,
) -> Option<(usize, usize)> {
    if viewport == 0 || row_count <= viewport {
        return None;
    }
    let len = ((viewport * viewport) / row_count).max(1).min(viewport);
    // row_count > viewport here, so max >= 1 and the division is safe.
    let max = row_count - viewport;
    let start = scroll.min(max) * (viewport - len) / max;
    Some((start.min(viewport - len), len))
}

pub(super) fn position_text(scroll: usize, viewport: usize, row_count: usize) -> String {
    let start = if row_count == 0 { 0 } else { scroll + 1 };
    let end = scroll.saturating_add(viewport).min(row_count);
    format!("{start}–{end} of {row_count}")
}

/// Wrap a title to at most two lines; the second line carries an ellipsis
/// when the complete title does not fit.
pub(super) fn wrap_title(title: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let title = title.trim();
    if title.is_empty() {
        return vec![String::new()];
    }
    let wrapped = dialog_wrap_plain_lines(title, width);
    if wrapped.len() <= 2 {
        return wrapped;
    }
    let rest = wrapped[1..].join(" ");
    vec![wrapped[0].clone(), truncate_display_width(&rest, width)]
}

pub(super) struct EntryGeometry {
    pub(super) title_lines: Vec<String>,
    pub(super) meta: String,
    pub(super) stacked_action: bool,
    pub(super) title_x: usize,
    pub(super) score_text: String,
    pub(super) height: usize,
    /// Row offset of the action within the entry.
    pub(super) action_row: usize,
}

/// Row geometry for one two-line list entry at a given list width. Pure text
/// layout (no styles) so handlers can compute heights without a palette.
pub(super) fn entry_geometry(
    index: usize,
    item: &FeatureSuggestionDialogItem,
    list_width: usize,
) -> EntryGeometry {
    let list_width = list_width.max(1);
    let rank = format!("{:02}", index + 1);
    let score_text = format!("{}/100", item.suggestion.score.clamp(1, 100));
    // marker(1) + space(1) + rank + space(1)
    let title_x = 2 + display_width(&rank) + 1;
    let first_title_width = list_width
        .saturating_sub(title_x)
        .saturating_sub(display_width(&score_text))
        .saturating_sub(1)
        .max(1);
    let title_lines = wrap_title(&item.suggestion.title, first_title_width);
    let meta = metadata_text(item);
    let reserved = reserved_action_width();
    let inline_meta_width = list_width
        .saturating_sub(title_x)
        .saturating_sub(reserved)
        .saturating_sub(1);
    let stacked_action = inline_meta_width < 4 || display_width(&meta) > inline_meta_width;
    let action_row = if stacked_action {
        title_lines.len() + 1
    } else {
        title_lines.len()
    };
    EntryGeometry {
        height: action_row + 1,
        title_lines,
        meta,
        stacked_action,
        title_x,
        score_text,
        action_row,
    }
}

pub(super) fn entry_row_range(
    dialog: &FeatureSuggestionsDialog,
    visible: &[usize],
    target: usize,
    list_width: usize,
) -> Option<(usize, usize)> {
    let mut start = 0_usize;
    for &index in visible {
        let item = dialog.features.get(index)?;
        let height = entry_geometry(index, item, list_width).height;
        if index == target {
            return Some((start, start + height));
        }
        start += height;
    }
    None
}

/// Appends generated rows and independently rendered Markdown blocks while
/// tracking embedded-image offsets in `slots`.
pub(super) struct DocumentBuilder {
    pub(super) lines: Vec<Line<'static>>,
    pub(super) slots: model_images::Slots,
}

impl DocumentBuilder {
    pub(super) fn new() -> Self {
        Self {
            lines: Vec::new(),
            slots: model_images::Slots::default(),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.lines.len()
    }

    pub(super) fn push_line(&mut self, line: Line<'static>) {
        self.lines.push(line);
    }

    pub(super) fn push_blank(&mut self) {
        self.lines.push(Line::default());
    }

    pub(super) fn push_label(&mut self, text: String, palette: ThemePalette) {
        self.lines.push(Line::styled(
            text,
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
        ));
    }

    /// Render one Markdown field as its own block with the active palette
    /// and icon mode. Never uses the default palette.
    pub(super) fn append_markdown(
        &mut self,
        field: &str,
        width: usize,
        palette: ThemePalette,
        icon_mode: IconMode,
    ) {
        let width = width.max(1);
        let doc = assistant_preview(
            field,
            palette,
            MarkdownPreviewOptions {
                max_width: Some(width),
                ascii: icon_mode == IconMode::Ascii,
                color: true,
            },
        );
        let base = self.lines.len();
        let documents = [(base, doc)];
        self.slots.collect(&documents);
        for (_, doc) in documents {
            self.lines.extend(doc.text.lines);
        }
    }

    pub(super) fn append_wrapped_muted(&mut self, text: &str, width: usize, palette: ThemePalette) {
        let line = Line::styled(text.to_owned(), palette.muted_style());
        self.lines.extend(soft_wrap_line(
            &line,
            width.max(1).min(u16::MAX as usize) as u16,
        ));
    }
}

pub(super) fn append_detail_sections(
    builder: &mut DocumentBuilder,
    item: &FeatureSuggestionDialogItem,
    width: usize,
    palette: ThemePalette,
    icon_mode: IconMode,
) {
    builder.push_label("WHY IT MATTERS".to_owned(), palette);
    builder.append_markdown(&item.suggestion.rationale, width, palette, icon_mode);
    if item.suggestion.evidence.is_empty() {
        builder.push_blank();
        builder.append_wrapped_muted("No supporting evidence was cited.", width, palette);
        return;
    }
    builder.push_blank();
    builder.push_label(
        format!("EVIDENCE ({})", item.suggestion.evidence.len()),
        palette,
    );
    for (offset, evidence) in item.suggestion.evidence.iter().enumerate() {
        builder.push_blank();
        builder.push_line(Line::styled(
            format!("{} · {}", offset + 1, evidence_kind_label(evidence.kind)),
            palette.muted_style(),
        ));
        builder.append_markdown(&evidence.summary, width, palette, icon_mode);
        if let Some(url) = evidence
            .url
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty())
        {
            builder.append_wrapped_muted(url, width, palette);
        }
    }
}

/// Pinned detail header rows: full title, compact metadata, then a rule.
pub(super) fn detail_header_lines(
    item: &FeatureSuggestionDialogItem,
    width: usize,
    palette: ThemePalette,
) -> Vec<Line<'static>> {
    let width = width.max(1);
    let mut lines = soft_wrap_line(
        &Line::styled(
            item.suggestion.title.trim().to_owned(),
            Style::default()
                .fg(palette.text)
                .add_modifier(Modifier::BOLD),
        ),
        width.min(u16::MAX as usize) as u16,
    );
    if lines.is_empty() {
        lines.push(Line::default());
    }
    lines.push(Line::styled(
        truncate_display_width(&detail_metadata_text(item), width),
        palette.muted_style(),
    ));
    lines.push(Line::styled(
        "─".repeat(width),
        Style::default().fg(palette.separator),
    ));
    lines
}

fn action_style(added: bool, palette: ThemePalette) -> Style {
    if added {
        palette.muted_style()
    } else {
        Style::default()
            .fg(palette.success)
            .add_modifier(Modifier::BOLD)
    }
}

fn pad_to_width(text: &str, width: usize) -> String {
    let used = display_width(text);
    if used >= width {
        truncate_display_width(text, width)
    } else {
        format!("{}{}", " ".repeat(width - used), text)
    }
}

/// Rendered list entry: styled lines plus the action hit offset within the
/// list pane `(row, x, width)`.
pub(super) struct RenderedEntry {
    pub(super) index: usize,
    pub(super) start: usize,
    pub(super) lines: Vec<Line<'static>>,
    pub(super) action_at: (usize, usize, usize),
}

pub(super) fn render_entry_lines(
    index: usize,
    item: &FeatureSuggestionDialogItem,
    list_width: usize,
    selected: bool,
    palette: ThemePalette,
    icon_mode: IconMode,
) -> RenderedEntry {
    let geometry = entry_geometry(index, item, list_width);
    let reserved = reserved_action_width();
    let marker = if !selected {
        " "
    } else if icon_mode == IconMode::Ascii {
        ">"
    } else {
        "▌"
    };
    let marker_style = if selected {
        Style::default().fg(palette.accent)
    } else {
        Style::default()
    };
    let rank = format!("{:02}", index + 1);
    let title_style = if selected {
        Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::BOLD)
    } else {
        palette.text_style()
    };
    let mut lines = Vec::new();
    for (row, segment) in geometry.title_lines.iter().enumerate() {
        let mut spans = if row == 0 {
            vec![
                Span::styled(marker.to_owned(), marker_style),
                Span::raw(" "),
                Span::styled(rank.clone(), palette.muted_style()),
                Span::raw(" "),
                Span::styled(segment.clone(), title_style),
            ]
        } else {
            vec![
                Span::raw(" ".repeat(geometry.title_x)),
                Span::styled(segment.clone(), title_style),
            ]
        };
        if row == 0 {
            let used = geometry.title_x + display_width(segment);
            let score_x = list_width
                .saturating_sub(display_width(&geometry.score_text))
                .max(used + 1);
            if score_x > used {
                spans.push(Span::raw(" ".repeat(score_x - used)));
            }
            spans.push(Span::styled(
                geometry.score_text.clone(),
                palette.muted_style(),
            ));
        }
        lines.push(Line::from(spans));
    }
    let label = action_label(item.added);
    let style = action_style(item.added, palette);
    let meta = truncate_display_width(
        &geometry.meta,
        if geometry.stacked_action {
            list_width.saturating_sub(geometry.title_x).max(1)
        } else {
            list_width
                .saturating_sub(geometry.title_x)
                .saturating_sub(reserved)
                .saturating_sub(1)
                .max(1)
        },
    );
    let meta_width = display_width(&meta);
    let mut meta_spans = vec![
        Span::raw(" ".repeat(geometry.title_x)),
        Span::styled(meta, palette.muted_style()),
    ];
    if !geometry.stacked_action {
        let gap = list_width
            .saturating_sub(geometry.title_x)
            .saturating_sub(meta_width)
            .saturating_sub(reserved);
        if gap > 0 {
            meta_spans.push(Span::raw(" ".repeat(gap)));
        }
        meta_spans.push(Span::styled(pad_to_width(label, reserved), style));
    }
    lines.push(Line::from(meta_spans));
    if geometry.stacked_action {
        lines.push(Line::from(vec![
            Span::raw(" ".repeat(list_width.saturating_sub(reserved))),
            Span::styled(pad_to_width(label, reserved), style),
        ]));
    }
    let action_x = list_width.saturating_sub(reserved);
    RenderedEntry {
        index,
        start: 0,
        lines,
        action_at: (geometry.action_row, action_x, reserved),
    }
}

pub(super) fn filter_marker(active: bool, icon_mode: IconMode) -> &'static str {
    match (active, icon_mode == IconMode::Ascii) {
        (true, true) => "*",
        (false, true) => "o",
        (true, false) => "●",
        (false, false) => "○",
    }
}

pub(super) fn filter_label(
    filter: FeatureSuggestionFilter,
    dialog: &FeatureSuggestionsDialog,
    icon_mode: IconMode,
) -> String {
    let active = dialog.filter == filter;
    let marker = filter_marker(active, icon_mode);
    match filter {
        FeatureSuggestionFilter::All => format!("{marker} All {}", dialog.features.len()),
        FeatureSuggestionFilter::Sourced => {
            format!("{marker} With sources {}", sourced_count(dialog))
        }
    }
}

pub(super) fn add_all_label(dialog: &FeatureSuggestionsDialog) -> String {
    format!("[ Add All {} ]", visible_unadded_count(dialog))
}

pub(super) struct HeaderRender {
    pub(super) lines: Vec<Line<'static>>,
    pub(super) filter_all: Option<(usize, usize, usize)>,
    pub(super) filter_sourced: Option<(usize, usize, usize)>,
    pub(super) add_all: Option<(usize, usize, usize)>,
}

pub(super) fn render_header(
    dialog: &FeatureSuggestionsDialog,
    width: usize,
    palette: ThemePalette,
    icon_mode: IconMode,
) -> HeaderRender {
    let width = width.max(1);
    let counts = header_counts(dialog);
    let all_label = filter_label(FeatureSuggestionFilter::All, dialog, icon_mode);
    let sourced_label = filter_label(FeatureSuggestionFilter::Sourced, dialog, icon_mode);
    let add_all = add_all_label(dialog);
    let unadded = visible_unadded_count(dialog);
    let all_style = if dialog.filter == FeatureSuggestionFilter::All {
        Style::default()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        palette.muted_style()
    };
    let sourced_style = if dialog.filter == FeatureSuggestionFilter::Sourced {
        Style::default()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        palette.muted_style()
    };
    let add_all_style = if unadded == 0 {
        palette.muted_style()
    } else {
        Style::default()
            .fg(palette.success)
            .add_modifier(Modifier::BOLD)
    };
    let single_width = display_width(&counts)
        + 2
        + display_width(&all_label)
        + 1
        + display_width(&sourced_label)
        + 2
        + display_width(&add_all);
    let single = single_width <= width;
    let (lines, hits_all, hits_sourced, hits_add_all) = if single {
        let mut spans = vec![
            Span::styled(counts.clone(), palette.muted_style()),
            Span::raw("  "),
        ];
        let x_all = display_width(&counts) + 2;
        spans.push(Span::styled(all_label.clone(), all_style));
        let hit_all = Some((0, x_all, display_width(&all_label)));
        spans.push(Span::raw(" "));
        let x_sourced = x_all + display_width(&all_label) + 1;
        spans.push(Span::styled(sourced_label.clone(), sourced_style));
        let hit_sourced = Some((0, x_sourced, display_width(&sourced_label)));
        spans.push(Span::raw("  "));
        let x_add = x_sourced + display_width(&sourced_label) + 2;
        spans.push(Span::styled(add_all.clone(), add_all_style));
        let hit_add = (unadded > 0).then_some((0, x_add, display_width(&add_all)));
        (vec![Line::from(spans)], hit_all, hit_sourced, hit_add)
    } else {
        let row1 = Line::styled(
            truncate_display_width(&counts, width),
            palette.muted_style(),
        );
        let mut spans = vec![Span::styled(all_label.clone(), all_style)];
        let hit_all = Some((1, 0, display_width(&all_label)));
        spans.push(Span::raw(" "));
        let x_sourced = display_width(&all_label) + 1;
        spans.push(Span::styled(sourced_label.clone(), sourced_style));
        let hit_sourced = Some((1, x_sourced, display_width(&sourced_label)));
        let used = x_sourced + display_width(&sourced_label);
        let gap = width
            .saturating_sub(used)
            .saturating_sub(display_width(&add_all));
        if gap > 0 {
            spans.push(Span::raw(" ".repeat(gap)));
        }
        let x_add = used + gap;
        spans.push(Span::styled(add_all.clone(), add_all_style));
        let hit_add = (unadded > 0).then_some((1, x_add, display_width(&add_all)));
        (vec![row1, Line::from(spans)], hit_all, hit_sourced, hit_add)
    };
    HeaderRender {
        lines,
        filter_all: hits_all,
        filter_sourced: hits_sourced,
        add_all: hits_add_all,
    }
}

pub(super) fn footer_plain() -> &'static str {
    "↑↓ Select · PgUp/PgDn Read · Enter Add · f Filter · a Add All · Esc Close"
}

fn footer_units() -> [(&'static str, &'static str); 6] {
    [
        ("↑↓", "Select"),
        ("PgUp/PgDn", "Read"),
        ("Enter", "Add"),
        ("f", "Filter"),
        ("a", "Add All"),
        ("Esc", "Close"),
    ]
}

/// Greedy packing of whole hints, so a key and its label never split
/// across footer rows.
fn pack_footer(width: usize) -> Vec<Vec<usize>> {
    let width = width.max(1);
    let mut rows: Vec<Vec<usize>> = Vec::new();
    let mut row_width = 0_usize;
    for (index, (key, label)) in footer_units().iter().enumerate() {
        let unit = display_width(key) + 1 + display_width(label);
        let needed = if row_width == 0 {
            unit
        } else {
            row_width + 3 + unit
        };
        if row_width > 0 && needed > width {
            rows.push(vec![index]);
        } else if let Some(row) = rows.last_mut() {
            row.push(index);
        } else {
            rows.push(vec![index]);
        }
        row_width = if needed > width { unit } else { needed };
    }
    if rows.is_empty() {
        rows.push(Vec::new());
    }
    rows
}

pub(super) fn footer_row_count(width: usize) -> usize {
    pack_footer(width).len().max(1)
}

pub(super) fn render_footer_lines(
    width: usize,
    max_rows: usize,
    palette: ThemePalette,
) -> Vec<Line<'static>> {
    if max_rows == 0 || width == 0 {
        return Vec::new();
    }
    let rows = pack_footer(width);
    if rows.len() <= max_rows {
        let units = footer_units();
        return rows
            .into_iter()
            .map(|row| {
                let mut spans = Vec::new();
                for (offset, &index) in row.iter().enumerate() {
                    if offset > 0 {
                        spans.push(Span::styled(" · ", palette.muted_style()));
                    }
                    let (key, label) = units[index];
                    spans.push(Span::styled(
                        key.to_owned(),
                        Style::default()
                            .fg(palette.text)
                            .add_modifier(Modifier::BOLD),
                    ));
                    spans.push(Span::styled(format!(" {label}"), palette.muted_style()));
                }
                Line::from(spans)
            })
            .collect();
    }
    let mut plain = dialog_wrap_plain_lines(footer_plain(), width);
    plain.truncate(max_rows);
    if let Some(last) = plain.last_mut()
        && display_width(last.as_str()) >= width
        && width > 1
    {
        *last = format!("{}…", truncate_display_width(last, width - 1));
    }
    plain
        .into_iter()
        .map(|line| Line::styled(line, palette.muted_style()))
        .collect()
}

pub(super) struct ChromeLayout {
    pub(super) header_h: usize,
    pub(super) header_rule: bool,
    pub(super) footer_rule: bool,
    pub(super) footer_h: usize,
    pub(super) body_h: usize,
}

pub(super) fn chrome_layout(
    content_h: usize,
    header_rows: usize,
    footer_rows: usize,
) -> ChromeLayout {
    let mut header_h = header_rows.clamp(1, 2);
    let mut footer_h = footer_rows.clamp(1, 2);
    let mut header_rule = true;
    let mut footer_rule = true;
    let body = |header_h: usize, footer_h: usize, header_rule: bool, footer_rule: bool| {
        content_h.saturating_sub(
            header_h + usize::from(header_rule) + usize::from(footer_rule) + footer_h,
        )
    };
    if body(header_h, footer_h, header_rule, footer_rule) < 3 {
        header_rule = false;
        footer_rule = false;
    }
    if body(header_h, footer_h, header_rule, footer_rule) < 3 {
        footer_h = 1;
    }
    if body(header_h, footer_h, header_rule, footer_rule) < 3 {
        header_h = 1;
    }
    if body(header_h, footer_h, header_rule, footer_rule) < 3 {
        footer_h = 0;
    }
    if body(header_h, footer_h, header_rule, footer_rule) < 3 {
        header_h = 0;
    }
    ChromeLayout {
        header_h,
        header_rule,
        footer_rule,
        footer_h,
        body_h: body(header_h, footer_h, header_rule, footer_rule),
    }
}

pub(super) fn empty_message_lines(
    dialog: &FeatureSuggestionsDialog,
    width: usize,
    palette: ThemePalette,
) -> Vec<Line<'static>> {
    let width = width.max(1);
    let texts: &[&str] = if dialog.features.is_empty() {
        &["No feature suggestions."]
    } else {
        &[
            "No suggestions match this filter.",
            "Press f or choose All to return.",
        ]
    };
    let mut lines = Vec::new();
    for text in texts {
        let line = Line::styled(text.to_owned(), palette.muted_style());
        lines.extend(soft_wrap_line(&line, width.min(u16::MAX as usize) as u16));
    }
    lines
}

/// Insert image placeholders into `lines`. Slots and projection rows use the
/// same document coordinates as `lines`, so each insertion happens at `at`.
#[allow(clippy::too_many_arguments)]
pub(super) fn insert_detail_images(
    lines: &mut Vec<Line<'static>>,
    slots: &mut model_images::Slots,
    images: &mut model_images::Images,
    area: Rect,
    task: Uuid,
    step: &str,
    palette: ThemePalette,
) -> (model_images::Projection, usize) {
    slots.result = true;
    slots.embedded_only = true;
    let end = lines.len();
    let projection = images.project(
        slots,
        image_history::display::Scope::Step(task, step.to_owned(), None),
        area,
        end,
    );
    let mut added = 0_usize;
    for (at, label, height, _) in projection.additions().rev() {
        let row = at.min(lines.len());
        let mut new_lines = Vec::new();
        if let Some(label) = label {
            new_lines.push(Line::styled(label.to_owned(), palette.muted_style()));
        }
        new_lines.extend(std::iter::repeat_n(Line::default(), height));
        added += new_lines.len();
        lines.splice(row..row, new_lines);
    }
    (projection, added)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_scrollbar(
    frame: &mut Frame<'_>,
    x: u16,
    y: u16,
    viewport: usize,
    row_count: usize,
    scroll: usize,
    palette: ThemePalette,
    icon_mode: IconMode,
) {
    let Some((start, len)) = scrollbar_geometry(viewport, row_count, scroll) else {
        return;
    };
    let ascii = icon_mode == IconMode::Ascii;
    let buffer = frame.buffer_mut();
    for offset in 0..viewport {
        let thumb = offset >= start && offset < start + len;
        let symbol = if thumb {
            if ascii { "#" } else { "█" }
        } else if ascii {
            "|"
        } else {
            "│"
        };
        let color = if thumb {
            palette.muted
        } else {
            palette.separator
        };
        let cell = &mut buffer[(x, y.saturating_add(offset as u16))];
        cell.set_symbol(symbol);
        cell.set_style(Style::default().fg(color));
    }
}

pub(super) fn draw_vline(
    frame: &mut Frame<'_>,
    x: u16,
    y: u16,
    height: usize,
    palette: ThemePalette,
) {
    let buffer = frame.buffer_mut();
    for offset in 0..height {
        let cell = &mut buffer[(x, y.saturating_add(offset as u16))];
        cell.set_symbol("│");
        cell.set_style(Style::default().fg(palette.separator));
    }
}

pub(super) fn draw_line(frame: &mut Frame<'_>, area: Rect, line: &Line<'static>) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    frame.render_widget(Paragraph::new(line.clone()), area);
}

pub(super) fn row_rect(x: u16, y: u16, width: u16) -> Rect {
    Rect {
        x,
        y,
        width,
        height: 1,
    }
}

fn build_entries(
    dialog: &FeatureSuggestionsDialog,
    visible: &[usize],
    width: usize,
    palette: ThemePalette,
    icon_mode: IconMode,
) -> Vec<RenderedEntry> {
    let mut start = 0_usize;
    visible
        .iter()
        .filter_map(|&index| dialog.features.get(index).map(|item| (index, item)))
        .map(|(index, item)| {
            let mut entry = render_entry_lines(
                index,
                item,
                width,
                index == dialog.selected,
                palette,
                icon_mode,
            );
            entry.start = start;
            start += entry.lines.len();
            entry
        })
        .collect()
}

fn entries_row_count(entries: &[RenderedEntry]) -> usize {
    entries.iter().map(|entry| entry.lines.len()).sum()
}

/// Detail reading offset for an inline combined scroll position.
pub(super) fn inline_detail_scroll(
    combined_scroll: usize,
    detail_start: usize,
    detail_rows: usize,
    detail_viewport: usize,
) -> usize {
    if combined_scroll >= detail_start {
        clamp_scroll(combined_scroll - detail_start, detail_rows, detail_viewport)
    } else {
        0
    }
}

fn plain_lines(lines: &[Line<'static>]) -> Vec<String> {
    lines.iter().map(ToString::to_string).collect()
}

struct BodyOutcome {
    row_hits: Vec<FeatureSuggestionRowHit>,
    add_hits: Vec<FeatureSuggestionAddHit>,
    list_area: Option<Rect>,
    detail_area: Option<Rect>,
    info: FeatureSuggestionsLayoutInfo,
    body_hit: Option<DialogBodyHit>,
}

#[allow(clippy::too_many_arguments)]
pub(in crate::tui) fn render_feature_suggestions_dialog(
    frame: &mut Frame<'_>,
    area: Rect,
    dialog: &mut FeatureSuggestionsDialog,
    reading: &mut CardReading,
    images: &mut model_images::Images,
    anchor: Option<&DialogAnchor>,
    palette: ThemePalette,
    icon_mode: IconMode,
) -> FeatureSuggestionsDialogHits {
    let visible = visible_indices(dialog);
    if !visible.contains(&dialog.selected) {
        dialog.selected = visible.first().copied().unwrap_or(0);
    }
    let selection_new = !visible.is_empty() && dialog.detail_selected != Some(dialog.selected);
    if selection_new {
        dialog.detail_scroll = 0;
    }
    let reveal_selection = dialog.reveal_selection || selection_new;
    dialog.reveal_selection = reveal_selection;
    if visible.is_empty() {
        dialog.detail_selected = None;
    } else {
        dialog.detail_selected = Some(dialog.selected);
    }

    let popup = stable_popup_rect(area, anchor);
    render_dialog_backdrop(frame, area, popup, palette, icon_mode, anchor);
    clear_surface(frame, popup, palette);
    frame.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .title("Feature Suggestions")
            .border_style(palette.border_style()),
        popup,
    );
    render_dialog_subtask_indicator(frame, popup, anchor, palette);

    let content = inset_rect(inner_panel_rect(popup), 2, 1);
    if content.width == 0 || content.height == 0 || popup.width == 0 || popup.height == 0 {
        return FeatureSuggestionsDialogHits::default();
    }
    dialog.reveal_selection = false;
    let content_w = content.width as usize;
    let content_h = content.height as usize;
    let geometry_changed =
        (dialog.last_inner_width, dialog.last_inner_height) != (content.width, content.height);
    let prev_split =
        dialog.last_inner_width > 0 && split_layout(dialog.last_inner_width as usize).is_some();
    let mut header = render_header(dialog, content_w, palette, icon_mode);
    let footer_rows = footer_row_count(content_w);
    let chrome = chrome_layout(content_h, header.lines.len(), footer_rows);
    let body_y = content
        .y
        .saturating_add((chrome.header_h + usize::from(chrome.header_rule)) as u16);
    let body = Rect {
        x: content.x,
        y: body_y,
        width: content.width,
        height: (chrome.body_h as u16).min(content_h as u16),
    };
    let split = split_layout(content_w);
    let mode_switched = dialog.last_inner_width > 0 && prev_split != split.is_some();
    if mode_switched {
        *reading = CardReading::default();
    }
    let snap_selection = reveal_selection || geometry_changed;

    let outcome = if let Some((list_w, detail_w)) = split {
        render_split_body(
            frame,
            dialog,
            reading,
            images,
            &visible,
            body,
            popup,
            list_w,
            detail_w,
            snap_selection,
            palette,
            icon_mode,
        )
    } else {
        render_inline_body(
            frame,
            dialog,
            reading,
            images,
            &visible,
            body,
            popup,
            snap_selection,
            mode_switched,
            palette,
            icon_mode,
        )
    };

    // Interior header (counts, filters, Add All).
    let header_offset = header.lines.len().saturating_sub(chrome.header_h);
    if chrome.header_h > 0 {
        let position = if !outcome.info.split
            && outcome.info.combined_row_count > outcome.info.combined_viewport
            && outcome.info.combined_viewport > 0
        {
            Some(position_text(
                dialog.scroll,
                outcome.info.combined_viewport,
                outcome.info.combined_row_count,
            ))
        } else if outcome.info.split
            && !outcome.info.detail_pinned
            && outcome.info.detail_row_count > outcome.info.detail_viewport
            && outcome.info.detail_viewport > 0
        {
            Some(position_text(
                dialog.detail_scroll,
                outcome.info.detail_viewport,
                outcome.info.detail_row_count,
            ))
        } else {
            None
        };
        if let Some(position) = position
            && let Some(first) = header.lines.get_mut(header_offset)
        {
            let used = first.width();
            if used + 1 + display_width(&position) <= content_w {
                first.spans.push(Span::raw(" "));
                first
                    .spans
                    .push(Span::styled(position, palette.muted_style()));
            }
        }
    }
    let header_y = content.y;
    for (row, line) in header.lines.iter().skip(header_offset).enumerate() {
        draw_line(
            frame,
            row_rect(
                content.x,
                header_y.saturating_add(row as u16),
                content.width,
            ),
            line,
        );
    }
    let hit_rect = |hit: Option<(usize, usize, usize)>| -> Option<Rect> {
        let (row, x, w) = hit?;
        let row = row.checked_sub(header_offset)?;
        if row >= chrome.header_h || x >= content_w {
            return None;
        }
        let width = w.min(content_w - x).min(u16::MAX as usize);
        if width == 0 {
            return None;
        }
        Some(Rect {
            x: content.x.saturating_add(x.min(u16::MAX as usize) as u16),
            y: header_y.saturating_add(row.min(u16::MAX as usize) as u16),
            width: width as u16,
            height: 1,
        })
    };
    let filter_all = hit_rect(header.filter_all);
    let filter_sourced = hit_rect(header.filter_sourced);
    let add_all = hit_rect(header.add_all);

    if chrome.header_rule {
        draw_line(
            frame,
            row_rect(
                content.x,
                header_y.saturating_add(chrome.header_h as u16),
                content.width,
            ),
            &Line::styled(
                "─".repeat(content_w),
                Style::default().fg(palette.separator),
            ),
        );
    }
    // Footer rule + persistent hints at the bottom of the content area.
    let footer_top = content
        .y
        .saturating_add((content_h - chrome.footer_h) as u16);
    if chrome.footer_rule && chrome.footer_h > 0 {
        draw_line(
            frame,
            row_rect(content.x, footer_top.saturating_sub(1), content.width),
            &Line::styled(
                "─".repeat(content_w),
                Style::default().fg(palette.separator),
            ),
        );
    }
    if chrome.footer_h > 0 {
        let footer_lines = render_footer_lines(content_w, chrome.footer_h, palette);
        for (row, line) in footer_lines.iter().enumerate() {
            draw_line(
                frame,
                row_rect(
                    content.x,
                    footer_top.saturating_add(row as u16),
                    content.width,
                ),
                line,
            );
        }
    }

    dialog.last_inner_width = content.width;
    dialog.last_inner_height = content.height;

    FeatureSuggestionsDialogHits {
        rows: outcome.row_hits,
        adds: outcome.add_hits,
        body: outcome.body_hit,
        filter_all,
        filter_sourced,
        add_all,
        list_area: outcome.list_area,
        detail_area: outcome.detail_area,
        info: Some(outcome.info),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_split_body(
    frame: &mut Frame<'_>,
    dialog: &mut FeatureSuggestionsDialog,
    reading: &mut CardReading,
    images: &mut model_images::Images,
    visible: &[usize],
    body: Rect,
    popup: Rect,
    list_w: usize,
    detail_w: usize,
    snap_selection: bool,
    palette: ThemePalette,
    icon_mode: IconMode,
) -> BodyOutcome {
    let body_h = body.height as usize;
    let list_viewport = body_h.saturating_sub(1);
    let gutter_x = body.x.saturating_add(list_w.min(u16::MAX as usize) as u16);
    let detail_x = gutter_x.saturating_add(SPLIT_GUTTER_WIDTH as u16);
    let selected_item = dialog
        .features
        .get(dialog.selected)
        .filter(|_| !visible.is_empty());

    // Build the detail pane at a width and pin its header only when at least
    // three reading rows remain. Rebuilt after scrollbar reservation because
    // narrower wrapping can change the pinning decision.
    let build_detail =
        |width: usize| -> (Option<Vec<Line<'static>>>, bool, usize, DocumentBuilder) {
            let header_lines = selected_item.map(|item| detail_header_lines(item, width, palette));
            let pinned = selected_item.is_some()
                && header_lines
                    .as_ref()
                    .is_some_and(|lines| body_h >= lines.len() + 3);
            let viewport = if pinned {
                body_h.saturating_sub(header_lines.as_ref().map_or(0, Vec::len))
            } else {
                body_h
            };
            let mut builder = DocumentBuilder::new();
            if !pinned && let Some(lines) = &header_lines {
                for line in lines {
                    builder.push_line(line.clone());
                }
            }
            if let Some(item) = selected_item {
                append_detail_sections(&mut builder, item, width, palette, icon_mode);
            }
            (header_lines, pinned, viewport, builder)
        };
    let mut eff_detail_w = detail_w;
    let (mut header_lines, mut pinned, mut detail_viewport, mut detail_doc) =
        build_detail(eff_detail_w);
    if detail_doc.len() > detail_viewport && detail_w > 1 {
        eff_detail_w = detail_w - 1;
        (header_lines, pinned, detail_viewport, detail_doc) = build_detail(eff_detail_w);
    }

    // List entries, reserving a scrollbar column only when overflowing.
    let mut eff_list_w = list_w;
    let mut entries = build_entries(dialog, visible, eff_list_w, palette, icon_mode);
    let mut list_rows = entries_row_count(&entries);
    let mut empty_lines: Vec<Line<'static>> = Vec::new();
    if visible.is_empty() {
        empty_lines = empty_message_lines(dialog, eff_list_w, palette);
        list_rows = empty_lines.len();
    }
    if list_rows > list_viewport && list_w > 1 {
        eff_list_w = list_w - 1;
        entries = build_entries(dialog, visible, eff_list_w, palette, icon_mode);
        list_rows = entries_row_count(&entries);
        if visible.is_empty() {
            empty_lines = empty_message_lines(dialog, eff_list_w, palette);
            list_rows = empty_lines.len();
        }
    }

    if snap_selection
        && let Some(entry) = entries.iter().find(|entry| entry.index == dialog.selected)
    {
        let (start, end) = (entry.start, entry.start + entry.lines.len());
        dialog.list_scroll = ensure_visible(dialog.list_scroll, list_viewport, start, end);
    }
    dialog.list_scroll = clamp_scroll(dialog.list_scroll, list_rows, list_viewport);

    // Embedded images in the detail document.
    let detail_viewport_rect = Rect {
        x: detail_x,
        y: body.y.saturating_add(if pinned {
            header_lines.as_ref().map_or(0, Vec::len)
        } else {
            0
        } as u16),
        width: eff_detail_w.min(u16::MAX as usize) as u16,
        height: detail_viewport.min(u16::MAX as usize) as u16,
    };
    let mut projection = model_images::Projection::default();
    if selected_item.is_some() && !detail_doc.slots.empty() {
        let (mapped, _) = insert_detail_images(
            &mut detail_doc.lines,
            &mut detail_doc.slots,
            images,
            detail_viewport_rect,
            dialog.task_id,
            SUGGEST_FEATURES_STEP_ID,
            palette,
        );
        projection = mapped;
    }
    let detail_empty_lines = if selected_item.is_none() {
        empty_message_lines(dialog, eff_detail_w, palette)
    } else {
        Vec::new()
    };
    let detail_rows = if selected_item.is_some() {
        detail_doc.len()
    } else {
        detail_empty_lines.len()
    };
    if selected_item.is_some() {
        let plain = plain_lines(&detail_doc.lines);
        reading.refit(
            (dialog.task_id, dialog.selected),
            0,
            &plain,
            &mut dialog.detail_scroll,
        );
    }
    dialog.detail_scroll = clamp_scroll(dialog.detail_scroll, detail_rows, detail_viewport);

    // Append scroll position to the pinned metadata line when overflowing.
    if pinned
        && detail_rows > detail_viewport
        && let Some(lines) = header_lines.as_mut()
        && lines.len() >= 2
    {
        let position = position_text(dialog.detail_scroll, detail_viewport, detail_rows);
        let meta_index = lines.len() - 2;
        let meta_width = lines[meta_index].width();
        if meta_width + 3 + display_width(&position) <= eff_detail_w {
            lines[meta_index].spans.push(Span::raw(" · "));
            lines[meta_index]
                .spans
                .push(Span::styled(position, palette.muted_style()));
        }
    }

    draw_split_body(
        frame,
        dialog,
        &entries,
        &empty_lines,
        &detail_empty_lines,
        header_lines.as_ref().filter(|_| pinned),
        &detail_doc,
        body,
        list_w,
        eff_list_w,
        eff_detail_w,
        list_viewport,
        detail_viewport,
        list_rows,
        detail_rows,
        palette,
        icon_mode,
    );
    if selected_item.is_some() && !projection.fresh() {
        images.paint(
            frame,
            detail_viewport_rect,
            dialog.detail_scroll,
            &projection,
            true,
        );
    }

    let mut row_hits = Vec::new();
    let mut add_hits = Vec::new();
    collect_entry_hits(
        &entries,
        dialog.list_scroll,
        list_viewport,
        body.x,
        body.y.saturating_add(1),
        eff_list_w,
        &mut row_hits,
        &mut add_hits,
    );
    let list_area = Rect {
        x: body.x,
        y: body.y,
        width: list_w.min(u16::MAX as usize) as u16,
        height: body.height,
    };
    let info = FeatureSuggestionsLayoutInfo {
        split: true,
        detail_pinned: pinned,
        inner_width: body.width,
        list_width: eff_list_w.min(u16::MAX as usize) as u16,
        detail_width: eff_detail_w.min(u16::MAX as usize) as u16,
        list_row_count: list_rows,
        list_viewport,
        detail_row_count: detail_rows,
        detail_viewport,
        combined_row_count: detail_rows,
        combined_viewport: detail_viewport,
        detail_start: 0,
    };
    BodyOutcome {
        row_hits,
        add_hits,
        list_area: Some(list_area),
        detail_area: Some(Rect {
            x: detail_x,
            y: body.y,
            width: detail_w.min(u16::MAX as usize) as u16,
            height: body.height,
        }),
        body_hit: Some(DialogBodyHit {
            dialog_area: popup,
            content_area: body,
            text_area: detail_viewport_rect,
            viewport_height: detail_viewport.min(u16::MAX as usize) as u16,
            scroll: dialog.detail_scroll,
            row_count: detail_rows,
            max_scroll: max_scroll(detail_rows, detail_viewport),
        }),
        info,
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_entry_hits(
    entries: &[RenderedEntry],
    scroll: usize,
    viewport: usize,
    x: u16,
    viewport_y: u16,
    full_width: usize,
    row_hits: &mut Vec<FeatureSuggestionRowHit>,
    add_hits: &mut Vec<FeatureSuggestionAddHit>,
) {
    let view_end = scroll.saturating_add(viewport);
    for entry in entries {
        let start = entry.start;
        let end = start + entry.lines.len();
        let vis_start = start.max(scroll);
        let vis_end = end.min(view_end);
        if vis_start < vis_end {
            row_hits.push(FeatureSuggestionRowHit {
                index: entry.index,
                area: Rect {
                    x,
                    y: viewport_y.saturating_add((vis_start - scroll) as u16),
                    width: full_width.min(u16::MAX as usize) as u16,
                    height: (vis_end - vis_start).min(u16::MAX as usize) as u16,
                },
            });
        }
        let action_row = start + entry.action_at.0;
        let action_x = entry.action_at.1;
        let action_width = entry.action_at.2.min(full_width.saturating_sub(action_x));
        if action_row >= scroll && action_row < view_end && action_width > 0 {
            add_hits.push(FeatureSuggestionAddHit {
                index: entry.index,
                area: Rect {
                    x: x.saturating_add(action_x.min(u16::MAX as usize) as u16),
                    y: viewport_y.saturating_add((action_row - scroll) as u16),
                    width: action_width.min(u16::MAX as usize) as u16,
                    height: 1,
                },
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_split_body(
    frame: &mut Frame<'_>,
    dialog: &FeatureSuggestionsDialog,
    entries: &[RenderedEntry],
    empty_lines: &[Line<'static>],
    detail_empty_lines: &[Line<'static>],
    pinned_header: Option<&Vec<Line<'static>>>,
    detail_doc: &DocumentBuilder,
    body: Rect,
    list_w_full: usize,
    eff_list_w: usize,
    eff_detail_w: usize,
    list_viewport: usize,
    detail_viewport: usize,
    list_rows: usize,
    detail_rows: usize,
    palette: ThemePalette,
    icon_mode: IconMode,
) {
    let list_x = body.x;
    let gutter_x = body
        .x
        .saturating_add(list_w_full.min(u16::MAX as usize) as u16);
    let detail_x = gutter_x.saturating_add(SPLIT_GUTTER_WIDTH as u16);
    let body_h = body.height as usize;

    // List pane header with quiet position text when overflowing.
    let mut header_spans = vec![Span::styled(
        "SUGGESTIONS",
        Style::default()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD),
    )];
    if list_rows > list_viewport && list_viewport > 0 {
        let position = position_text(dialog.list_scroll, list_viewport, list_rows);
        let used = display_width("SUGGESTIONS");
        let gap = eff_list_w
            .saturating_sub(used)
            .saturating_sub(display_width(&position));
        if gap > 0 {
            header_spans.push(Span::raw(" ".repeat(gap)));
            header_spans.push(Span::styled(position, palette.muted_style()));
        }
    }
    draw_line(
        frame,
        row_rect(list_x, body.y, eff_list_w.min(u16::MAX as usize) as u16),
        &Line::from(header_spans),
    );

    // List rows.
    let list_origin_y = body.y.saturating_add(1);
    for offset in 0..list_viewport {
        let row = dialog.list_scroll + offset;
        let line = if entries.is_empty() {
            empty_lines.get(row)
        } else {
            entries
                .iter()
                .find(|entry| row >= entry.start && row < entry.start + entry.lines.len())
                .and_then(|entry| entry.lines.get(row - entry.start))
        };
        if let Some(line) = line {
            draw_line(
                frame,
                row_rect(
                    list_x,
                    list_origin_y.saturating_add(offset as u16),
                    eff_list_w.min(u16::MAX as usize) as u16,
                ),
                line,
            );
        }
    }

    // Detail pane: pinned header, then the scrolling document.
    let detail_origin_y = if let Some(header) = pinned_header {
        for (row, line) in header.iter().enumerate() {
            draw_line(
                frame,
                row_rect(
                    detail_x,
                    body.y.saturating_add(row as u16),
                    eff_detail_w.min(u16::MAX as usize) as u16,
                ),
                line,
            );
        }
        body.y.saturating_add(header.len() as u16)
    } else {
        body.y
    };
    let has_detail = !detail_doc.lines.is_empty();
    for offset in 0..detail_viewport {
        let row = dialog.detail_scroll + offset;
        let line = if has_detail {
            detail_doc.lines.get(row)
        } else {
            detail_empty_lines.get(offset)
        };
        if let Some(line) = line {
            draw_line(
                frame,
                row_rect(
                    detail_x,
                    detail_origin_y.saturating_add(offset as u16),
                    eff_detail_w.min(u16::MAX as usize) as u16,
                ),
                line,
            );
        }
    }

    draw_vline(frame, gutter_x.saturating_add(1), body.y, body_h, palette);
    if list_viewport > 0 && list_w_full > 0 {
        draw_scrollbar(
            frame,
            list_x.saturating_add((list_w_full - 1).min(u16::MAX as usize) as u16),
            list_origin_y,
            list_viewport,
            list_rows,
            dialog.list_scroll,
            palette,
            icon_mode,
        );
    }
    if detail_viewport > 0 && has_detail && body.width > 0 {
        draw_scrollbar(
            frame,
            body.x.saturating_add(body.width.saturating_sub(1)),
            detail_origin_y,
            detail_viewport,
            detail_rows,
            dialog.detail_scroll,
            palette,
            icon_mode,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_inline_body(
    frame: &mut Frame<'_>,
    dialog: &mut FeatureSuggestionsDialog,
    reading: &mut CardReading,
    images: &mut model_images::Images,
    visible: &[usize],
    body: Rect,
    popup: Rect,
    snap_selection: bool,
    mode_switched: bool,
    palette: ThemePalette,
    icon_mode: IconMode,
) -> BodyOutcome {
    let body_h = body.height as usize;
    let full_w = body.width as usize;
    let build = |width: usize| -> (DocumentBuilder, Vec<RenderedEntry>, Option<usize>, usize) {
        let mut builder = DocumentBuilder::new();
        let mut entries = Vec::new();
        let mut detail_start = None;
        let mut sections_len = 0_usize;
        for &index in visible {
            let Some(item) = dialog.features.get(index) else {
                continue;
            };
            let mut entry = render_entry_lines(
                index,
                item,
                width,
                index == dialog.selected,
                palette,
                icon_mode,
            );
            entry.start = builder.len();
            builder.lines.extend(entry.lines.iter().cloned());
            let is_selected = index == dialog.selected;
            entries.push(entry);
            if is_selected {
                detail_start = Some(builder.len());
                let before = builder.len();
                append_detail_sections(&mut builder, item, width, palette, icon_mode);
                sections_len = builder.len() - before;
            }
        }
        if visible.is_empty() {
            for line in empty_message_lines(dialog, width, palette) {
                builder.push_line(line);
            }
        }
        (builder, entries, detail_start, sections_len)
    };

    let mut eff_w = full_w;
    let (mut builder, mut entries, mut detail_start_opt, mut sections_len) = build(eff_w);
    if builder.len() > body_h && full_w > 1 {
        eff_w = full_w - 1;
        (builder, entries, detail_start_opt, sections_len) = build(eff_w);
    }
    finish_inline(
        frame,
        dialog,
        reading,
        images,
        body,
        popup,
        eff_w,
        builder,
        entries,
        detail_start_opt,
        sections_len,
        snap_selection,
        mode_switched,
        palette,
        icon_mode,
    )
}

#[allow(clippy::too_many_arguments)]
fn finish_inline(
    frame: &mut Frame<'_>,
    dialog: &mut FeatureSuggestionsDialog,
    reading: &mut CardReading,
    images: &mut model_images::Images,
    body: Rect,
    popup: Rect,
    eff_w: usize,
    mut builder: DocumentBuilder,
    mut entries: Vec<RenderedEntry>,
    detail_start_opt: Option<usize>,
    mut sections_len: usize,
    snap_selection: bool,
    mode_switched: bool,
    palette: ThemePalette,
    icon_mode: IconMode,
) -> BodyOutcome {
    let body_h = body.height as usize;
    let detail_start = detail_start_opt.unwrap_or(0);
    let has_selection = detail_start_opt.is_some();
    if has_selection && mode_switched {
        if dialog.detail_scroll > 0 {
            dialog.scroll = detail_start.saturating_add(dialog.detail_scroll);
        } else if let Some(entry) = entries.iter().find(|entry| entry.index == dialog.selected) {
            dialog.scroll = entry.start;
        }
    } else if snap_selection
        && dialog.detail_scroll == 0
        && let Some(entry) = entries.iter().find(|entry| entry.index == dialog.selected)
    {
        dialog.scroll = ensure_visible(
            dialog.scroll,
            body_h,
            entry.start,
            entry.start + entry.lines.len(),
        );
    }
    dialog.scroll = clamp_scroll(dialog.scroll, builder.len(), body_h);

    let image_area = Rect {
        x: body.x,
        y: body.y,
        width: eff_w.min(u16::MAX as usize) as u16,
        height: body.height,
    };
    let mut projection = model_images::Projection::default();
    if has_selection && !builder.slots.empty() {
        let detail_end_before_images = detail_start + sections_len;
        let (mapped, added) = insert_detail_images(
            &mut builder.lines,
            &mut builder.slots,
            images,
            image_area,
            dialog.task_id,
            SUGGEST_FEATURES_STEP_ID,
            palette,
        );
        projection = mapped;
        sections_len += added;
        if added > 0 {
            for entry in &mut entries {
                if entry.start >= detail_end_before_images {
                    entry.start += added;
                }
            }
        }
    }
    let combined_rows = builder.len();
    if has_selection {
        let plain = plain_lines(&builder.lines[detail_start..detail_start + sections_len]);
        reading.refit(
            (dialog.task_id, dialog.selected),
            detail_start,
            &plain,
            &mut dialog.scroll,
        );
    }
    dialog.scroll = clamp_scroll(dialog.scroll, combined_rows, body_h);
    if has_selection {
        dialog.detail_scroll =
            inline_detail_scroll(dialog.scroll, detail_start, sections_len, body_h);
    }

    for offset in 0..body_h {
        let row = dialog.scroll + offset;
        if let Some(line) = builder.lines.get(row) {
            draw_line(
                frame,
                row_rect(
                    body.x,
                    body.y.saturating_add(offset as u16),
                    eff_w.min(u16::MAX as usize) as u16,
                ),
                line,
            );
        }
    }
    if !projection.fresh() {
        images.paint(frame, image_area, dialog.scroll, &projection, true);
    }
    if body.width > 0 {
        draw_scrollbar(
            frame,
            body.x.saturating_add(body.width.saturating_sub(1)),
            body.y,
            body_h,
            combined_rows,
            dialog.scroll,
            palette,
            icon_mode,
        );
    }

    let mut row_hits = Vec::new();
    let mut add_hits = Vec::new();
    collect_entry_hits(
        &entries,
        dialog.scroll,
        body_h,
        body.x,
        body.y,
        eff_w,
        &mut row_hits,
        &mut add_hits,
    );
    let info = FeatureSuggestionsLayoutInfo {
        split: false,
        detail_pinned: false,
        inner_width: body.width,
        list_width: eff_w.min(u16::MAX as usize) as u16,
        detail_width: eff_w.min(u16::MAX as usize) as u16,
        list_row_count: entries_row_count(&entries),
        list_viewport: body_h,
        detail_row_count: sections_len,
        detail_viewport: body_h,
        combined_row_count: combined_rows,
        combined_viewport: body_h,
        detail_start,
    };
    BodyOutcome {
        row_hits,
        add_hits,
        list_area: Some(body),
        detail_area: Some(body),
        body_hit: Some(DialogBodyHit {
            dialog_area: popup,
            content_area: body,
            text_area: body,
            viewport_height: body.height,
            scroll: dialog.scroll,
            row_count: combined_rows,
            max_scroll: max_scroll(combined_rows, body_h),
        }),
        info,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflows::types::FeatureEvidence;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;

    fn item(
        title: &str,
        score: u32,
        evidence: Vec<FeatureEvidence>,
        added: bool,
    ) -> FeatureSuggestionDialogItem {
        FeatureSuggestionDialogItem {
            suggestion: FeatureSuggestion {
                title: title.to_owned(),
                rationale: "Useful because it removes repetitive manual work for every operator."
                    .into(),
                score,
                evidence,
            },
            added,
        }
    }

    fn sourced(title: &str, score: u32) -> FeatureSuggestionDialogItem {
        item(
            title,
            score,
            vec![FeatureEvidence {
                kind: ResearchEvidenceKind::External,
                summary: "Users asked for this in interviews.".into(),
                url: Some("https://source.example/report".into()),
            }],
            false,
        )
    }

    fn local(title: &str, score: u32) -> FeatureSuggestionDialogItem {
        item(
            title,
            score,
            vec![FeatureEvidence {
                kind: ResearchEvidenceKind::LocalInference,
                summary: "The workflow repeats this step by hand.".into(),
                url: None,
            }],
            false,
        )
    }

    fn dialog_with(items: Vec<FeatureSuggestionDialogItem>) -> FeatureSuggestionsDialog {
        FeatureSuggestionsDialog {
            task_id: Uuid::nil(),
            features: items,
            filter: FeatureSuggestionFilter::All,
            selected: 0,
            scroll: 0,
            list_scroll: 0,
            detail_scroll: 0,
            detail_selected: None,
            reveal_selection: false,
            last_inner_width: 0,
            last_inner_height: 0,
        }
    }

    fn long_item(title: &str, score: u32, lines: usize) -> FeatureSuggestionDialogItem {
        let mut entry = sourced(title, score);
        entry.suggestion.rationale = (0..lines)
            .map(|index| format!("Reason number {index} shows measurable benefit for the team."))
            .collect::<Vec<_>>()
            .join("\n\n");
        entry
    }

    #[test]
    fn split_threshold_and_allocation() {
        assert_eq!(split_layout(87), None);
        assert_eq!(split_layout(88), Some((34, 51)));
        for inner in [88_usize, 90, 100, 110, 114, 140] {
            let (list, detail) = split_layout(inner).expect("split fits");
            assert!((34..=40).contains(&list), "list {list} for {inner}");
            assert!(detail >= 50, "detail {detail} for {inner}");
            assert_eq!(list + SPLIT_GUTTER_WIDTH + detail, inner);
        }
        assert_eq!(stable_width(200), 120);
        assert_eq!(stable_width(100), 96);
        assert_eq!(stable_height(50), 36);
        assert_eq!(stable_height(30), 26);
        assert!(stable_height(6) >= 1);
    }

    #[test]
    fn row_content_rank_score_and_reserved_action() {
        assert_eq!(reserved_action_width(), display_width("[ Added ]"));
        let entry = local("Faster task search", 70);
        let geometry = entry_geometry(1, &entry, 40);
        assert_eq!(geometry.score_text, "70/100");
        assert_eq!(geometry.meta, "Local · 1 evidence");
        assert!(!geometry.stacked_action);
        assert_eq!(geometry.height, geometry.title_lines.len() + 1);
        let rendered = render_entry_lines(
            1,
            &entry,
            40,
            false,
            ThemePalette::default(),
            IconMode::Unicode,
        );
        let first_line = rendered.lines[0].to_string();
        assert!(first_line.contains("02"), "{first_line}");
        assert!(first_line.contains("70/100"), "{first_line}");
        let meta_line = rendered.lines[rendered.lines.len() - 1].to_string();
        assert!(meta_line.contains("[ Add ]"), "{meta_line}");

        let narrow = entry_geometry(
            0,
            &sourced("Workspace snapshots saved automatically", 82),
            20,
        );
        assert!(narrow.stacked_action, "narrow rows stack the action");
        assert_eq!(narrow.height, narrow.title_lines.len() + 2);
    }

    #[test]
    fn title_wraps_to_two_lines_with_ellipsis() {
        let lines = wrap_title(
            "A very long suggestion title that keeps going and going",
            12,
        );
        assert_eq!(lines.len(), 2);
        assert!(
            lines.iter().all(|line| display_width(line) <= 12),
            "{lines:?}"
        );
        assert!(lines[1].ends_with('…'), "{lines:?}");
        assert_eq!(wrap_title("Short", 20), vec!["Short".to_owned()]);

        let entry = sourced(
            "A very long suggestion title that keeps going and going",
            60,
        );
        let rendered = render_entry_lines(
            0,
            &entry,
            20,
            true,
            ThemePalette::default(),
            IconMode::Unicode,
        );
        let continuation = rendered.lines[1].to_string();
        assert!(continuation.starts_with("     "), "{continuation:?}");
        assert!(!continuation.contains("01"), "{continuation:?}");
    }

    #[test]
    fn human_labels_counts_and_filter_membership() {
        assert_eq!(
            evidence_kind_label(ResearchEvidenceKind::External),
            "External source"
        );
        assert_eq!(
            evidence_kind_label(ResearchEvidenceKind::LocalInference),
            "Local inference"
        );
        let dialog = dialog_with(vec![
            local("Alpha", 10),
            sourced("Beta", 20),
            local("Gamma", 30),
            sourced("Delta", 40),
        ]);
        assert_eq!(source_category(&dialog.features[0]), "Local");
        assert_eq!(source_category(&dialog.features[1]), "Sourced");
        assert_eq!(
            detail_metadata_text(&dialog.features[1]),
            "Score 20/100 · Sourced · 1 evidence"
        );
        assert_eq!(header_counts(&dialog), "4 suggestions · 4 shown · 0 added");
        assert_eq!(sourced_count(&dialog), 2);
        let mut filtered = dialog.clone();
        filtered.filter = FeatureSuggestionFilter::Sourced;
        assert_eq!(
            visible_indices(&filtered),
            vec![1, 3],
            "original ranks preserved"
        );
        assert_eq!(
            header_counts(&filtered),
            "4 suggestions · 2 shown · 0 added"
        );
        let rendered = render_entry_lines(
            3,
            &filtered.features[3],
            40,
            false,
            ThemePalette::default(),
            IconMode::Unicode,
        );
        assert!(rendered.lines[0].to_string().contains("04"));
    }

    #[test]
    fn detail_sections_keep_labels_separate_and_handle_no_evidence() {
        let mut entry = sourced("Add snapshots", 82);
        entry.suggestion.rationale =
            "```\nWHY IT MATTERS\n```\n\nReal rationale stays below.".into();
        entry.suggestion.evidence[0].summary = "# EVIDENCE (9)\n\nCited summary text.".into();
        let mut builder = DocumentBuilder::new();
        append_detail_sections(
            &mut builder,
            &entry,
            50,
            ThemePalette::default(),
            IconMode::Unicode,
        );
        let texts: Vec<String> = builder.lines.iter().map(ToString::to_string).collect();
        assert_eq!(texts[0], "WHY IT MATTERS");
        let label_at = texts
            .iter()
            .position(|line| line == "EVIDENCE (1)")
            .expect("generated label");
        let kind_at = texts
            .iter()
            .position(|line| line.contains("External source"))
            .expect("kind label");
        assert!(label_at < kind_at, "{texts:?}");
        assert!(texts.join("\n").contains("Real rationale stays below."));

        let bare = item("Bare", 50, vec![], false);
        let mut builder = DocumentBuilder::new();
        append_detail_sections(
            &mut builder,
            &bare,
            50,
            ThemePalette::default(),
            IconMode::Unicode,
        );
        let joined = builder
            .lines
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            joined.contains("No supporting evidence was cited."),
            "{joined}"
        );
        assert!(!joined.contains("EVIDENCE ("), "{joined}");
    }

    #[test]
    fn scroll_math_and_scrollbar_geometry() {
        assert_eq!(clamp_scroll(99, 10, 4), 6);
        assert_eq!(scroll_by(0, -3, 10, 4), 0);
        assert_eq!(scroll_by(4, 3, 10, 4), 6);
        assert_eq!(ensure_visible(0, 5, 7, 9), 4);
        assert_eq!(ensure_visible(8, 5, 2, 4), 2);
        assert_eq!(ensure_visible(3, 5, 4, 6), 3);
        assert_eq!(scrollbar_geometry(10, 10, 0), None);
        let (start, len) = scrollbar_geometry(10, 100, 0).expect("overflow");
        assert_eq!(start, 0);
        assert!((1..=10).contains(&len));
        let (start_max, _) = scrollbar_geometry(10, 100, 90).expect("overflow");
        assert!(start_max > 0);
        assert_eq!(position_text(2, 5, 10), "3–7 of 10");
        assert_eq!(position_text(0, 5, 0), "0–0 of 0");
        assert_eq!(inline_detail_scroll(0, 4, 20, 10), 0);
        assert_eq!(inline_detail_scroll(7, 4, 20, 10), 3);
        assert_eq!(inline_detail_scroll(30, 4, 20, 10), 10);
    }

    #[test]
    fn markdown_blocks_use_active_palette() {
        let entry = item("Heading case", 60, vec![], false);
        let mut entry = entry;
        entry.suggestion.rationale = "# Momentum\n\nBody text follows here.".into();
        let collect = |palette: ThemePalette| {
            let mut builder = DocumentBuilder::new();
            append_detail_sections(&mut builder, &entry, 50, palette, IconMode::Unicode);
            builder
                .lines
                .iter()
                .flat_map(|line| {
                    line.spans
                        .iter()
                        .map(|span| (span.style.fg, span.style.add_modifier))
                })
                .collect::<Vec<_>>()
        };
        let default_styles = collect(ThemePalette::default());
        let light_styles = collect(ThemePalette::light());
        assert_ne!(
            default_styles, light_styles,
            "active palette reaches Markdown spans"
        );
    }

    fn render_dialog_with_images(
        dialog: &mut FeatureSuggestionsDialog,
        width: u16,
        height: u16,
        palette: ThemePalette,
        icon_mode: IconMode,
        images: &mut model_images::Images,
    ) -> (Buffer, FeatureSuggestionsDialogHits) {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut reading = CardReading::default();
        let mut hits = None;
        terminal
            .draw(|frame| {
                let area = frame.area();
                let rendered = render_feature_suggestions_dialog(
                    frame,
                    area,
                    dialog,
                    &mut reading,
                    images,
                    None,
                    palette,
                    icon_mode,
                );
                images.finish(frame);
                hits = Some(rendered);
            })
            .unwrap();
        (
            terminal.backend().buffer().clone(),
            hits.expect("hits captured"),
        )
    }

    fn render_dialog(
        dialog: &mut FeatureSuggestionsDialog,
        width: u16,
        height: u16,
        palette: ThemePalette,
        icon_mode: IconMode,
    ) -> (Buffer, FeatureSuggestionsDialogHits) {
        let mut images = model_images::Images::default();
        render_dialog_with_images(dialog, width, height, palette, icon_mode, &mut images)
    }

    fn buffer_text(buffer: &Buffer) -> String {
        let mut out = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                out.push_str(buffer[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    fn find_fragment(buffer: &Buffer, fragment: &str) -> (u16, u16) {
        for y in 0..buffer.area.height {
            let row: String = (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect();
            if let Some(offset) = row.find(fragment) {
                let column: usize = row[..offset]
                    .chars()
                    .map(|ch| UnicodeWidthChar::width(ch).unwrap_or(0))
                    .sum();
                return (column as u16, y);
            }
        }
        panic!(
            "fragment {fragment:?} not in buffer:\n{}",
            buffer_text(buffer)
        );
    }

    fn sample_dialog() -> FeatureSuggestionsDialog {
        let mut second = local("Faster task search", 70);
        second.added = true;
        let mut first = sourced("Add workspace snapshots", 82);
        first.suggestion.rationale =
            "# Momentum\n\nSnapshots make recovery boring and safe.".into();
        dialog_with(vec![first, second, local("Third idea", 55)])
    }

    #[test]
    fn split_buffer_across_themes_keeps_semantic_styles() {
        for palette in [
            ThemePalette::default(),
            ThemePalette::dark(),
            ThemePalette::light(),
            ThemePalette::high_contrast(),
        ] {
            let mut dialog = sample_dialog();
            let (buffer, hits) = render_dialog(&mut dialog, 140, 40, palette, IconMode::Unicode);
            let text = buffer_text(&buffer);
            assert!(hits.info.expect("info").split, "split at 140 wide");
            for needle in [
                "Feature Suggestions",
                "SUGGESTIONS",
                "WHY IT MATTERS",
                "EVIDENCE (1)",
                "External source",
                "Score 82/100",
                "[ Add All 2 ]",
                "[ Added ]",
                "https://source.example/report",
            ] {
                assert!(text.contains(needle), "missing {needle:?} in:\n{text}");
            }
            // Selected title: accent gutter marker and bold primary text,
            // never the selection background.
            let (mx, my) = find_fragment(&buffer, "▌");
            assert_eq!(buffer[(mx, my)].fg, palette.accent);
            let (x, y) = find_fragment(&buffer, "Add workspace snapshots");
            let cell = &buffer[(x, y)];
            assert!(
                cell.modifier.contains(Modifier::BOLD),
                "selected title bold"
            );
            assert_eq!(cell.bg, palette.background, "no selection background fill");
            assert_eq!(cell.fg, palette.text);
            let (ux, uy) = find_fragment(&buffer, "Faster task search");
            assert!(!buffer[(ux, uy)].modifier.contains(Modifier::BOLD));
            // Section labels use accent bold; Added and Add All stay distinct
            // without relying on color alone.
            let (lx, ly) = find_fragment(&buffer, "WHY IT MATTERS");
            assert_eq!(buffer[(lx, ly)].fg, palette.accent);
            assert!(buffer[(lx, ly)].modifier.contains(Modifier::BOLD));
            let (ax, ay) = find_fragment(&buffer, "[ Added ]");
            assert_eq!(buffer[(ax, ay)].fg, palette.muted);
            assert!(!buffer[(ax, ay)].modifier.contains(Modifier::BOLD));
            let (aax, aay) = find_fragment(&buffer, "[ Add All 2 ]");
            assert_eq!(buffer[(aax, aay)].fg, palette.success);
            assert!(buffer[(aax, aay)].modifier.contains(Modifier::BOLD));
            // Score is neutral muted in the list row.
            let (sx, sy) = find_fragment(&buffer, "82/100");
            assert_eq!(buffer[(sx, sy)].fg, palette.muted, "score stays neutral");
            // Heading in Markdown detail proves the active palette arrived.
            let (hx, hy) = find_fragment(&buffer, "Momentum");
            assert_eq!(buffer[(hx, hy)].fg, palette.markdown_accent);
        }
    }

    #[test]
    fn inline_buffer_places_details_beneath_selected_row() {
        let mut dialog = sample_dialog();
        let (buffer, hits) = render_dialog(
            &mut dialog,
            84,
            32,
            ThemePalette::default(),
            IconMode::Unicode,
        );
        let text = buffer_text(&buffer);
        assert!(
            !hits.info.expect("info").split,
            "inline below the split threshold"
        );
        assert!(
            !text.contains("SUGGESTIONS"),
            "no split pane header inline:\n{text}"
        );
        let (_, title_y) = find_fragment(&buffer, "Add workspace snapshots");
        let (_, why_y) = find_fragment(&buffer, "WHY IT MATTERS");
        assert!(why_y > title_y, "details follow the selected row");
        assert!(text.contains("PgUp/PgDn"));
    }

    #[test]
    fn popup_rect_is_stable_across_detail_lengths() {
        let mut short = dialog_with(vec![sourced("Short detail", 90)]);
        let mut long = dialog_with(vec![long_item("Long detail", 90, 70)]);
        let (_, short_hits) = render_dialog(
            &mut short,
            140,
            40,
            ThemePalette::default(),
            IconMode::Unicode,
        );
        let (_, long_hits) = render_dialog(
            &mut long,
            140,
            40,
            ThemePalette::default(),
            IconMode::Unicode,
        );
        assert_eq!(
            short_hits.body.expect("body").dialog_area,
            long_hits.body.expect("body").dialog_area,
            "selection content must not resize the dialog"
        );
    }

    #[test]
    fn ascii_mode_uses_text_pointer_and_ascii_scrollbar() {
        let mut dialog = dialog_with(
            (0..10)
                .map(|index| long_item(&format!("Suggestion {index}"), 50 + index, 4))
                .collect(),
        );
        let (buffer, hits) = render_dialog(
            &mut dialog,
            140,
            24,
            ThemePalette::default(),
            IconMode::Ascii,
        );
        let text = buffer_text(&buffer);
        assert!(hits.info.expect("info").list_row_count > hits.info.expect("info").list_viewport);
        assert!(text.contains("> 01"), "ascii pointer:\n{text}");
        assert!(text.contains('*'), "ascii active filter marker:\n{text}");
        assert!(text.contains('#'), "ascii scrollbar thumb:\n{text}");
    }

    #[test]
    fn short_terminals_collapse_chrome_and_unpin_detail_header() {
        let mut dialog = sample_dialog();
        let (_, hits) = render_dialog(
            &mut dialog,
            140,
            16,
            ThemePalette::default(),
            IconMode::Unicode,
        );
        let info = hits.info.expect("info");
        assert!(info.split);
        assert!(
            !info.detail_pinned,
            "pinned header leaves too little room at height 16"
        );

        let mut dialog = sample_dialog();
        let (_, hits) = render_dialog(
            &mut dialog,
            64,
            12,
            ThemePalette::default(),
            IconMode::Unicode,
        );
        let info = hits.info.expect("info");
        assert!(!info.split);
        assert!(
            info.combined_viewport >= 3,
            "at least three body rows preserved: {info:?}"
        );

        let mut dialog = sample_dialog();
        let (_, hits) = render_dialog(
            &mut dialog,
            64,
            11,
            ThemePalette::default(),
            IconMode::Unicode,
        );
        let info = hits.info.expect("info");
        assert!(!info.split);
        assert!(
            info.combined_viewport >= 3,
            "ultra-short terminals still keep three body rows: {info:?}"
        );
    }

    #[test]
    fn rich_markdown_image_and_long_url_render_in_detail() {
        let mut entry = sourced("Rich detail", 88);
        entry.suggestion.rationale =
            "- First benefit\n- Second benefit\n\n```rust\nlet x = 1;\n```\n\n![chart](chart.png)\n\nFollowing paragraph text.".into();
        entry.suggestion.evidence[0].url = Some(
            "https://source.example/a/very/long/path/that/wraps/across/multiple/lines/report.pdf"
                .into(),
        );
        let mut dialog = dialog_with(vec![entry]);
        let (buffer, _hits) = render_dialog(
            &mut dialog,
            140,
            40,
            ThemePalette::default(),
            IconMode::Unicode,
        );
        let text = buffer_text(&buffer);
        for needle in ["First benefit", "let x = 1;", "Following paragraph text."] {
            assert!(text.contains(needle), "missing {needle:?}:\n{text}");
        }
        let (_, why_y) = find_fragment(&buffer, "WHY IT MATTERS");
        let (_, url_y) = find_fragment(&buffer, "https://source.example/a/very/long/path");
        assert!(url_y > why_y, "evidence URL follows the rationale");
    }

    #[test]
    fn footer_wraps_to_two_rows_at_narrow_widths() {
        let mut dialog = sample_dialog();
        let (buffer, hits) = render_dialog(
            &mut dialog,
            70,
            30,
            ThemePalette::default(),
            IconMode::Unicode,
        );
        let text = buffer_text(&buffer);
        assert!(!hits.info.expect("info").split);
        assert!(text.contains("Select"), "footer first row:\n{text}");
        assert!(text.contains("Esc Close"), "footer second row:\n{text}");
    }

    #[test]
    fn zero_suggestions_and_long_title_render_states() {
        let mut dialog = dialog_with(vec![]);
        let (buffer, _hits) = render_dialog(
            &mut dialog,
            140,
            40,
            ThemePalette::default(),
            IconMode::Unicode,
        );
        assert!(buffer_text(&buffer).contains("No feature suggestions."));

        let long_title = "A ".to_owned() + &"very long suggestion title with many words ".repeat(3);
        let mut dialog = dialog_with(vec![sourced(long_title.trim(), 77)]);
        let (buffer, _hits) = render_dialog(
            &mut dialog,
            140,
            40,
            ThemePalette::default(),
            IconMode::Unicode,
        );
        let text = buffer_text(&buffer);
        assert!(text.contains('…'), "list title ellipsizes:\n{text}");
        assert!(
            text.contains("very long suggestion title with many words"),
            "full title in details:\n{text}"
        );
    }

    #[test]
    fn inline_embedded_images_keep_projection_and_hit_coordinates() {
        let mut first = sourced("First selected", 80);
        first.suggestion.rationale =
            "Intro text.\n\n![chart](https://pictures.invalid/chart.png)\n\nAfter image.".into();
        let mut dialog = dialog_with(vec![
            first,
            sourced("Second later target", 70),
            sourced("Third later target", 60),
        ]);
        let mut images = model_images::Images::default();
        let (buffer, hits) = render_dialog_with_images(
            &mut dialog,
            84,
            32,
            ThemePalette::default(),
            IconMode::Unicode,
            &mut images,
        );
        let info = hits.info.expect("info");
        assert!(!info.split);
        let text = buffer_text(&buffer);
        assert!(text.contains("[remote: pictures.invalid]"), "{text}");

        let (_, second_y) = find_fragment(&buffer, "Second later target");
        let hit = hits
            .rows
            .iter()
            .find(|hit| hit.index == 1)
            .expect("second row hit");
        assert_eq!(
            hit.area.y, second_y,
            "row hit follows the inserted image label"
        );

        let body_y = hits.body.expect("body").content_area.y;
        let (_, label_y) = find_fragment(&buffer, "[remote: pictures.invalid]");
        let projection = images.dialog.as_ref().expect("dialog projection");
        let (at, label, _, _) = projection.additions().next().expect("image addition");
        assert!(label.is_some());
        assert_eq!(
            at,
            usize::from(label_y - body_y),
            "inline projection stays in combined-document coordinates"
        );
    }

    #[test]
    fn split_detail_reflows_pinned_header_after_scrollbar_reservation() {
        let mut entry = sourced(&"W".repeat(153), 80);
        entry.suggestion.rationale = (0..12)
            .map(|index| format!("Reason {index} shows measurable benefit for the team."))
            .collect::<Vec<_>>()
            .join("\n\n");
        let mut dialog = dialog_with(vec![entry]);
        let (buffer, hits) = render_dialog(
            &mut dialog,
            98,
            20,
            ThemePalette::default(),
            IconMode::Unicode,
        );
        let info = hits.info.expect("info");
        assert!(info.split);
        assert_eq!(info.detail_width, 50, "scrollbar reserves a detail column");
        assert!(
            !info.detail_pinned,
            "wrapping at the reserved width must unpin the header"
        );
        assert!(buffer_text(&buffer).contains("Feature Suggestions"));
    }

    #[test]
    fn anchored_popup_placement_is_respected() {
        let area = Rect::new(0, 0, 140, 40);
        let anchor = DialogAnchor {
            task_card: true,
            card_area: Rect::new(0, 0, 10, 3),
            connector_style: Style::default(),
            ownership_arrow: false,
            subtask_indicator: None,
        };
        let popup = stable_popup_rect(area, Some(&anchor));
        assert!(
            popup.x >= 12,
            "placed beside the card, not centered over it: {popup:?}"
        );
        assert_eq!(
            (popup.width, popup.height),
            (stable_width(140), stable_height(40))
        );
    }

    #[test]
    fn empty_filter_and_all_added_states_render_without_panic() {
        let mut dialog = dialog_with(vec![local("Only local", 40), local("Also local", 41)]);
        dialog.filter = FeatureSuggestionFilter::Sourced;
        let (buffer, hits) = render_dialog(
            &mut dialog,
            140,
            40,
            ThemePalette::default(),
            IconMode::Unicode,
        );
        let text = buffer_text(&buffer);
        assert!(text.contains("No suggestions match this filter."), "{text}");
        assert!(text.contains("choose All"), "{text}");
        assert!(
            hits.add_all.is_none(),
            "Add All disabled with nothing visible"
        );

        let mut dialog = sample_dialog();
        for entry in &mut dialog.features {
            entry.added = true;
        }
        let (buffer, hits) = render_dialog(
            &mut dialog,
            140,
            40,
            ThemePalette::default(),
            IconMode::Unicode,
        );
        let text = buffer_text(&buffer);
        assert!(text.contains("[ Add All 0 ]"), "{text}");
        assert!(hits.add_all.is_none());
        assert!(
            text.contains("WHY IT MATTERS"),
            "added suggestions stay readable:\n{text}"
        );
    }
}
