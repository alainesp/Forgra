use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::tui::app::TuiApp;
use crate::tui::config::{IconMode, ThemePalette};
use crate::tui::shared::{display_width, soft_wrap_line, truncate_display_width_ascii};
use crate::tui::shell::{
    MainContentHit, MainContentHitKind, PopoverHit, PopoverHitKind, TaskDetailHitScope,
    centered_rect, clear_surface, panel_block,
};
use crate::ui_model::SemanticTone;

use super::model::{
    ChartPickerAction, ChartView, ChartsBreakdownModel, ChartsCodeModel, ChartsFilterKind,
    ChartsKpiCard, ChartsPageBody, ChartsPageModel, ChartsPresentationInput, ChartsTasksModel,
    ChartsTrendsModel, Navigation, build_charts_page_model, build_charts_picker_model,
    charts_footer_hint, window_start,
};

type Row = Line<'static>;

struct Page {
    width: usize,
    height: usize,
    ascii: bool,
    palette: ThemePalette,
    lines: Vec<Row>,
    hits: Vec<(Rect, MainContentHitKind)>,
}

impl Page {
    fn accent(&self) -> Style {
        Style::default().fg(self.palette.accent)
    }

    fn muted(&self) -> Style {
        self.palette.muted_style()
    }

    fn tone_style(&self, tone: SemanticTone) -> Style {
        match tone {
            SemanticTone::Accent | SemanticTone::Error => self.accent(),
            SemanticTone::Muted => self.muted(),
            SemanticTone::Default
            | SemanticTone::Success
            | SemanticTone::Warning
            | SemanticTone::Renamed
            | SemanticTone::Skipped => Style::default(),
        }
    }

    fn push(&mut self, text: impl Into<String>, style: Style) {
        self.lines.push(Line::styled(text.into(), style));
    }

    fn wrap(&mut self, text: impl Into<String>, style: Style) {
        self.lines.extend(soft_wrap_line(
            &Line::styled(text.into(), style),
            self.width as u16,
        ));
    }

    fn hit(&mut self, x: usize, width: usize, kind: MainContentHitKind) {
        let w = width.min(self.width.saturating_sub(x));
        if w > 0 {
            self.hits.push((
                Rect::new(x as u16, self.lines.len() as u16, w as u16, 1),
                kind,
            ));
        }
    }

    fn controls(&mut self, items: Vec<(String, MainContentHitKind, bool, SemanticTone)>) {
        let mut spans = Vec::new();
        let mut x = 0;
        for (label, kind, active, tone) in items {
            let width = display_width(&label);
            self.hit(x, width, kind);
            spans.push(Span::styled(
                label,
                if active {
                    self.palette.selection_style()
                } else {
                    self.tone_style(tone)
                },
            ));
            spans.push(Span::raw(" "));
            x += width + 1;
        }
        self.lines.push(Line::from(spans));
    }

    fn header(&mut self, model: &ChartsPageModel) {
        self.controls(
            model
                .views
                .iter()
                .map(|tab| {
                    let label = if self.width >= 43 {
                        tab.full_label
                    } else if self.width >= 29 {
                        tab.medium_label
                    } else {
                        tab.short_label
                    };
                    let name = if self.width < 21 {
                        if tab.selected && self.width >= 14 {
                            format!("{} {label}", tab.index)
                        } else {
                            format!("{}", tab.index)
                        }
                    } else {
                        format!("{} {label}", tab.index)
                    };
                    (
                        if tab.selected {
                            format!("[{name}]")
                        } else {
                            name
                        },
                        MainContentHitKind::ChartView(tab.view),
                        tab.selected,
                        tab.tone,
                    )
                })
                .collect(),
        );
        let mut items = vec![
            (
                format!("[T {}]", model.time_label),
                MainContentHitKind::ChartsFilter(ChartsFilterKind::Time),
                false,
                SemanticTone::Accent,
            ),
            (
                (if self.width < 26 {
                    "[F]"
                } else {
                    "[F Filters]"
                })
                .into(),
                MainContentHitKind::ChartsFilter(ChartsFilterKind::Workflow),
                false,
                SemanticTone::Accent,
            ),
        ];
        let mut active: Vec<_> = model
            .active_filters
            .iter()
            .map(|chip| {
                (
                    chip.label.clone(),
                    MainContentHitKind::ChartsFilter(chip.filter_kind),
                    false,
                    chip.tone,
                )
            })
            .collect();
        let used: usize = items
            .iter()
            .chain(&active)
            .map(|item| display_width(&item.0) + 1)
            .sum();
        if used > self.width && !active.is_empty() {
            items[1].0 = format!("[F {} active]", active.len());
            if self.height >= 12 {
                self.controls(items);
                let width = self.width / active.len();
                for item in &mut active {
                    item.0 = truncate_display_width_ascii(&item.0, width.saturating_sub(1));
                }
                self.controls(active);
                return;
            }
        } else {
            items.extend(active);
        }
        self.controls(items);
    }

