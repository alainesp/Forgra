use super::*;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui) enum ChartView {
    #[default]
    Trends,
    Breakdown,
    Tasks,
    Code,
}

impl ChartView {
    pub(super) const ALL: [Self; 4] = [Self::Trends, Self::Breakdown, Self::Tasks, Self::Code];
}

#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct Navigation {
    pub(in crate::tui) view: ChartView,
    pub(super) period: Option<OffsetDateTime>,
    pub(super) drilled: bool,
    pub(super) row: usize,
    pub(super) page: usize,
    pub(super) rows: usize,
    pub(super) detail: usize,
    pub(super) max_detail: usize,
    task: Option<Uuid>,
    step: Option<String>,
}

impl Navigation {
    pub(super) fn period_index(&self, data: &ChartsAggregation) -> usize {
        self.period
            .map_or(data.periods.len().saturating_sub(1), |start| {
                data.periods
                    .partition_point(|p| p.start <= start)
                    .saturating_sub(1)
            })
    }
    pub(super) fn tasks<'a>(&self, data: &'a ChartsAggregation) -> &'a [ChartsTaskRow] {
        if self.drilled
            && let Some(p) = data.periods.get(self.period_index(data))
        {
            &p.tasks
        } else {
            &data.tasks
        }
    }
    pub(super) fn selected(&self, data: &ChartsAggregation) -> usize {
        match self.view {
            ChartView::Trends => self.period_index(data),
            ChartView::Tasks => self
                .task
                .and_then(|id| self.tasks(data).iter().position(|t| t.task_id == id))
                .unwrap_or(self.row)
                .min(self.tasks(data).len().saturating_sub(1)),
            ChartView::Breakdown => self
                .step
                .as_ref()
                .and_then(|id| data.step_cost_time.iter().position(|s| &s.step_id == id))
                .unwrap_or(self.row),
            ChartView::Code => self.row,
        }
    }
}

