use super::*;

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
    fn push(&mut self, text: impl Into<String>, style: Style) {
        self.lines.push(Line::styled(text.into(), style))
    }
    fn wrap(&mut self, text: impl Into<String>, style: Style) {
        self.lines.extend(soft_wrap_line(
            &Line::styled(text.into(), style),
            self.width as u16,
        ))
    }
    fn hit(&mut self, x: usize, width: usize, kind: MainContentHitKind) {
        let w = width.min(self.width.saturating_sub(x));
        if w > 0 {
            self.hits.push((
                Rect::new(x as u16, self.lines.len() as u16, w as u16, 1),
                kind,
            ))
        }
    }
    fn controls(&mut self, items: Vec<(String, MainContentHitKind, bool)>) {
        let mut spans = Vec::new();
        let mut x = 0;
        for (label, kind, active) in items {
            let width = display_width(&label);
            self.hit(x, width, kind);
            spans.push(Span::styled(
                label,
                if active {
                    self.palette.selection_style()
                } else {
                    self.accent()
                },
            ));
            spans.push(Span::raw(" "));
            x += width + 1;
        }
        self.lines.push(Line::from(spans))
    }
    fn header(&mut self, state: &ChartsState) {
        let names = if self.width >= 43 {
            ["Trends", "Breakdown", "Tasks", "Code"]
        } else if self.width >= 29 {
            ["Trend", "Mix", "List", "LOC"]
        } else {
            ["Tr", "Br", "Ta", "Co"]
        };
        self.controls(
            ChartView::ALL
                .into_iter()
                .enumerate()
                .map(|(i, view)| {
                    let selected = state.nav.view == view;
                    let name = if self.width < 21 {
                        if selected && self.width >= 14 {
                            format!("{} {}", i + 1, names[i])
                        } else {
                            format!("{}", i + 1)
                        }
                    } else {
                        format!("{} {}", i + 1, names[i])
                    };
                    (
                        if selected { format!("[{name}]") } else { name },
                        MainContentHitKind::ChartView(view),
                        selected,
                    )
                })
                .collect(),
        );
        let filters = &state.filters;
        let mut items = vec![
            (
                format!("[T {}]", filters.time.label()),
                MainContentHitKind::ChartsFilter(ChartsFilterKind::Time),
                false,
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
            ),
        ];
        let mut active = Vec::new();
        for group in ChartsSetFilterKind::ALL {
            let set = group.selection(filters);
            if set.is_empty() {
                continue;
            }
            let label = if group == ChartsSetFilterKind::Model {
                state.model_summary.clone()
            } else {
                selection_summary(set)
            };
            active.push((
                format!("{} {label}", group.title()),
                MainContentHitKind::ChartsFilter(group.filter_kind()),
                false,
            ));
        }
        let used: usize = items
            .iter()
            .chain(&active)
            .map(|i| display_width(&i.0) + 1)
            .sum();
        if used > self.width && !active.is_empty() {
            items[1].0 = format!("[F {} active]", active.len());
            if self.height >= 12 {
                self.controls(items);
                let width = self.width / active.len();
                for item in &mut active {
                    item.0 = truncate_display_width_ascii(&item.0, width.saturating_sub(1))
                }
                self.controls(active);
                return;
            }
        } else {
            items.extend(active)
        }
        self.controls(items);
    }

    fn summary(&mut self, m: &ChartsTotals, count: usize) {
        let cost = m.cost(self.ascii);
        let tokens = format_tokens(display_token_total(m.usage));
        let time = format_duration_ms(m.elapsed_ms);
        let fields = [
            ("Cost", cost),
            ("Tokens", tokens),
            ("Tasks", count.to_string()),
            ("Step time", time),
        ];
        let mut spans = Vec::new();
        for (label, value) in &fields {
            spans.push(Span::styled(format!("{label} "), self.muted()));
            spans.push(Span::styled(
                value.clone(),
                self.accent().add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::raw("   "));
        }
        let line = Line::from(spans);
        if line.width() <= self.width + 3 {
            self.lines.push(line)
        } else {
            let fields = fields.map(|(label, value)| format!("{label} {value}"));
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

    fn trends(&mut self, data: &ChartsAggregation, nav: &mut Navigation, range: ChartsTimeFilter) {
        let selected = nav.period_index(data);
        let Some(period) = data.periods.get(selected) else {
            return;
        };
        let m = &period.metrics;
        let mut readout = format!(
            "{}   {}   {} tokens   {} {}   {}",
            period_label(period, range, selected + 1 == data.periods.len()),
            m.cost(self.ascii),
            display_token_total(m.usage),
            period.tasks.len(),
            if period.tasks.len() == 1 {
                "task"
            } else {
                "tasks"
            },
            exact_duration(m.elapsed_ms)
        );
        let unknown = display_token_total(m.unknown_price_usage);
        if unknown > 0 {
            readout.push_str(&format!("   {unknown} unpriced tokens"))
        }
        let details = soft_wrap_line(&Line::styled(readout, self.accent()), self.width as u16);
        let cost_max = data
            .periods
            .iter()
            .map(|p| p.metrics.known_cost_usd)
            .fold(0., f64::max);
        let token_max = data
            .periods
            .iter()
            .map(|p| display_token_total(p.metrics.usage))
            .max()
            .unwrap_or_default();
        let scales = [format_usd_estimate(cost_max), format_tokens(token_max)];
        let label_width = if self.width < 34 { 2 } else { 7 };
        let axis = (label_width + scales[0].len().max(scales[1].len()) + 2)
            .min(self.width.saturating_sub(4));
        let room = self.width.saturating_sub(axis);
        let slot = (room / data.periods.len()).clamp(3, 10);
        let visible = (room / slot).max(1).min(data.periods.len());
        nav.page = visible;
        let from = window(selected, visible, data.periods.len());
        let slice = &data.periods[from..from + visible];
        if self.height >= details.len() + 10 {
            self.lines.push(Line::default())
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
                    scale.as_str()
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
                for (i, p) in slice.iter().enumerate() {
                    let value = if cost {
                        p.metrics.known_cost_usd
                    } else {
                        display_token_total(p.metrics.usage) as f64
                    };
                    let max = if cost { cost_max } else { token_max as f64 };
                    let amount = if max > 0. {
                        value / max * height as f64 - level as f64
                    } else {
                        0.
                    };
                    let bar = if amount > 0. {
                        if self.ascii {
                            "#"
                        } else {
                            ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"]
                                [((amount * 8.).ceil() as usize).clamp(1, 8) - 1]
                        }
                    } else if level == 0 && cost && p.metrics.unknown_cost() {
                        "?"
                    } else if level == 0 {
                        "."
                    } else {
                        " "
                    };
                    let bar = bar.repeat((slot / 2).max(1));
                    let style = if i + from == selected {
                        self.palette.selection_style()
                    } else if amount > 0. {
                        self.accent()
                    } else {
                        self.muted()
                    };
                    spans.push(Span::styled(format!("{bar:^slot$}"), style));
                    self.hit(
                        axis + i * slot,
                        slot,
                        MainContentHitKind::ChartRow(from + i),
                    );
                }
                self.lines.push(Line::from(spans));
            }
            if cost && self.height > details.len() + 3 {
                self.lines.push(Line::default())
            }
        }
        let mut dates = vec![Span::styled(
            format!("{:>axis$}", if from > 0 { "<" } else { "" }),
            self.muted(),
        )];
        for (i, p) in slice.iter().enumerate() {
            let date = p.start;
            let number = match range {
                ChartsTimeFilter::Last24h => date.hour(),
                ChartsTimeFilter::All => u8::from(date.month()),
                _ => date.day(),
            };
            let marker = if from + i == selected {
                ">"
            } else if p.partial {
                "*"
            } else {
                " "
            };
            let tick = format!("{marker}{number:02}");
            dates.push(Span::styled(
                format!("{tick:^slot$}"),
                if from + i == selected {
                    self.palette.selection_style()
                } else {
                    self.muted()
                },
            ));
            self.hit(
                axis + i * slot,
                slot,
                MainContentHitKind::ChartRow(from + i),
            );
        }
        if from + visible < data.periods.len() && axis + visible * slot < self.width {
            dates.push(Span::styled(">", self.muted()));
        }
        self.lines.push(Line::from(dates));
        self.lines.extend(details);
    }
}

fn exact_duration(ms: u64) -> String {
    let mut text = format_duration_ms(ms);
    if ms >= 3_600_000 {
        text.push_str(&format!("{:02}s", ms / 1000 % 60))
    }
    if !ms.is_multiple_of(1000) {
        text.pop();
        text.push_str(&format!(".{:03}s", ms % 1000));
    }
    text
}

fn period_label(period: &Period, range: ChartsTimeFilter, newest: bool) -> String {
    let at = period.start;
    let label = match range {
        ChartsTimeFilter::Last24h => format!(
            "{} {:02}:00 {:+03}:{:02}",
            at.date(),
            at.hour(),
            at.offset().whole_hours(),
            at.offset().minutes_past_hour().abs()
        ),
        ChartsTimeFilter::Last90d => format!("Week from {}", at.date()),
        ChartsTimeFilter::All => format!("{} {}", at.month(), at.year()),
        _ => at.date().to_string(),
    };
    format!(
        "{label}{}",
        if newest {
            " so far"
        } else if period.partial {
            " (partial)"
        } else {
            ""
        }
    )
}

fn window(selected: usize, page: usize, len: usize) -> usize {
    selected
        .saturating_sub(page / 2)
        .min(len.saturating_sub(page))
}

impl ChartsTotals {
    fn unknown_cost(&self) -> bool {
        !self.priced && self.cost_partial
    }

    pub(super) fn cost(&self, ascii: bool) -> String {
        if self.unknown_cost() {
            return "?".into();
        }
        let cost = format_chart_cost_flags(
            self.known_cost_usd,
            self.text_estimated,
            self.cost_incomplete,
            self.cost_partial,
        );
        if ascii {
            cost.replace('≈', "~")
        } else {
            cost
        }
    }
}

pub(super) fn token_mix(m: &ChartsTotals) -> String {
    let u = m.usage;
    format!(
        "Uncached input {}   Cached input {}   Cache writes {}   Output {}",
        uncached_read_tokens(u),
        u.tokens_cached,
        u.tokens_cache_written,
        u.tokens_written
    )
}

fn column(text: &str, width: usize) -> String {
    let s = truncate_display_width_ascii(text, width);
    format!("{s}{}", " ".repeat(width.saturating_sub(display_width(&s))))
}

impl Page {
    fn table_line(
        &self,
        title: &str,
        task: Option<(&str, &str)>,
        metrics: Option<&ChartsTotals>,
    ) -> String {
        let (cost, tokens, elapsed) = if let Some(m) = metrics {
            (
                m.cost(self.ascii),
                format_tokens(display_token_total(m.usage)),
                format_duration_ms(m.elapsed_ms),
            )
        } else {
            ("Cost".into(), "Tokens".into(), "Time".into())
        };
        let mut tail = format!(" {cost:>10}");
        if self.width >= 31 {
            tail.push_str(&format!(" {tokens:>8}"))
        }
        if self.width >= 42 {
            tail.push_str(&format!(" {elapsed:>8}"))
        }
        if let Some((workflow, status)) = task {
            if self.width >= 61 {
                tail = format!(" {}{tail}", column(status, 11))
            }
            if self.width >= 80 {
                tail = format!(" {}{tail}", column(workflow, 15))
            }
        }
        format!(
            "{}{tail}",
            column(title, self.width.saturating_sub(display_width(&tail) + 2))
        )
    }

    fn table(
        &mut self,
        app: &TuiApp,
        data: &ChartsAggregation,
        nav: &mut Navigation,
        mut overflow: Vec<Row>,
    ) {
        let tasks = nav.view == ChartView::Tasks;
        let rows = nav.tasks(data);
        let n = if tasks {
            rows.len()
        } else {
            data.step_cost_time.len()
        };
        let mut extras = Vec::new();
        if !tasks {
            if n == 0 {
                extras.append(&mut overflow);
            }
            extras.extend(self.breakdown_tail(app, data));
        }
        nav.rows = n + extras.len();
        let selected = nav.selected(data).min(nav.rows.saturating_sub(1));
        let task_title = |task: &ChartsTaskRow| {
            app.recent_task(task.task_id)
                .map(|run| app.projected_task_display_name(run))
                .unwrap_or_else(|| short_task_id(task.task_id))
        };
        if n == 0 && tasks {
            self.wrap(
                "No tasks in this period. Esc returns to Trends.",
                self.muted(),
            );
            return;
        }
        let mut details = Vec::new();
        if selected < n {
            let (m, info) = if tasks {
                let row = &rows[selected];
                (
                    &row.metrics,
                    format!(
                        "{}   {}   {}   {}   {}   Whole-task LOC {}",
                        task_title(row),
                        row.workflow_id,
                        task_status_id(row.status),
                        short_task_id(row.task_id),
                        format_date(row.created_at),
                        row.loc
                            .map(format_loc_stats)
                            .unwrap_or_else(|| "n/a".into())
                    ),
                )
            } else {
                let step = &data.step_cost_time[selected];
                (
                    &step.metrics,
                    format!(
                        "{}   {}",
                        step_display_name(&step.step_id),
                        token_mix(&step.metrics)
                    ),
                )
            };
            let text = format!(
                "{info}   {}   {} tokens   {} unpriced   {}",
                m.cost(self.ascii),
                display_token_total(m.usage),
                display_token_total(m.unknown_price_usage),
                exact_duration(m.elapsed_ms)
            );
            details = soft_wrap_line(&Line::styled(text, self.accent()), self.width as u16);
            details.extend(overflow);
        }
        let header = selected < n && self.height >= 4;
        if header {
            let title = if tasks { "Task" } else { "Step" };
            self.push(
                format!(
                    "  {}",
                    self.table_line(title, tasks.then_some(("Workflow", "Status")), None)
                ),
                self.muted(),
            );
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
        let start = window(selected, nav.page, nav.rows);
        for i in start..(start + nav.page).min(nav.rows) {
            let active = i == selected;
            self.hit(0, self.width, MainContentHitKind::ChartRow(i));
            if i < n {
                let line = if tasks {
                    let t = &rows[i];
                    self.table_line(
                        &task_title(t),
                        Some((&t.workflow_id, task_status_id(t.status))),
                        Some(&t.metrics),
                    )
                } else {
                    let s = &data.step_cost_time[i];
                    self.table_line(step_display_name(&s.step_id), None, Some(&s.metrics))
                };
                self.push(
                    format!("{} {line}", if active { ">" } else { " " }),
                    if active {
                        self.palette.selection_style()
                    } else {
                        Style::default()
                    },
                );
            } else {
                let mut line = extras[i - n].clone();
                if active {
                    line = line.style(self.palette.selection_style())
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

    fn breakdown_tail(&self, app: &TuiApp, data: &ChartsAggregation) -> Vec<Row> {
        let mut lines = Vec::new();
        let mut add = |text: String, style| {
            lines.extend(soft_wrap_line(
                &Line::styled(text, style),
                self.width as u16,
            ))
        };
        let histogram = &data.cost_histogram;
        add(
            format!(
                "Task Cost Histogram   No known cost: {}",
                histogram.no_known_cost_count
            ),
            self.accent(),
        );
        for bucket in &histogram.buckets {
            let width = self.width.saturating_sub(46).min(36);
            let filled = (bucket.count * width).div_ceil(histogram.max_count.max(1));
            let bar = if self.ascii { "#" } else { "█" }.repeat(filled);
            let price = format_chart_cost_flags(
                bucket.total_cost_usd,
                bucket.text_estimated,
                bucket.cost_incomplete,
                bucket.partial,
            );
            let price = if self.ascii {
                price.replace('≈', "~")
            } else {
                price
            };
            add(
                format!(
                    "{:<17} {bar:<width$} {:>3} tasks  {price:>10}",
                    format_cost_bucket_range(bucket),
                    bucket.count
                ),
                Style::default(),
            );
        }
        add("All matching steps".into(), self.accent());
        add(token_mix(&data.totals), Style::default());
        if let Some(charges) = data.totals.copilot.text() {
            add(format!("Copilot · {charges}"), Style::default());
        }
        add(
            format!(
                "Unpriced tokens {}",
                display_token_total(data.totals.unknown_price_usage)
            ),
            self.muted(),
        );
        if app.limit_relevance.codex {
            add(
                "Account-wide allowance estimates (unfiltered)".into(),
                self.accent(),
            );
            let [five, week] = app
                .chart_limit_allowances(OffsetDateTime::now_utc())
                .unwrap_or_default()
                .map(|v| {
                    v.map(format_tilde_usd)
                        .unwrap_or_else(|| "collecting data".into())
                });
            add(
                format!("Limits  Codex 5h {five} wk {week}"),
                Style::default(),
            );
        }
        lines
    }

    fn code(&mut self, data: &ChartsAggregation, source: SourceLocStatus, nav: &mut Navigation) {
        let loc = data.totals.loc;
        let missing = data.tasks.iter().filter(|t| t.loc.is_none()).count();
        let unavailable = missing == data.tasks.len();
        self.wrap("Whole-task changes", self.accent());
        for (name, value) in [
            ("Added", loc.added),
            ("Modified", loc.modified),
            ("Deleted", loc.deleted),
            ("Changed", loc.total()),
        ] {
            let count = if unavailable {
                "n/a".into()
            } else {
                format!("{value}{}", if missing > 0 { "+" } else { "" })
            };
            self.wrap(format!("{name:<12} {count:>10}"), Style::default());
        }
        self.wrap(
            format!("Missing line counts   {missing} tasks"),
            self.muted(),
        );
        let mut rate = data.attributed.clone();
        rate.known_cost_usd = data.totals.cost_per_1k_loc_usd;
        self.wrap("Filtered costs", self.accent());
        self.wrap(
            format!(
                "Per 1K changed lines   {}",
                if loc.total() > 0 {
                    rate.cost(self.ascii)
                } else {
                    "n/a".into()
                }
            ),
            Style::default(),
        );
        self.wrap(
            format!(
                "Unattributed cost      {}",
                data.unattributed.cost(self.ascii)
            ),
            Style::default(),
        );
        self.wrap("Project-wide denominator", self.accent());
        self.wrap(
            format!("Project source lines   {}", format_source_loc(source)),
            Style::default(),
        );
        self.wrap(
            format!(
                "Defect density   {}",
                format_defect_density(data.defect_count, source)
            ),
            Style::default(),
        );
        self.wrap(
            format!(
                "Code churn       {}",
                if unavailable {
                    "n/a".into()
                } else {
                    format_code_churn_rate(loc, source)
                }
            ),
            Style::default(),
        );
        nav.rows = self.lines.len();
        nav.page = self.height;
        let index = nav.row.min(nav.rows.saturating_sub(1));
        for (i, line) in self.lines.iter_mut().enumerate() {
            if i == index {
                *line = line.clone().style(self.palette.selection_style())
            }
            self.hits.push((
                Rect::new(0, i as u16, self.width as u16, 1),
                MainContentHitKind::ChartRow(i),
            ));
        }
    }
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
        let mut nav = self.charts.nav.clone();
        nav.max_detail = 0;
        let mut page = Page {
            width: area.width.into(),
            height: area.height.into(),
            ascii: self.icon_mode == IconMode::Ascii,
            palette: self.palette,
            lines: Vec::new(),
            hits: Vec::new(),
        };
        if page.height >= 4 {
            page.header(&self.charts)
        }
        if let Some(error) = &self.charts.error {
            page.push(format!("Refresh failed. R retry   {error}"), page.accent());
        }
        let data = self.charts.cached_aggregation();
        let mut overflow = Vec::new();
        if let Some(data) = data {
            let fixed = page.lines.len();
            if nav.drilled
                && let Some(p) = data.periods.get(nav.period_index(data))
            {
                page.push(
                    period_label(
                        p,
                        self.charts.filters.time,
                        nav.period_index(data) + 1 == data.periods.len(),
                    ),
                    page.accent(),
                );
                if page.height >= 10 && page.width >= 24 {
                    page.summary(&p.metrics, p.tasks.len())
                }
            } else if !data.tasks.is_empty() {
                page.summary(&data.totals, data.tasks.len())
            }
            if data.tasks.is_empty() {
                page.wrap(
                    if data.history {
                        "No matching activity. T change range or F reset filters."
                    } else {
                        "No workflow history. Run a workflow to see usage."
                    },
                    page.muted(),
                );
            }
            // Reserve three body rows for the two plots and their shared axis.
            // Short panes scroll the summary or empty message with the content.
            if !nav.drilled
                && page.lines.len() + 3 > page.height
                && (!data.tasks.is_empty()
                    || matches!(nav.view, ChartView::Breakdown | ChartView::Code))
            {
                overflow = page.lines.split_off(fixed);
                if !data.tasks.is_empty() {
                    overflow.insert(0, Line::styled("Range totals", page.accent()));
                }
            }
        } else if self.charts.error.is_none() {
            page.push("Loading charts...", page.muted())
        }
        let header = std::mem::take(&mut page.lines);
        let header_hits = std::mem::take(&mut page.hits);
        let footer = page.height > header.len() + 3;
        page.height = page
            .height
            .saturating_sub(header.len() + usize::from(footer))
            .max(1);
        if let Some(data) = data {
            match nav.view {
                ChartView::Trends if !data.tasks.is_empty() => {
                    page.trends(data, &mut nav, self.charts.filters.time);
                    page.lines.extend(overflow);
                }
                ChartView::Breakdown => page.table(self, data, &mut nav, overflow),
                ChartView::Tasks if !data.tasks.is_empty() => {
                    page.table(self, data, &mut nav, overflow)
                }
                ChartView::Code => {
                    page.lines = overflow;
                    page.code(data, self.charts.source_loc_status(), &mut nav);
                }
                _ => {}
            }
        }
        let offset = match nav.view {
            ChartView::Trends => {
                nav.max_detail = page.lines.len().saturating_sub(page.height);
                nav.detail.min(nav.max_detail)
            }
            ChartView::Code => window(nav.row, page.height, page.lines.len()),
            _ => 0,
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
            let hint = match nav.view {
                ChartView::Trends if nav.max_detail > 0 => {
                    "L/R inspect  Up/Down scroll  Enter tasks"
                }
                ChartView::Trends => "Left/Right inspect   Enter view tasks   Home/End   * partial",
                ChartView::Tasks if nav.drilled => "Enter output   Esc trends   Up/Down select",
                ChartView::Tasks => "Enter output   Up/Down select   PgUp/PgDn",
                ChartView::Breakdown => "Up/Down inspect   End allowances   Home steps",
                ChartView::Code => "Up/Down scroll   Home/End",
            };
            let hint = if nav.max_detail > 0 && nav.view != ChartView::Trends {
                format!("L/R details   {hint}")
            } else {
                hint.into()
            };
            frame.render_widget(
                Line::styled(hint, self.palette.muted_style()),
                Rect::new(area.x, area.bottom() - 1, area.width, 1),
            );
        }
        self.charts.nav = nav;
    }

    pub(in crate::tui) fn render_charts_picker(&mut self, frame: &mut Frame<'_>, area: Rect) {
        let Some(p) = self.charts.picker.as_mut() else {
            return;
        };
        let options = p.filter.options(&p.options);
        let set = p.filter.selection(&p.draft);
        let labels = if p.range {
            [
                "24h   Hourly",
                "7d    Daily",
                "30d   Daily",
                "90d   Weekly",
                "All time   Monthly",
            ]
            .map(String::from)
            .to_vec()
        } else if p.filter == ChartsSetFilterKind::Model {
            model_labels(options.iter().chain(set).map(String::as_str))
                .into_iter()
                .take(options.len())
                .collect()
        } else {
            options.to_vec()
        };
        let popup = centered_rect(
            area.width.min(if p.range { 32 } else { 78 }),
            area.height.min((labels.len().clamp(1, 15) + 5) as u16),
            area,
        );
        clear_surface(frame, popup, self.palette);
        let title = if p.range {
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
        let groups = !p.range && inner.height >= 3;
        if groups {
            controls(
                inner.y,
                ChartsSetFilterKind::ALL
                    .into_iter()
                    .map(|f| {
                        let name = if mini {
                            &f.title()[..1]
                        } else if compact {
                            &f.title()[..3]
                        } else {
                            f.title()
                        };
                        (
                            format!("[{name}]"),
                            ChartPickerAction::Group(f),
                            f == p.filter,
                        )
                    })
                    .collect(),
            );
        }
        let actions = inner.height >= 2;
        if actions {
            let mut buttons = Vec::new();
            if !p.range {
                buttons.push((
                    (if mini { "All" } else { "A All" }).into(),
                    ChartPickerAction::All,
                    set.is_empty(),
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
        p.page = rows.height.into();
        let start = window(p.selected, p.page, labels.len());
        if labels.is_empty() {
            frame.render_widget(Line::styled("No values", self.palette.muted_style()), rows)
        }
        for (i, label) in labels.iter().enumerate().skip(start).take(p.page) {
            let checked = if p.range {
                p.selected == i
            } else {
                set.contains(&options[i])
            };
            let active = i == p.selected;
            let label =
                truncate_display_width_ascii(label, usize::from(rows.width.saturating_sub(6)));
            let line = format!(
                "{} [{}] {}",
                if active { ">" } else { " " },
                if checked { "x" } else { " " },
                label
            );
            let area = Rect::new(rows.x, rows.y + (i - start) as u16, rows.width, 1);
            frame.render_widget(
                Line::styled(
                    line,
                    if active {
                        self.palette.selection_style()
                    } else {
                        Style::default()
                    },
                ),
                area,
            );
            self.layout.popover_hits.push(PopoverHit {
                area,
                kind: PopoverHitKind::ChartsPickerEntry(i),
            });
        }
    }
}