    fn summary(&mut self, cards: &[ChartsKpiCard]) {
        let mut spans = Vec::new();
        for card in cards {
            spans.push(Span::styled(
                format!("{} ", card.label),
                self.tone_style(card.label_tone),
            ));
            let mut value_style = self.tone_style(card.value_tone);
            if card.emphasized {
                value_style = value_style.add_modifier(Modifier::BOLD);
            }
            spans.push(Span::styled(card.value.clone(), value_style));
            spans.push(Span::raw("   "));
        }
        let line = Line::from(spans);
        if line.width() <= self.width + 3 {
            self.lines.push(line);
        } else {
            let fields: Vec<String> = cards
                .iter()
                .map(|card| format!("{} {}", card.label, card.value))
                .collect();
            for pair in fields.chunks(2) {
                let line = pair.join("  ");
                if display_width(&line) <= self.width {
                    self.push(line, self.accent());
                } else {
                    for field in pair {
                        self.wrap(field, self.accent());
                    }
                }
            }
        }
    }

    fn trends(&mut self, trends: &ChartsTrendsModel, nav: &mut Navigation) {
        if trends.points.is_empty() {
            return;
        }
        let selected = trends.selected_index;
        let details = soft_wrap_line(
            &Line::styled(
                trends.selected_readout.clone(),
                self.tone_style(trends.selected_readout_tone),
            ),
            self.width as u16,
        );
        let scales = [
            trends.cost_scale_label.as_str(),
            trends.token_scale_label.as_str(),
        ];
        let label_width = if self.width < 34 { 2 } else { 7 };
        let axis = (label_width + scales[0].len().max(scales[1].len()) + 2)
            .min(self.width.saturating_sub(4));
        let room = self.width.saturating_sub(axis);
        let slot = (room / trends.points.len()).clamp(3, 10);
        let visible = (room / slot).max(1).min(trends.points.len());
        nav.page = visible;
        let from = window_start(selected, visible, trends.points.len());
        let slice = &trends.points[from..from + visible];
        if self.height >= details.len() + 10 {
            self.lines.push(Line::default());
        }
        let height = ((self
            .height
            .saturating_sub(details.len() + 2 + self.lines.len()))
            / 2)
        .clamp(1, 12);
        for (chart, scale) in scales.iter().enumerate() {
            let cost = chart == 0;
            let label = match (cost, label_width) {
                (true, 7) => "Cost",
                (false, 7) => "Tokens",
                (true, _) => "$",
                _ => "T",
            };
            for level in (0..height).rev() {
                let top = level == height - 1;
                let tick = if top {
                    *scale
                } else if level == 0 {
                    "0"
                } else {
                    ""
                };
                let axis_mark = if self.ascii { "|" } else { "│" };
                let mut spans = vec![Span::styled(
                    format!(
                        "{:<label_width$}{tick:>w$} {axis_mark}",
                        if top { label } else { "" },
                        w = axis.saturating_sub(label_width + 2)
                    ),
                    self.muted(),
                )];
                for (i, point) in slice.iter().enumerate() {
                    let amount = if cost {
                        if trends.cost_max_usd > 0.0 {
                            point.cost_usd / trends.cost_max_usd * height as f64 - level as f64
                        } else {
                            0.0
                        }
                    } else if trends.token_max > 0 {
                        point.tokens as f64 / trends.token_max as f64 * height as f64 - level as f64
                    } else {
                        0.0
                    };
                    let bar = if amount > 0.0 {
                        if self.ascii {
                            "#"
                        } else {
                            ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"]
                                [((amount * 8.0).ceil() as usize).clamp(1, 8) - 1]
                        }
                    } else if level == 0 && cost && point.cost_unknown {
                        "?"
                    } else if level == 0 {
                        "."
                    } else {
                        " "
                    };
                    let bar = bar.repeat((slot / 2).max(1));
                    let style = if point.selected {
                        self.palette.selection_style()
                    } else if amount > 0.0 {
                        self.tone_style(if cost {
                            point.cost_tone
                        } else {
                            point.token_tone
                        })
                    } else {
                        self.muted()
                    };
                    spans.push(Span::styled(format!("{bar:^slot$}"), style));
                    self.hit(
                        axis + i * slot,
                        slot,
                        MainContentHitKind::ChartRow(point.index),
                    );
                }
                self.lines.push(Line::from(spans));
            }
            if cost && self.height > details.len() + 3 {
                self.lines.push(Line::default());
            }
        }
        let mut dates = vec![Span::styled(
            format!("{:>axis$}", if from > 0 { "<" } else { "" }),
            self.muted(),
        )];
        for (i, point) in slice.iter().enumerate() {
            let marker = if point.selected {
                ">"
            } else if point.partial {
                "*"
            } else {
                " "
            };
            let tick = format!("{marker}{:02}", point.tick_number);
            dates.push(Span::styled(
                format!("{tick:^slot$}"),
                if point.selected {
                    self.palette.selection_style()
                } else {
                    self.muted()
                },
            ));
            self.hit(
                axis + i * slot,
                slot,
                MainContentHitKind::ChartRow(point.index),
            );
        }
        if from + visible < trends.points.len() && axis + visible * slot < self.width {
            dates.push(Span::styled(">", self.muted()));
        }
        self.lines.push(Line::from(dates));
        self.lines.extend(details);
    }