impl ChartsFilterKind {
    pub(super) fn as_set_filter(self) -> Option<ChartsSetFilterKind> {
        ChartsSetFilterKind::ALL
            .into_iter()
            .find(|f| f.filter_kind() == self)
    }
}
impl ChartsSetFilterKind {
    pub(super) const ALL: [Self; 4] = [Self::Workflow, Self::Status, Self::Harness, Self::Model];
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct ChartsPickerState {
    pub(in crate::tui) filter: ChartsSetFilterKind,
    pub(super) range: bool,
    pub(super) selected: usize,
    pub(super) draft: ChartsFilterState,
    pub(super) page: usize,
    // Keep click targets stable if a scan finishes during editing.
    pub(super) options: ChartFilterOptions,
}

impl ChartsPickerState {
    fn change_group(&mut self, filter: ChartsSetFilterKind) {
        self.filter = filter;
        self.selected = filter
            .options(&self.options)
            .iter()
            .position(|v| filter.selection(&self.draft).contains(v))
            .unwrap_or(0);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum ChartPickerAction {
    Group(ChartsSetFilterKind),
    All,
    Reset,
    Apply,
    Cancel,
}

fn navigate(key: KeyCode, index: usize, count: usize, page: usize) -> usize {
    let last = count.saturating_sub(1);
    match key {
        KeyCode::Home => 0,
        KeyCode::End => last,
        KeyCode::PageUp => index.saturating_sub(page.max(1)),
        KeyCode::PageDown => index.saturating_add(page.max(1)),
        KeyCode::Up | KeyCode::Left => index.saturating_sub(1),
        KeyCode::Down | KeyCode::Right => index.saturating_add(1),
        _ => index,
    }
    .min(last)
}

impl TuiApp {
    pub(in crate::tui) fn switch_chart_view(&mut self, view: ChartView) {
        self.charts.nav = Navigation {
            view,
            period: self.charts.nav.period,
            ..Default::default()
        };
    }

    pub(in crate::tui) fn select_chart_row(&mut self, index: usize) {
        let Some(data) = self.charts.cached_aggregation() else {
            return;
        };
        let mut nav = self.charts.nav.clone();
        nav.row = index;
        nav.detail = 0;
        match nav.view {
            ChartView::Trends => nav.period = data.periods.get(index).map(|p| p.start),
            ChartView::Tasks => nav.task = nav.tasks(data).get(index).map(|t| t.task_id),
            ChartView::Breakdown => {
                nav.step = data.step_cost_time.get(index).map(|s| s.step_id.clone())
            }
            ChartView::Code => {}
        }
        self.charts.nav = nav;
    }

    pub(in crate::tui) fn handle_charts_key(&mut self, key: KeyEvent) {
        if key.kind != KeyEventKind::Press {
            return;
        }
        let back = key.code == KeyCode::BackTab
            || (key.code == KeyCode::Tab && key.modifiers.contains(KeyModifiers::SHIFT));
        if self.charts.picker.is_some() {
            self.handle_charts_picker_key(if back { KeyCode::BackTab } else { key.code });
            return;
        }
        let nav = &self.charts.nav;
        match key.code {
            KeyCode::Char(c @ '1'..='4') => {
                self.switch_chart_view(ChartView::ALL[c as usize - '1' as usize])
            }
            KeyCode::Tab | KeyCode::BackTab => self.switch_chart_view(
                ChartView::ALL[(nav.view as usize + if back { 3 } else { 1 }) % 4],
            ),
            KeyCode::Char('t' | 'T') => self.activate_charts_filter(ChartsFilterKind::Time),
            KeyCode::Char('f' | 'F') => self.activate_charts_filter(ChartsFilterKind::Workflow),
            KeyCode::Char('r' | 'R') => self.chart_generation = None,
            KeyCode::Esc if nav.drilled => self.switch_chart_view(ChartView::Trends),
            KeyCode::Enter => {
                let Some(data) = self.charts.cached_aggregation() else {
                    return;
                };
                let index = nav.selected(data);
                match nav.view {
                    ChartView::Trends if !data.tasks.is_empty() => {
                        self.charts.nav = Navigation {
                            view: ChartView::Tasks,
                            drilled: true,
                            period: Some(data.periods[index].start),
                            ..Default::default()
                        };
                    }
                    ChartView::Tasks => {
                        if let Some(row) = nav.tasks(data).get(index) {
                            self.open_dashboard_task_output_tab(row.task_id);
                        }
                    }
                    _ => {}
                }
            }
            KeyCode::Up | KeyCode::Down if nav.view == ChartView::Trends && nav.max_detail > 0 => {
                self.charts.nav.detail = navigate(key.code, nav.detail, nav.max_detail + 1, 1)
            }
            KeyCode::Left | KeyCode::Right
                if matches!(nav.view, ChartView::Tasks | ChartView::Breakdown)
                    && nav.max_detail > 0 =>
            {
                self.charts.nav.detail = navigate(key.code, nav.detail, nav.max_detail + 1, 1)
            }
            KeyCode::Left
            | KeyCode::Right
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::Home
            | KeyCode::End
            | KeyCode::PageDown
            | KeyCode::PageUp => {
                let Some(data) = self.charts.cached_aggregation() else {
                    return;
                };
                let len = match nav.view {
                    ChartView::Trends => data.periods.len(),
                    ChartView::Tasks => nav.tasks(data).len(),
                    ChartView::Breakdown => nav.rows.max(data.step_cost_time.len()),
                    ChartView::Code => nav.rows,
                };
                self.select_chart_row(navigate(key.code, nav.selected(data), len, nav.page));
            }
            _ => {}
        }
    }

    pub(in crate::tui) fn scroll_charts(&mut self, delta: isize) {
        let key = if self.charts.picker.is_none() && self.charts.nav.view == ChartView::Trends {
            if delta > 0 {
                KeyCode::Right
            } else {
                KeyCode::Left
            }
        } else if delta > 0 {
            KeyCode::Down
        } else {
            KeyCode::Up
        };
        self.handle_charts_key(KeyEvent::new(key, KeyModifiers::NONE));
    }

    pub(in crate::tui) fn activate_charts_filter(&mut self, kind: ChartsFilterKind) {
        let mut picker = ChartsPickerState {
            range: kind == ChartsFilterKind::Time,
            filter: ChartsSetFilterKind::Workflow,
            selected: ChartsTimeFilter::ALL
                .iter()
                .position(|v| *v == self.charts.filters.time)
                .unwrap_or_default(),
            draft: self.charts.filters.clone(),
            options: self.charts.filter_options.clone(),
            page: 1,
        };
        if let Some(filter) = kind.as_set_filter() {
            picker.change_group(filter)
        }
        self.charts.picker = Some(picker);
    }

    pub(in crate::tui) fn chart_picker_action(&mut self, action: ChartPickerAction) {
        let Some(p) = self.charts.picker.as_mut() else {
            return;
        };
        match action {
            ChartPickerAction::Group(filter) => p.change_group(filter),
            ChartPickerAction::All => p.filter.selection_mut(&mut p.draft).clear(),
            ChartPickerAction::Reset => {
                p.draft = ChartsFilterState {
                    time: p.draft.time,
                    ..Default::default()
                }
            }
            ChartPickerAction::Apply => {
                if p.range {
                    p.draft.time = ChartsTimeFilter::ALL[p.selected];
                }
                if p.draft != self.charts.filters {
                    if p.draft.time != self.charts.filters.time {
                        self.charts.nav.period = None;
                        self.charts.nav.drilled = false;
                    }
                    self.charts.filters = p.draft.clone();
                    self.charts.nav.detail = 0;
                    self.charts.nav.row = 0;
                    self.charts.nav.task = None;
                    self.charts.nav.step = None;
                    self.refresh_chart_filter_cache();
                    self.persist_tui_state();
                }
                self.charts.picker = None;
            }
            ChartPickerAction::Cancel => self.charts.picker = None,
        }
    }

    pub(in crate::tui) fn toggle_chart_picker_row(&mut self, index: usize) {
        let Some(p) = self.charts.picker.as_mut() else {
            return;
        };
        if p.range {
            if index < ChartsTimeFilter::ALL.len() {
                p.selected = index;
                self.chart_picker_action(ChartPickerAction::Apply)
            }
        } else if let Some(v) = p.filter.options(&p.options).get(index) {
            p.selected = index;
            let set = p.filter.selection_mut(&mut p.draft);
            if !set.remove(v) {
                set.insert(v.clone());
            }
        }
    }

    fn handle_charts_picker_key(&mut self, key: KeyCode) {
        let Some(p) = self.charts.picker.as_mut() else {
            return;
        };
        match key {
            KeyCode::Esc => self.chart_picker_action(ChartPickerAction::Cancel),
            KeyCode::Enter => self.chart_picker_action(ChartPickerAction::Apply),
            KeyCode::Char('a' | 'A') if !p.range => {
                self.chart_picker_action(ChartPickerAction::All)
            }
            KeyCode::Char('r' | 'R') if !p.range => {
                self.chart_picker_action(ChartPickerAction::Reset)
            }
            KeyCode::Char(' ') => {
                let i = p.selected;
                self.toggle_chart_picker_row(i)
            }
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right => {
                let forward = matches!(key, KeyCode::Tab | KeyCode::Right);
                if p.range {
                    p.selected = (p.selected + if forward { 1 } else { 4 }) % 5
                } else {
                    p.change_group(
                        ChartsSetFilterKind::ALL
                            [(p.filter as usize + if forward { 1 } else { 3 }) % 4],
                    )
                }
            }
            _ => {
                let len = if p.range {
                    ChartsTimeFilter::ALL.len()
                } else {
                    p.filter.options(&p.options).len()
                };
                p.selected = navigate(key, p.selected, len, p.page);
            }
        }
    }
}
