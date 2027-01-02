//! Master-detail rendering, keyboard shortcuts, and mouse interactions for
//! `MainTabKind::UiPreview`. All rendering stays strictly disk-free.
use super::super::*;
use crate::ui_preview_store::{
    UiPreviewChangeRecord, UiPreviewImageSlot, UiPreviewRecord, UiPreviewSourceSpec,
};
use crate::ui_preview_types::{UiCaptureKind, valid_relative_path};

const SPINNER: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

fn wrap_words(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        if paragraph.trim().is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        for word in paragraph.split_whitespace() {
            if current.is_empty() {
                current = word.to_owned();
            } else if display_width(&current) + 1 + display_width(word) <= width {
                current.push(' ');
                current.push_str(word);
            } else {
                lines.push(std::mem::take(&mut current));
                current = word.to_owned();
            }
            while display_width(&current) > width {
                let mut used = 0;
                let mut cut = 0;
                for (index, ch) in current.char_indices() {
                    let w = display_width(&ch.to_string());
                    if used + w > width && cut > 0 {
                        break;
                    }
                    used += w;
                    cut = index + ch.len_utf8();
                    if used >= width {
                        break;
                    }
                }
                if cut == 0 || cut >= current.len() {
                    break;
                }
                lines.push(current[..cut].to_owned());
                current = current[cut..].to_owned();
            }
        }
        if !current.is_empty() {
            lines.push(current);
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn truncate_line(text: &str, width: usize) -> String {
    if display_width(text) <= width {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let w = display_width(&ch.to_string());
        if used + w > width {
            break;
        }
        out.push(ch);
        used += w;
    }
    out
}

fn capture_badge(change: &UiPreviewChangeRecord, ascii: bool) -> &'static str {
    let mut screenshot = false;
    let mut mockup = false;
    for slot in [&change.before, &change.after] {
        let kind = match slot {
            UiPreviewImageSlot::Available(asset) => Some(asset.capture_kind),
            UiPreviewImageSlot::Unavailable { capture_kind, .. } => *capture_kind,
            UiPreviewImageSlot::NotApplicable => None,
        };
        match kind {
            Some(UiCaptureKind::Screenshot) => screenshot = true,
            Some(UiCaptureKind::Mockup) => mockup = true,
            None => {}
        }
    }
    if ascii {
        if screenshot {
            "[IMG]"
        } else if mockup {
            "[MOCK]"
        } else {
            ""
        }
    } else if screenshot {
        "●"
    } else if mockup {
        "◐"
    } else {
        ""
    }
}

struct ReadyRenderState {
    preview_id: Uuid,
    selected_change: usize,
    selected_source: usize,
    focus: UiPreviewFocus,
    zoom: UiPreviewZoom,
    show_sidebar: bool,
    detail_scroll: usize,
    pane_focused: bool,
}

fn scroll_ui_preview_detail(tab: &mut UiPreviewTab, delta: isize) {
    let current = tab
        .detail_max_scroll
        .map_or(tab.detail_scroll, |max| tab.detail_scroll.min(max));
    let next = current.saturating_add_signed(delta);
    tab.detail_scroll = tab.detail_max_scroll.map_or(next, |max| next.min(max));
}

pub(in crate::tui) fn ui_preview_model_candidates(
    harness: HarnessKind,
    model: Option<&str>,
    effort: Option<&str>,
    icon_mode: IconMode,
) -> Vec<String> {
    use crate::harness_catalog::antigravity::{model_choice, split_effort_suffix};
    let provider = harness.real_kind().display_name();
    let model_value = model.filter(|value| !value.trim().is_empty());
    let (model_text, embedded_effort) = match model_value {
        Some(value) if harness.real_kind() == HarnessKind::Antigravity => {
            let (name, embedded) = model_choice(value, value);
            let base = split_effort_suffix(name).map_or(name, |(base, _)| base);
            (model_label(base), embedded)
        }
        Some(value) => (model_label(value), None),
        None => ("Automatic".to_owned(), None),
    };
    let effort_text = effort
        .filter(|value| !value.trim().is_empty())
        .or(embedded_effort)
        .map_or_else(
            || "Automatic".to_owned(),
            |value| review_effort_label(value).to_owned(),
        );
    let mut candidates = Vec::new();
    let mut push = |text: String| {
        let text = model_execution::ascii(&sanitize_plain_text(&text), icon_mode);
        if !text.trim().is_empty() && !candidates.contains(&text) {
            candidates.push(text);
        }
    };
    push(format!("{provider} / {model_text} / {effort_text}"));
    push(format!("{model_text} / {effort_text}"));
    push(model_text);
    candidates
}

pub(in crate::tui) fn ui_preview_right_candidates(
    elapsed_ms: Option<u64>,
    cost_usd: Option<f64>,
    icon_mode: IconMode,
) -> Vec<String> {
    let Some(elapsed_ms) = elapsed_ms else {
        return Vec::new();
    };
    let time = super::super::dashboard::compact_duration(elapsed_ms / 1_000);
    match cost_usd {
        Some(cost) => {
            let sep = if icon_mode == IconMode::Ascii {
                "|"
            } else {
                "·"
            };
            vec![format!("${cost:.2} {sep} {time}"), time]
        }
        None => vec![time],
    }
}

impl TuiApp {
    pub(in crate::tui) fn render_ui_preview_tab(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        tab_id: u64,
        pane_focused: bool,
    ) {
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return;
        };
        let icon_mode = self.icon_mode;
        // Snapshot immutable state before dropping the tab borrow so
        // `self.images.paint_box` can borrow `self.images` mutably.
        let (
            status_kind,
            record,
            preview_id,
            selected_change,
            selected_source,
            focus,
            zoom,
            show_sidebar,
            has_destination,
            detail_scroll,
            loading_progress,
            spinner_elapsed_ms,
            status_message,
            model_candidates,
            right_candidates,
        ) = {
            let MainTabKind::UiPreview(tab) = &mut self.tabs[index].kind else {
                return;
            };
            // Always clear interactive hit rects so non-Ready or empty frames
            // never retain stale clickable targets.
            tab.list_hits.clear();
            tab.source_hits.clear();
            tab.list_area = None;
            tab.meta_area = None;
            tab.zoom_rect = None;
            tab.rerun_rect = None;
            tab.cancel_rect = None;
            tab.close_rect = None;
            tab.last_width = area.width;
            let kind = match &tab.status {
                UiPreviewTabStatus::Loading { .. } => 0,
                UiPreviewTabStatus::Restoring => 1,
                UiPreviewTabStatus::Ready(_) => 2,
                UiPreviewTabStatus::Failed { .. } => 3,
                UiPreviewTabStatus::Cancelled { .. } => 4,
            };
            let profile_candidates = |profile: &UiPreviewRunProfile| {
                ui_preview_model_candidates(
                    profile.harness,
                    profile.model.as_deref(),
                    profile.effort.as_deref(),
                    icon_mode,
                )
            };
            let (progress, spinner_ms, message, candidates, right) = match &tab.status {
                UiPreviewTabStatus::Loading {
                    started_at,
                    progress,
                    profile,
                } => {
                    let elapsed =
                        u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
                    (
                        progress.clone(),
                        elapsed,
                        String::new(),
                        profile_candidates(profile),
                        ui_preview_right_candidates(Some(elapsed), None, icon_mode),
                    )
                }
                UiPreviewTabStatus::Restoring => (
                    "Restoring preview…".to_owned(),
                    0,
                    String::new(),
                    Vec::new(),
                    Vec::new(),
                ),
                UiPreviewTabStatus::Ready(record) => {
                    let usage = &record.usage;
                    (
                        String::new(),
                        0,
                        String::new(),
                        ui_preview_model_candidates(
                            usage.harness,
                            usage
                                .confirmed_model
                                .as_deref()
                                .or(usage.requested_model.as_deref()),
                            usage
                                .confirmed_effort
                                .as_deref()
                                .or(usage.requested_effort.as_deref()),
                            icon_mode,
                        ),
                        ui_preview_right_candidates(
                            Some(usage.elapsed_ms),
                            usage.cost_usd,
                            icon_mode,
                        ),
                    )
                }
                UiPreviewTabStatus::Failed {
                    message,
                    profile,
                    elapsed_ms,
                } => (
                    String::new(),
                    0,
                    message.clone(),
                    profile.as_ref().map_or_else(Vec::new, profile_candidates),
                    ui_preview_right_candidates(*elapsed_ms, None, icon_mode),
                ),
                UiPreviewTabStatus::Cancelled {
                    profile,
                    elapsed_ms,
                } => (
                    String::new(),
                    0,
                    "UI preview cancelled.".to_owned(),
                    profile.as_ref().map_or_else(Vec::new, profile_candidates),
                    ui_preview_right_candidates(*elapsed_ms, None, icon_mode),
                ),
            };
            (
                kind,
                tab.record().cloned(),
                tab.preview_id,
                tab.selected_change,
                tab.selected_source,
                tab.focus,
                tab.zoom,
                tab.show_sidebar,
                tab.destination.is_some(),
                tab.detail_scroll,
                progress,
                spinner_ms,
                message,
                candidates,
                right,
            )
        };
        let palette = self.palette;
        let ascii = self.icon_mode == IconMode::Ascii;
        frame.render_widget(
            focused_panel_block(UI_PREVIEW_TAB_TITLE, pane_focused, palette),
            area,
        );
        if area.width >= 3 && area.height >= 1 {
            let left_width = display_width(UI_PREVIEW_TAB_TITLE);
            let inner_border_width = usize::from(area.width.saturating_sub(2));
            let left_end = area
                .x
                .saturating_add(1)
                .saturating_add(left_width.min(usize::from(u16::MAX)) as u16)
                .min(area.right().saturating_sub(1));
            let right_start = right_candidates
                .iter()
                .find(|candidate| left_width + 1 + display_width(candidate) <= inner_border_width)
                .map_or_else(
                    || area.right().saturating_sub(1),
                    |text| {
                        let width = display_width(text).min(usize::from(u16::MAX)) as u16;
                        let x = area.right().saturating_sub(1).saturating_sub(width);
                        frame.render_widget(
                            Paragraph::new(Span::styled(text.clone(), palette.muted_style())),
                            Rect::new(x, area.y, width, 1),
                        );
                        x
                    },
                );
            let gap = usize::from(right_start.saturating_sub(left_end));
            // Two padding spaces plus one border cell on each side, matching
            // `TASK_OUTPUT_MODEL_HEADER_BORDER_OVERHEAD` in `src/tui/tasks.rs`.
            let max_text_width = gap.saturating_sub(4);
            if let Some(text) =
                fit_centered_model_header(&model_candidates, max_text_width, self.icon_mode)
            {
                let padded = format!(" {text} ");
                let padded_width = display_width(&padded);
                if gap >= padded_width {
                    let x = left_end.saturating_add(((gap - padded_width) / 2) as u16);
                    frame.render_widget(
                        Paragraph::new(Span::styled(padded, palette.muted_style())),
                        Rect::new(x, area.y, padded_width.min(usize::from(u16::MAX)) as u16, 1),
                    );
                }
            }
        }
        let inner = inner_panel_rect(area);
        if inner.height == 0 || inner.width == 0 {
            return;
        }
        let footer_height = 1u16.min(inner.height);
        let body = Rect {
            height: inner.height.saturating_sub(footer_height),
            ..inner
        };
        let footer = Rect {
            y: inner.y + body.height,
            height: footer_height,
            ..inner
        };
        let has_changes = record.as_ref().is_some_and(|r| !r.changes.is_empty());
        let mut zoom_rect = None;
        let mut rerun_rect = None;
        let mut cancel_rect = None;
        let mut close_rect = None;
        {
            let row = footer;
            let mut x = row.x;
            let mut button = |label: &str, out: &mut Option<Rect>| {
                let width = (display_width(label) as u16).min(row.width.saturating_sub(x - row.x));
                if width == 0 || x >= row.right() {
                    return;
                }
                let rect = Rect { x, width, ..row };
                frame.render_widget(
                    Paragraph::new(Line::from(Span::styled(
                        label.to_owned(),
                        Style::default().fg(palette.accent),
                    ))),
                    rect,
                );
                *out = Some(rect);
                x = x.saturating_add(width).saturating_add(2);
            };
            match status_kind {
                0 => button("[ Cancel ]", &mut cancel_rect),
                2..=4 => button("[ Re-run ]", &mut rerun_rect),
                _ => {}
            }
            if status_kind == 2 && has_changes {
                let zoom_label = format!("[z: {}]", zoom.label());
                button(&zoom_label, &mut zoom_rect);
            }
            if has_destination {
                button("[ Back to Dialog ]", &mut close_rect);
            }
            let hint = match status_kind {
                0 => "[c]/[Esc] Cancel",
                1 => "[Esc] Close",
                2 if has_changes => "[l] Sidebar  [r] Re-run  [b]/[a] Open image  Enter: source",
                2..=4 => "[r] Re-run  [Esc] Close",
                _ => "",
            };
            if x < row.right() {
                frame.render_widget(
                    Paragraph::new(Span::styled(
                        truncate_line(hint, usize::from(row.right().saturating_sub(x))),
                        Style::default().fg(palette.muted),
                    )),
                    Rect {
                        x,
                        width: row.right().saturating_sub(x),
                        ..row
                    },
                );
            }
        }
        match status_kind {
            0 | 1 => {
                if status_kind == 1 {
                    frame.render_widget(Paragraph::new("Restoring preview…"), body);
                } else {
                    let frame_step = (spinner_elapsed_ms / 250) as usize;
                    let spin = if ascii {
                        "-\\|/"
                            .chars()
                            .nth(frame_step % 4)
                            .unwrap_or('-')
                            .to_string()
                    } else {
                        SPINNER[frame_step % SPINNER.len()].to_owned()
                    };
                    let lines = [
                        format!("{spin} {loading_progress}"),
                        "Images are captured in isolated before/after worktrees.".to_owned(),
                    ];
                    frame.render_widget(
                        Paragraph::new(lines.join("\n")).wrap(Wrap { trim: true }),
                        body,
                    );
                }
            }
            3 | 4 => {
                let text =
                    format!("{status_message}\n\nUse [ Re-run ] below (or press r) to try again.");
                frame.render_widget(
                    Paragraph::new(text)
                        .style(Style::default().fg(palette.warning))
                        .wrap(Wrap { trim: true }),
                    body,
                );
            }
            2 => {
                if let Some(record) = record {
                    self.render_ui_preview_ready(
                        frame,
                        body,
                        tab_id,
                        &record,
                        ReadyRenderState {
                            preview_id,
                            selected_change,
                            selected_source,
                            focus,
                            zoom,
                            show_sidebar,
                            detail_scroll,
                            pane_focused,
                        },
                    );
                }
            }
            _ => {}
        }
        if let MainTabKind::UiPreview(tab) = &mut self.tabs[index].kind {
            tab.zoom_rect = zoom_rect;
            tab.rerun_rect = rerun_rect;
            tab.cancel_rect = cancel_rect;
            tab.close_rect = close_rect;
        }
    }

    fn render_ui_preview_ready(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        tab_id: u64,
        record: &UiPreviewRecord,
        state: ReadyRenderState,
    ) {
        let palette = self.palette;
        let ascii = self.icon_mode == IconMode::Ascii;
        if area.width == 0 || area.height == 0 {
            return;
        }
        if record.changes.is_empty() {
            let text = format!(
                "{}\n\n{} changed file(s) reviewed; no user-visible UI changes were identified.",
                record.summary,
                record.changed_files.len()
            );
            frame.render_widget(Paragraph::new(text).wrap(Wrap { trim: true }), area);
            return;
        }
        let selected_change = state.selected_change.min(record.changes.len() - 1);
        let change = &record.changes[selected_change];
        let selected_source = state
            .selected_source
            .min(change.sources.len().saturating_sub(1));

        let (list_area, detail_area) = if !state.show_sidebar {
            (None, area)
        } else if area.width >= 96 {
            let sidebar_w = ((u32::from(area.width) * 28 / 100) as u16).clamp(24, 38);
            let cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Length(sidebar_w), Constraint::Min(0)])
                .split(area);
            (Some(cols[0]), cols[1])
        } else {
            let list_h = ((record.changes.len() + 2) as u16)
                .clamp(3, 6)
                .min(area.height);
            let rows = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(list_h), Constraint::Min(0)])
                .split(area);
            (Some(rows[0]), rows[1])
        };

        let mut list_hits = Vec::new();
        let mut list_scroll = 0;
        if let Some(list_area) = list_area {
            let list_border = if state.pane_focused && state.focus == UiPreviewFocus::List {
                palette.focus_border_style()
            } else {
                palette.border_style()
            };
            frame.render_widget(
                Block::default()
                    .title(format!("UI Changes ({})", record.changes.len()))
                    .borders(Borders::ALL)
                    .border_style(list_border),
                list_area,
            );
            let inner = inner_panel_rect(list_area);
            let cap = usize::from(inner.height);
            let start = (selected_change + 1).saturating_sub(cap);
            list_scroll = start;
            for (i, item) in record.changes.iter().enumerate().skip(start).take(cap) {
                let rect = Rect {
                    y: inner.y + (i - start) as u16,
                    height: 1,
                    ..inner
                };
                let badge = capture_badge(item, ascii);
                let label = format!(
                    "{}. {}{}",
                    i + 1,
                    item.title,
                    if badge.is_empty() {
                        String::new()
                    } else {
                        format!(" {badge}")
                    }
                );
                let style = if i == selected_change {
                    Style::default().bg(palette.accent).fg(Color::Black)
                } else {
                    Style::default().fg(palette.text)
                };
                frame.render_widget(
                    Paragraph::new(truncate_line(&label, usize::from(rect.width))).style(style),
                    rect,
                );
                list_hits.push((rect, i));
            }
        }

        // Detail pane: metadata (top) + images (bottom).
        let meta_h = (detail_area.height / 3)
            .clamp(3, 12)
            .min(detail_area.height);
        let meta_area = Rect {
            height: meta_h,
            ..detail_area
        };
        let images_area = Rect {
            y: detail_area.y + meta_h,
            height: detail_area.height.saturating_sub(meta_h),
            ..detail_area
        };
        let width = usize::from(meta_area.width);
        let bold = Style::default().add_modifier(Modifier::BOLD);
        #[derive(Clone)]
        enum MetaRow {
            Text(String, Style),
            Source(usize),
        }
        let mut rows: Vec<MetaRow> = Vec::new();
        rows.push(MetaRow::Text(String::new(), Style::default()));
        rows.push(MetaRow::Text(
            truncate_line(&change.title, width),
            Style::default()
                .fg(palette.text)
                .add_modifier(Modifier::BOLD),
        ));
        rows.push(MetaRow::Text(String::new(), Style::default()));
        for line in wrap_words(&change.description, width) {
            rows.push(MetaRow::Text(line, Style::default().fg(palette.text)));
        }
        rows.push(MetaRow::Text(String::new(), Style::default()));
        rows.push(MetaRow::Text("Sources:".to_owned(), bold));
        if change.sources.is_empty() {
            rows.push(MetaRow::Text(
                "  (none reported)".to_owned(),
                Style::default().fg(palette.muted),
            ));
        }
        let first_source_row = rows.len();
        for i in 0..change.sources.len() {
            rows.push(MetaRow::Source(i));
        }
        let meta_cap = usize::from(meta_area.height);
        let max_scroll = rows.len().saturating_sub(meta_cap);
        let mut render_scroll = state.detail_scroll.min(max_scroll);
        let mut sources_auto_scrolled = false;
        if state.focus == UiPreviewFocus::Sources && !change.sources.is_empty() && meta_cap > 0 {
            let target_row = first_source_row + selected_source;
            if target_row < render_scroll {
                render_scroll = target_row;
                sources_auto_scrolled = true;
            } else if target_row >= render_scroll + meta_cap {
                render_scroll = (target_row + 1).saturating_sub(meta_cap);
                sources_auto_scrolled = true;
            }
            render_scroll = render_scroll.min(max_scroll);
        }
        let mut source_hits = Vec::new();
        for (visible, row) in rows.iter().skip(render_scroll).take(meta_cap).enumerate() {
            let rect = Rect {
                y: meta_area.y + visible as u16,
                height: 1,
                ..meta_area
            };
            match row {
                MetaRow::Text(text, style) => {
                    frame.render_widget(
                        Paragraph::new(Line::from(Span::styled(text.clone(), *style))),
                        rect,
                    );
                }
                MetaRow::Source(source_index) => {
                    let source = &change.sources[*source_index];
                    let range = source.end_line.map_or_else(
                        || format!("{}", source.start_line),
                        |end| format!("{}-{end}", source.start_line),
                    );
                    let active_source =
                        state.focus == UiPreviewFocus::Sources && *source_index == selected_source;
                    let marker = if active_source { ">" } else { " " };
                    let label = format!("{marker} {}:{range}", source.path);
                    let style = if active_source {
                        Style::default()
                            .fg(palette.accent)
                            .add_modifier(Modifier::BOLD)
                    } else if state.focus == UiPreviewFocus::Sources {
                        Style::default().fg(palette.accent)
                    } else {
                        Style::default().fg(palette.text)
                    };
                    frame.render_widget(
                        Paragraph::new(truncate_line(&label, width)).style(style),
                        rect,
                    );
                    source_hits.push((rect, *source_index));
                }
            }
        }
        if let Some(index) = self.tab_index_by_id(tab_id)
            && let MainTabKind::UiPreview(tab) = &mut self.tabs[index].kind
        {
            tab.list_hits = list_hits;
            tab.source_hits = source_hits;
            tab.list_area = list_area;
            tab.meta_area = Some(meta_area);
            tab.list_scroll = list_scroll;
            tab.detail_max_scroll = Some(max_scroll);
            if sources_auto_scrolled {
                tab.detail_scroll = render_scroll;
            }
            tab.selected_change = selected_change;
            tab.selected_source = selected_source;
        }

        let images_focused = state.pane_focused && state.focus == UiPreviewFocus::Images;
        match state.zoom {
            UiPreviewZoom::BeforeOnly => {
                self.render_ui_preview_image_panel(
                    frame,
                    images_area,
                    true,
                    &change.before,
                    state.preview_id,
                    images_focused,
                );
            }
            UiPreviewZoom::AfterOnly => {
                self.render_ui_preview_image_panel(
                    frame,
                    images_area,
                    false,
                    &change.after,
                    state.preview_id,
                    images_focused,
                );
            }
            UiPreviewZoom::SideBySide => {
                let direction = if images_area.width >= 56 {
                    Direction::Horizontal
                } else {
                    Direction::Vertical
                };
                let parts = Layout::default()
                    .direction(direction)
                    .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
                    .split(images_area);
                self.render_ui_preview_image_panel(
                    frame,
                    parts[0],
                    true,
                    &change.before,
                    state.preview_id,
                    images_focused,
                );
                self.render_ui_preview_image_panel(
                    frame,
                    parts[1],
                    false,
                    &change.after,
                    state.preview_id,
                    images_focused,
                );
            }
        }
    }

    fn render_ui_preview_image_panel(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        before: bool,
        slot: &UiPreviewImageSlot,
        preview_id: Uuid,
        focused: bool,
    ) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let palette = self.palette;
        let ascii = self.icon_mode == IconMode::Ascii;
        let sep = if ascii { "|" } else { "·" };
        let times = if ascii { "x" } else { "×" };
        let dash = if ascii { "-" } else { "—" };
        let side = if before { "Before" } else { "After" };
        let (kind_label, dims, note) = match slot {
            UiPreviewImageSlot::Available(asset) => (
                asset.capture_kind.label().to_owned(),
                format!("{}{times}{}", asset.width, asset.height),
                asset.note.clone(),
            ),
            UiPreviewImageSlot::Unavailable {
                capture_kind, note, ..
            } => (
                capture_kind.map_or("Unavailable".to_owned(), |k| k.label().to_owned()),
                String::new(),
                note.clone(),
            ),
            UiPreviewImageSlot::NotApplicable => (dash.to_owned(), String::new(), None),
        };
        let title = if dims.is_empty() {
            format!("{side} {sep} {kind_label}")
        } else {
            format!("{side} {sep} {kind_label} {sep} {dims}")
        };
        let border_style = if focused {
            palette.focus_border_style()
        } else {
            palette.border_style()
        };
        frame.render_widget(
            Block::default()
                .title(title)
                .borders(Borders::ALL)
                .border_style(border_style),
            area,
        );
        let mut inner = inner_panel_rect(area);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        if let Some(note_text) = note.as_deref()
            && inner.height > 2
        {
            frame.render_widget(
                Paragraph::new(Span::styled(
                    truncate_line(note_text, usize::from(inner.width)),
                    Style::default().fg(palette.muted),
                )),
                Rect {
                    y: inner.y + inner.height - 1,
                    height: 1,
                    ..inner
                },
            );
            inner.height -= 1;
        }
        match slot {
            UiPreviewImageSlot::Available(asset) => {
                let source = crate::tui::image_history::display::OriginalRef::ui_preview(
                    &self.state_dir,
                    preview_id,
                    &asset.filename,
                    &asset.digest,
                );
                let label = format!(
                    "{side} {} {}{times}{}",
                    asset.capture_kind.label(),
                    asset.width,
                    asset.height
                );
                self.images.paint_box(frame, inner, source, &label);
            }
            UiPreviewImageSlot::NotApplicable => {
                let text = if before {
                    "Not present before this change"
                } else {
                    "Removed by this change"
                };
                frame.render_widget(
                    Paragraph::new(text)
                        .style(Style::default().fg(palette.muted))
                        .alignment(Alignment::Center)
                        .wrap(Wrap { trim: true }),
                    Rect {
                        y: inner.y + inner.height / 2,
                        height: inner.height - inner.height / 2,
                        ..inner
                    },
                );
            }
            UiPreviewImageSlot::Unavailable { reason, .. } => {
                let start_y = inner.y + inner.height / 3;
                frame.render_widget(
                    Paragraph::new(format!("Image unavailable: {reason}"))
                        .style(Style::default().fg(palette.warning))
                        .alignment(Alignment::Center)
                        .wrap(Wrap { trim: true }),
                    Rect {
                        y: start_y,
                        height: inner.bottom().saturating_sub(start_y).max(1),
                        ..inner
                    },
                );
            }
        }
    }

    fn rerun_ui_preview_tab(
        &mut self,
        tab_id: u64,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        if !self.ensure_workspace_owner("preview UI changes") {
            return false;
        }
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return false;
        };
        let (source, old_preview_id) = match &self.tabs[index].kind {
            MainTabKind::UiPreview(tab) => (tab.source.clone(), tab.preview_id),
            _ => return false,
        };
        self.cancel_ui_preview(old_preview_id);
        let preview_id = Uuid::new_v4();
        let profile =
            UiPreviewRunProfile::from_profile(&self.effective_role_profile(HarnessRole::UiPreview));
        if let MainTabKind::UiPreview(tab) = &mut self.tabs[index].kind {
            tab.preview_id = preview_id;
            tab.selected_change = 0;
            tab.selected_source = 0;
            tab.detail_scroll = 0;
            tab.detail_max_scroll = None;
            tab.status = UiPreviewTabStatus::Loading {
                started_at: Instant::now(),
                progress: "Preparing isolated worktrees…".into(),
                profile,
            };
        }
        self.spawn_ui_preview_job(preview_id, tab_id, source, true, tx);
        true
    }

    fn open_ui_preview_source(&mut self, tab_id: u64, source_index: usize) {
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return;
        };
        let (spec, source) = match &self.tabs[index].kind {
            MainTabKind::UiPreview(tab) => {
                let Some(record) = tab.record() else { return };
                let Some(change) = record.changes.get(tab.selected_change) else {
                    return;
                };
                let Some(source) = change.sources.get(source_index).cloned() else {
                    return;
                };
                (tab.source.clone(), source)
            }
            _ => return,
        };
        if !valid_relative_path(&source.path) {
            self.error_message = Some(format!("Invalid source path {:?}", source.path));
            return;
        }
        let base_dir = match &spec {
            UiPreviewSourceSpec::CurrentChanges { repo_root, .. }
            | UiPreviewSourceSpec::BaseBranch { repo_root, .. }
            | UiPreviewSourceSpec::Commit { repo_root, .. } => repo_root.clone(),
            UiPreviewSourceSpec::TaskStep {
                task_id, step_id, ..
            } => {
                let task = self.recent_task(*task_id);
                let live = task
                    .and_then(|t| t.metadata.step(step_id).and_then(|s| s.worktree.clone()))
                    .filter(|p| p.exists())
                    .or_else(|| {
                        task.and_then(|t| {
                            t.metadata
                                .steps
                                .iter()
                                .find_map(|s| s.worktree.clone())
                                .filter(|p| p.exists())
                        })
                    });
                if let Some(live) = live {
                    live
                } else if let Some(task) = self.recent_task(*task_id) {
                    task.metadata.target.clone()
                } else {
                    self.base_dir.clone()
                }
            }
        };
        let path = base_dir.join(&source.path);
        let width = match &self.tabs[index].kind {
            MainTabKind::UiPreview(tab) => tab.last_width.max(20).saturating_sub(4),
            _ => 80,
        };
        let mut file = super::super::explorer::read_only_file_tab(&base_dir, path, 0, 0);
        file.link_origin = Some(tab_id);
        file.scroll = super::super::explorer::source_scroll_for_line(
            &mut file,
            source.start_line as usize,
            width,
            self.palette,
        );
        self.push_tab(MainTabKind::File(file));
        self.focus_pane = FocusPane::Main;
    }

    fn open_ui_preview_image(&mut self, tab_id: u64, before: bool) {
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return;
        };
        let (preview_id, asset) = match &self.tabs[index].kind {
            MainTabKind::UiPreview(tab) => {
                let Some(record) = tab.record() else { return };
                let Some(change) = record.changes.get(tab.selected_change) else {
                    return;
                };
                let slot = if before {
                    &change.before
                } else {
                    &change.after
                };
                let UiPreviewImageSlot::Available(asset) = slot else {
                    self.status_message = Some("No image to open for this side.".into());
                    return;
                };
                (tab.preview_id, asset.clone())
            }
            _ => return,
        };
        let source = crate::tui::image_history::display::OriginalRef::ui_preview(
            &self.state_dir,
            preview_id,
            &asset.filename,
            &asset.digest,
        );
        self.open_registered_image(source, Some(asset.digest));
    }

    pub(in crate::tui) fn handle_ui_preview_tab_key(
        &mut self,
        key: KeyEvent,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        let Some(tab_id) = self.active_tab_id() else {
            return;
        };
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return;
        };
        let (focus, status_loading, ready, changes_len, sources_len) = match &self.tabs[index].kind
        {
            MainTabKind::UiPreview(tab) => (
                tab.focus,
                matches!(tab.status, UiPreviewTabStatus::Loading { .. }),
                matches!(tab.status, UiPreviewTabStatus::Ready(_)),
                tab.record().map_or(0, |r| r.changes.len()),
                tab.record()
                    .and_then(|r| r.changes.get(tab.selected_change))
                    .map_or(0, |c| c.sources.len()),
            ),
            _ => return,
        };
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        let mut close_after = false;
        let mut state_changed = false;
        match key.code {
            KeyCode::Tab => {
                let next = match focus {
                    UiPreviewFocus::List => UiPreviewFocus::Sources,
                    UiPreviewFocus::Sources => UiPreviewFocus::Images,
                    UiPreviewFocus::Images => UiPreviewFocus::List,
                };
                if let MainTabKind::UiPreview(tab) = &mut self.tabs[index].kind {
                    tab.focus = next;
                }
            }
            KeyCode::BackTab => {
                let next = match focus {
                    UiPreviewFocus::List => UiPreviewFocus::Images,
                    UiPreviewFocus::Sources => UiPreviewFocus::List,
                    UiPreviewFocus::Images => UiPreviewFocus::Sources,
                };
                if let MainTabKind::UiPreview(tab) = &mut self.tabs[index].kind {
                    tab.focus = next;
                }
            }
            KeyCode::Up | KeyCode::Char('k') if plain => match focus {
                UiPreviewFocus::List => {
                    if let MainTabKind::UiPreview(tab) = &mut self.tabs[index].kind {
                        let next = tab.selected_change.saturating_sub(1);
                        if next != tab.selected_change {
                            tab.selected_change = next;
                            tab.selected_source = 0;
                            tab.detail_scroll = 0;
                            tab.detail_max_scroll = None;
                            state_changed = ready;
                        }
                    }
                }
                UiPreviewFocus::Sources => {
                    if let MainTabKind::UiPreview(tab) = &mut self.tabs[index].kind {
                        tab.selected_source = tab.selected_source.saturating_sub(1);
                    }
                }
                UiPreviewFocus::Images => {
                    if let MainTabKind::UiPreview(tab) = &mut self.tabs[index].kind {
                        scroll_ui_preview_detail(tab, -1);
                    }
                }
            },
            KeyCode::Down | KeyCode::Char('j') if plain => match focus {
                UiPreviewFocus::List => {
                    if changes_len > 0
                        && let MainTabKind::UiPreview(tab) = &mut self.tabs[index].kind
                    {
                        let next = (tab.selected_change + 1).min(changes_len - 1);
                        if next != tab.selected_change {
                            tab.selected_change = next;
                            tab.selected_source = 0;
                            tab.detail_scroll = 0;
                            tab.detail_max_scroll = None;
                            state_changed = ready;
                        }
                    }
                }
                UiPreviewFocus::Sources => {
                    if sources_len > 0
                        && let MainTabKind::UiPreview(tab) = &mut self.tabs[index].kind
                    {
                        tab.selected_source = (tab.selected_source + 1).min(sources_len - 1);
                    }
                }
                UiPreviewFocus::Images => {
                    if let MainTabKind::UiPreview(tab) = &mut self.tabs[index].kind {
                        scroll_ui_preview_detail(tab, 1);
                    }
                }
            },
            KeyCode::PageDown => {
                if let MainTabKind::UiPreview(tab) = &mut self.tabs[index].kind {
                    scroll_ui_preview_detail(tab, 10);
                }
            }
            KeyCode::PageUp => {
                if let MainTabKind::UiPreview(tab) = &mut self.tabs[index].kind {
                    scroll_ui_preview_detail(tab, -10);
                }
            }
            KeyCode::Enter => match focus {
                UiPreviewFocus::Sources => {
                    let selected = match &self.tabs[index].kind {
                        MainTabKind::UiPreview(tab) => tab.selected_source,
                        _ => 0,
                    };
                    self.open_ui_preview_source(tab_id, selected);
                }
                UiPreviewFocus::List => {
                    if let MainTabKind::UiPreview(tab) = &mut self.tabs[index].kind {
                        tab.focus = UiPreviewFocus::Sources;
                    }
                }
                UiPreviewFocus::Images => self.open_ui_preview_image(tab_id, false),
            },
            KeyCode::Char('z') if plain => {
                if let MainTabKind::UiPreview(tab) = &mut self.tabs[index].kind {
                    tab.zoom = tab.zoom.next();
                    state_changed = ready;
                }
            }
            KeyCode::Char('l' | '[') if plain => {
                if let MainTabKind::UiPreview(tab) = &mut self.tabs[index].kind {
                    tab.show_sidebar = !tab.show_sidebar;
                }
            }
            KeyCode::Char('r') if plain && !status_loading => {
                self.rerun_ui_preview_tab(tab_id, tx);
            }
            KeyCode::Char('c') if plain && status_loading => {
                self.cancel_ui_preview_for_tab(tab_id);
                self.status_message = Some("UI preview cancelled".into());
            }
            KeyCode::Esc if status_loading => {
                self.cancel_ui_preview_for_tab(tab_id);
                self.status_message = Some("UI preview cancelled".into());
            }
            KeyCode::Esc => {
                close_after = true;
            }
            KeyCode::Char('b') if plain => self.open_ui_preview_image(tab_id, true),
            KeyCode::Char('a') if plain => self.open_ui_preview_image(tab_id, false),
            _ => {}
        }
        if state_changed {
            self.mark_tui_state_dirty_debounced(Instant::now());
        }
        if close_after {
            self.close_tab_by_id(tab_id);
        }
    }

    pub(in crate::tui) fn scroll_ui_preview_tab_at(
        &mut self,
        tab_id: u64,
        column: u16,
        row: u16,
        delta: isize,
    ) -> bool {
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return false;
        };
        let point = Position::new(column, row);
        let MainTabKind::UiPreview(tab) = &mut self.tabs[index].kind else {
            return false;
        };
        let ready = matches!(tab.status, UiPreviewTabStatus::Ready(_));
        let mut changed = false;
        if tab.list_area.is_some_and(|area| area.contains(point))
            || (tab.meta_area.is_none_or(|area| !area.contains(point))
                && tab.focus == UiPreviewFocus::List)
        {
            let len = tab.record().map_or(0, |r| r.changes.len());
            if len > 0 {
                let next = if delta > 0 {
                    (tab.selected_change + 1).min(len - 1)
                } else {
                    tab.selected_change.saturating_sub(1)
                };
                if next != tab.selected_change {
                    tab.selected_change = next;
                    tab.selected_source = 0;
                    tab.detail_scroll = 0;
                    tab.detail_max_scroll = None;
                    changed = ready;
                }
            }
        } else {
            scroll_ui_preview_detail(tab, delta);
        }
        if changed {
            self.mark_tui_state_dirty_debounced(Instant::now());
        }
        true
    }

    pub(in crate::tui) fn handle_ui_preview_mouse_down(
        &mut self,
        column: u16,
        row: u16,
        tx: &mpsc::UnboundedSender<TuiMessage>,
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
        let (list_hits, source_hits, zoom_rect, rerun_rect, cancel_rect, close_rect, ready) =
            match &self.tabs[index].kind {
                MainTabKind::UiPreview(tab) => (
                    tab.list_hits.clone(),
                    tab.source_hits.clone(),
                    tab.zoom_rect,
                    tab.rerun_rect,
                    tab.cancel_rect,
                    tab.close_rect,
                    matches!(tab.status, UiPreviewTabStatus::Ready(_)),
                ),
                _ => return false,
            };
        self.focus_pane(pane_id);
        self.focus_pane = FocusPane::Main;
        if zoom_rect.is_some_and(|r| r.contains(point)) {
            if let MainTabKind::UiPreview(tab) = &mut self.tabs[index].kind {
                tab.zoom = tab.zoom.next();
            }
            if ready {
                self.mark_tui_state_dirty_debounced(Instant::now());
            }
            return true;
        }
        if rerun_rect.is_some_and(|r| r.contains(point)) {
            self.rerun_ui_preview_tab(tab_id, tx);
            return true;
        }
        if cancel_rect.is_some_and(|r| r.contains(point)) {
            self.cancel_ui_preview_for_tab(tab_id);
            self.status_message = Some("UI preview cancelled".into());
            return true;
        }
        if close_rect.is_some_and(|r| r.contains(point)) {
            self.close_tab_by_id(tab_id);
            return true;
        }
        if let Some((_, i)) = list_hits.iter().find(|(rect, _)| rect.contains(point)) {
            if let MainTabKind::UiPreview(tab) = &mut self.tabs[index].kind {
                tab.selected_change = *i;
                tab.selected_source = 0;
                tab.detail_scroll = 0;
                tab.detail_max_scroll = None;
                tab.focus = UiPreviewFocus::List;
            }
            if ready {
                self.mark_tui_state_dirty_debounced(Instant::now());
            }
            return true;
        }
        if let Some((_, i)) = source_hits.iter().find(|(rect, _)| rect.contains(point)) {
            if let MainTabKind::UiPreview(tab) = &mut self.tabs[index].kind {
                tab.selected_source = *i;
                tab.focus = UiPreviewFocus::Sources;
            }
            self.open_ui_preview_source(tab_id, *i);
            return true;
        }
        false
    }
}