    fn table_line(
        &self,
        title: &str,
        task: Option<(&str, &str)>,
        metrics: Option<(&str, &str, &str)>,
    ) -> String {
        let (cost, tokens, elapsed) = metrics.unwrap_or(("Cost", "Tokens", "Time"));
        let mut tail = format!(" {cost:>10}");
        if self.width >= 31 {
            tail.push_str(&format!(" {tokens:>8}"));
        }
        if self.width >= 42 {
            tail.push_str(&format!(" {elapsed:>8}"));
        }
        if let Some((workflow, status)) = task {
            if self.width >= 61 {
                tail = format!(" {}{tail}", column(status, 11));
            }
            if self.width >= 80 {
                tail = format!(" {}{tail}", column(workflow, 15));
            }
        }
        format!(
            "{}{tail}",
            column(title, self.width.saturating_sub(display_width(&tail) + 2))
        )
    }

    fn tasks_table(&mut self, tasks: &ChartsTasksModel, nav: &mut Navigation, overflow: Vec<Row>) {
        let n = tasks.rows.len();
        nav.rows = n;
        if n == 0 {
            self.wrap(
                tasks
                    .empty_period_message
                    .unwrap_or("No tasks in this period. Esc returns to Trends."),
                self.muted(),
            );
            return;
        }
        let selected = tasks.selected_index.min(nav.rows.saturating_sub(1));
        let mut details = soft_wrap_line(
            &Line::styled(tasks.rows[selected].detail_text.clone(), self.accent()),
            self.width as u16,
        );
        details.extend(overflow);
        let header_line = self.table_line("Task", Some(("Workflow", "Status")), None);
        self.render_table_rows(
            n,
            selected,
            &header_line,
            details,
            Vec::new(),
            nav,
            |page, i| {
                let row = &tasks.rows[i];
                (
                    page.table_line(
                        &row.title,
                        Some((&row.workflow_id, row.status_id)),
                        Some((&row.cost_text, &row.tokens_text, &row.elapsed_text)),
                    ),
                    row.row_tone,
                )
            },
        );
    }

    fn breakdown_table(
        &mut self,
        breakdown: &ChartsBreakdownModel,
        nav: &mut Navigation,
        mut overflow: Vec<Row>,
    ) {
        let n = breakdown.step_rows.len();
        let mut extras = Vec::new();
        if n == 0 {
            extras.append(&mut overflow);
        }
        extras.extend(self.breakdown_tail(breakdown));
        nav.rows = n + extras.len();
        let selected = breakdown.selected_row.min(nav.rows.saturating_sub(1));
        let mut details = Vec::new();
        if selected < n {
            details = soft_wrap_line(
                &Line::styled(
                    breakdown.step_rows[selected].detail_text.clone(),
                    self.accent(),
                ),
                self.width as u16,
            );
            details.extend(overflow);
        }
        let header_line = self.table_line("Step", None, None);
        self.render_table_rows(
            n,
            selected,
            &header_line,
            details,
            extras,
            nav,
            |page, i| {
                let row = &breakdown.step_rows[i];
                (
                    page.table_line(
                        &row.display_name,
                        None,
                        Some((&row.cost_text, &row.tokens_text, &row.elapsed_text)),
                    ),
                    row.tone,
                )
            },
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn render_table_rows(
        &mut self,
        n: usize,
        selected: usize,
        header_line: &str,
        details: Vec<Row>,
        extras: Vec<Row>,
        nav: &mut Navigation,
        format_row: impl Fn(&Self, usize) -> (String, SemanticTone),
    ) {
        let header = selected < n && self.height >= 4;
        if header {
            self.push(format!("  {header_line}"), self.muted());
        }
        let space = self.height.saturating_sub(usize::from(header)).max(1);
        let detail_rows = details.len().min(space.saturating_sub(1));
        nav.page = (space - detail_rows).max(1);
        nav.max_detail = details.len().saturating_sub(detail_rows);
        if space == 1 && !details.is_empty() && nav.detail > 0 {
            self.lines
                .push(details[nav.detail.min(details.len()) - 1].clone());
            return;
        }
        let start = window_start(selected, nav.page, nav.rows);
        for i in start..(start + nav.page).min(nav.rows) {
            let active = i == selected;
            self.hit(0, self.width, MainContentHitKind::ChartRow(i));
            if i < n {
                let (line, tone) = format_row(self, i);
                self.push(
                    format!("{} {line}", if active { ">" } else { " " }),
                    if active {
                        self.palette.selection_style()
                    } else {
                        self.tone_style(tone)
                    },
                );
            } else {
                let mut line = extras[i - n].clone();
                if active {
                    line = line.style(self.palette.selection_style());
                }
                self.lines.push(line);
            }
            if i + 1 == n {
                self.lines.extend(
                    details
                        .iter()
                        .skip(nav.detail.min(nav.max_detail))
                        .take(detail_rows)
                        .cloned(),
                );
            }
        }
        if start + nav.page < n {
            self.lines.extend(
                details
                    .into_iter()
                    .skip(nav.detail.min(nav.max_detail))
                    .take(detail_rows),
            );
        }
    }

    fn breakdown_tail(&self, breakdown: &ChartsBreakdownModel) -> Vec<Row> {
        let mut lines = Vec::new();
        let mut add = |text: String, style| {
            lines.extend(soft_wrap_line(
                &Line::styled(text, style),
                self.width as u16,
            ));
        };
        let histogram = &breakdown.histogram;
        add(
            histogram.title.clone(),
            self.tone_style(histogram.title_tone),
        );
        for bucket in &histogram.buckets {
            let width = self.width.saturating_sub(46).min(36);
            let filled = (bucket.count * width).div_ceil(histogram.max_count.max(1));
            let bar = if self.ascii { "#" } else { "█" }.repeat(filled);
            add(
                format!(
                    "{:<17} {bar:<width$} {:>3} tasks  {:>10}",
                    bucket.range_label, bucket.count, bucket.cost_text
                ),
                self.tone_style(bucket.tone),
            );
        }
        add(breakdown.token_mix_heading.into(), self.accent());
        add(breakdown.token_mix.summary.clone(), Style::default());
        if let Some(charges) = &breakdown.copilot_charges {
            add(charges.clone(), Style::default());
        }
        add(
            breakdown.token_mix.unpriced_label.clone(),
            self.tone_style(breakdown.token_mix.unpriced_tone),
        );
        if let Some(allowances) = &breakdown.codex_allowances {
            add(allowances.heading.into(), self.accent());
            add(
                allowances.summary_line.clone(),
                self.tone_style(allowances.tone),
            );
        }
        lines
    }

    fn code(&mut self, code: &ChartsCodeModel, nav: &mut Navigation) {
        for section in &code.sections {
            self.wrap(section.title, self.tone_style(section.title_tone));
            for row in &section.rows {
                self.wrap(row.display_line.clone(), self.tone_style(row.tone));
            }
        }
        nav.rows = self.lines.len();
        nav.page = self.height;
        let index = code.selected_row.min(nav.rows.saturating_sub(1));
        for (i, line) in self.lines.iter_mut().enumerate() {
            if i == index {
                *line = line.clone().style(self.palette.selection_style());
            }
            self.hits.push((
                Rect::new(0, i as u16, self.width as u16, 1),
                MainContentHitKind::ChartRow(i),
            ));
        }
    }
}

fn column(text: &str, width: usize) -> String {
    let s = truncate_display_width_ascii(text, width);
    format!("{s}{}", " ".repeat(width.saturating_sub(display_width(&s))))
}

impl TuiApp {
    pub(in crate::tui) fn render_charts(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        _pane_focused: bool,
    ) {
        if area.is_empty() {
            return;
        }
        let ascii = self.icon_mode == IconMode::Ascii;
        let codex_allowances = (self.limit_relevance.codex
            && self.charts.nav.view == ChartView::Breakdown)
            .then(|| {
                self.chart_limit_allowances(OffsetDateTime::now_utc())
                    .unwrap_or_default()
            });
        let task_title = |task_id: Uuid| {
            self.recent_task(task_id)
                .map(|run| self.projected_task_display_name(run))
        };
        let input = ChartsPresentationInput {
            ascii,
            task_title: &task_title,
            codex_allowances,
        };
        let model = build_charts_page_model(&self.charts, &input);
        let mut nav = self.charts.nav.clone();
        nav.max_detail = 0;
        let mut page = Page {
            width: area.width.into(),
            height: area.height.into(),
            ascii,
            palette: self.palette,
            lines: Vec::new(),
            hits: Vec::new(),
        };
        if page.height >= 4 {
            page.header(&model);
        }
        if let Some(error) = &model.error {
            page.push(error.display_text.clone(), page.tone_style(error.tone));
        }
        let mut overflow = Vec::new();
        let has_data = model.has_tasks || model.empty_state.is_some();
        if has_data {
            let fixed = page.lines.len();
            if model.drilled
                && let Some(label) = &model.drilled_period_label
            {
                page.push(label.clone(), page.accent());
                if page.height >= 10 && page.width >= 24 && !model.kpi_cards.is_empty() {
                    page.summary(&model.kpi_cards);
                }
            } else if !model.kpi_cards.is_empty() {
                page.summary(&model.kpi_cards);
            }
            if let Some(empty) = &model.empty_state {
                page.wrap(empty.message, page.tone_style(empty.tone));
            }
            // Reserve three body rows for the two plots and their shared axis.
            // Short panes scroll the summary or empty message with the content.
            if !model.drilled
                && page.lines.len() + 3 > page.height
                && (model.has_tasks
                    || matches!(model.active_view, ChartView::Breakdown | ChartView::Code))
            {
                overflow = page.lines.split_off(fixed);
                if model.has_tasks {
                    overflow.insert(0, Line::styled("Range totals", page.accent()));
                }
            }
        } else if model.loading {
            page.push("Loading charts...", page.muted());
        }
        let header = std::mem::take(&mut page.lines);
        let header_hits = std::mem::take(&mut page.hits);
        let footer = page.height > header.len() + 3;
        page.height = page
            .height
            .saturating_sub(header.len() + usize::from(footer))
            .max(1);
        match &model.body {
            ChartsPageBody::Trends(trends) => {
                page.trends(trends, &mut nav);
                page.lines.extend(overflow);
            }
            ChartsPageBody::Breakdown(breakdown) => {
                page.breakdown_table(breakdown, &mut nav, overflow);
            }
            ChartsPageBody::Tasks(tasks) => {
                page.tasks_table(tasks, &mut nav, overflow);
            }
            ChartsPageBody::Code(code) => {
                page.lines = overflow;
                page.code(code, &mut nav);
            }
            ChartsPageBody::Loading | ChartsPageBody::Empty => {}
        }
        let offset = match nav.view {
            ChartView::Trends => {
                nav.max_detail = page.lines.len().saturating_sub(page.height);
                nav.detail.min(nav.max_detail)
            }
            ChartView::Code => window_start(nav.row, page.height, page.lines.len()),
            ChartView::Breakdown | ChartView::Tasks => 0,
        };
        let y = area
            .y
            .saturating_add(header.len() as u16)
            .min(area.bottom());
        for (mut rect, kind) in header_hits
            .into_iter()
            .chain(page.hits.into_iter().filter_map(|(mut rect, k)| {
                let line = (rect.y as usize).checked_sub(offset)?;
                if line >= page.height {
                    return None;
                }
                rect.y = (header.len() + line) as u16;
                Some((rect, k))
            }))
        {
            if rect.y >= area.height {
                continue;
            }
            rect.x += area.x;
            rect.y += area.y;
            self.layout.main_content_hits.push(MainContentHit {
                pane_id,
                tab_id,
                scope: TaskDetailHitScope::Dashboard,
                area: rect,
                kind,
            });
        }
        frame.render_widget(Paragraph::new(header), area);
        frame.render_widget(
            Paragraph::new(page.lines).scroll((offset as u16, 0)),
            Rect::new(area.x, y, area.width, area.bottom() - y),
        );
        if footer {
            let hint = charts_footer_hint(nav.view, nav.drilled, nav.max_detail > 0);
            frame.render_widget(
                Line::styled(hint, self.palette.muted_style()),
                Rect::new(area.x, area.bottom() - 1, area.width, 1),
            );
        }
        self.charts.nav = nav;
    }

    pub(in crate::tui) fn render_charts_picker(&mut self, frame: &mut Frame<'_>, area: Rect) {
        let Some(model) = self.charts.picker.as_ref().map(build_charts_picker_model) else {
            return;
        };
        let popup = centered_rect(
            area.width.min(if model.range { 32 } else { 78 }),
            area.height
                .min((model.entries.len().clamp(1, 15) + 5) as u16),
            area,
        );
        clear_surface(frame, popup, self.palette);
        let title = if model.range {
            "Time range"
        } else if popup.width >= 48 {
            "Filters   Tab group   Space toggle"
        } else {
            "Filters"
        };
        let block = panel_block(title, self.palette);
        let inner = block.inner(popup);
        frame.render_widget(block, popup);
        if inner.is_empty() {
            return;
        }
        let compact = inner.width < 42;
        let mini = inner.width < 24;
        let mut controls = |y, items: Vec<(String, ChartPickerAction, bool)>| {
            let mut x = inner.x;
            for (text, action, active) in items {
                let width = (display_width(&text) as u16).min(inner.right().saturating_sub(x));
                let area = Rect::new(x, y, width, 1);
                frame.render_widget(
                    Line::styled(
                        text,
                        if active {
                            self.palette.selection_style()
                        } else {
                            Style::default().fg(self.palette.accent)
                        },
                    ),
                    area,
                );
                self.layout.popover_hits.push(PopoverHit {
                    area,
                    kind: PopoverHitKind::ChartPickerAction(action),
                });
                x += width + 1;
            }
        };
        let groups = !model.range && inner.height >= 3;
        if groups {
            controls(
                inner.y,
                model
                    .groups
                    .iter()
                    .map(|group| {
                        let name = if mini {
                            &group.title[..1]
                        } else if compact {
                            &group.title[..3]
                        } else {
                            group.title
                        };
                        (
                            format!("[{name}]"),
                            ChartPickerAction::Group(group.kind),
                            group.selected,
                        )
                    })
                    .collect(),
            );
        }
        let actions = inner.height >= 2;
        if actions {
            let mut buttons = Vec::new();
            if !model.range {
                buttons.push((
                    (if mini { "All" } else { "A All" }).into(),
                    ChartPickerAction::All,
                    model.all_selected,
                ));
                buttons.push((
                    (if mini { "Reset" } else { "R Reset" }).into(),
                    ChartPickerAction::Reset,
                    false,
                ));
            }
            buttons.push((
                (if mini {
                    "OK"
                } else if compact {
                    "Enter"
                } else {
                    "Enter apply"
                })
                .into(),
                ChartPickerAction::Apply,
                false,
            ));
            buttons.push((
                (if compact { "Esc" } else { "Esc discard" }).into(),
                ChartPickerAction::Cancel,
                false,
            ));
            controls(inner.bottom() - 1, buttons);
        }
        let rows = Rect::new(
            inner.x,
            inner.y + u16::from(groups),
            inner.width,
            inner.height - u16::from(groups) - u16::from(actions),
        );
        let page = usize::from(rows.height);
        if let Some(picker) = self.charts.picker.as_mut() {
            picker.page = page;
        }
        let start = window_start(model.selected, page, model.entries.len());
        if model.entries.is_empty() {
            frame.render_widget(Line::styled("No values", self.palette.muted_style()), rows);
        }
        for (offset, entry) in model.entries.iter().skip(start).take(page).enumerate() {
            let label = truncate_display_width_ascii(
                &entry.label,
                usize::from(rows.width.saturating_sub(6)),
            );
            let line = format!(
                "{} [{}] {}",
                if entry.selected { ">" } else { " " },
                if entry.checked { "x" } else { " " },
                label
            );
            let area = Rect::new(rows.x, rows.y + offset as u16, rows.width, 1);
            frame.render_widget(
                Line::styled(
                    line,
                    if entry.selected {
                        self.palette.selection_style()
                    } else {
                        Style::default()
                    },
                ),
                area,
            );
            self.layout.popover_hits.push(PopoverHit {
                area,
                kind: PopoverHitKind::ChartsPickerEntry(entry.index),
            });
        }
    }
}
