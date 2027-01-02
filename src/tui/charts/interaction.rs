use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use time::OffsetDateTime;
use tokio::sync::mpsc;

use crate::tui::app::TuiApp;
use crate::tui::messages::{TuiMessage, TuiProjectionMessage};
use crate::tui::state::MainView;

use super::ChartsState;
use super::aggregation::chart_filter_options;
use super::model::{
    ChartPickerAction, ChartView, ChartsCommandOutcome, ChartsFilterCommand, ChartsFilterKind,
    ChartsFilterState, ChartsNavDirection, ChartsPickerState, ChartsSetFilterKind,
    ChartsTimeFilter, Navigation,
};

fn navigate_index(dir: ChartsNavDirection, index: usize, count: usize, page: usize) -> usize {
    let last = count.saturating_sub(1);
    match dir {
        ChartsNavDirection::Home => 0,
        ChartsNavDirection::End => last,
        ChartsNavDirection::PageUp => index.saturating_sub(page.max(1)),
        ChartsNavDirection::PageDown => index.saturating_add(page.max(1)),
        ChartsNavDirection::Up | ChartsNavDirection::Left => index.saturating_sub(1),
        ChartsNavDirection::Down | ChartsNavDirection::Right => index.saturating_add(1),
    }
    .min(last)
}

impl ChartsState {
    fn apply_filter_mutation(&mut self, next: ChartsFilterState) -> ChartsCommandOutcome {
        let mut outcome = ChartsCommandOutcome::default();
        if next != self.filters {
            if next.time != self.filters.time {
                self.nav.period = None;
                self.nav.drilled = false;
            }
            self.filters = next;
            self.nav.detail = 0;
            self.nav.row = 0;
            self.nav.task = None;
            self.nav.step = None;
            outcome.filters_changed = true;
        }
        outcome
    }

    fn toggle_set_filter(
        &mut self,
        group: ChartsSetFilterKind,
        value: String,
    ) -> ChartsCommandOutcome {
        let mut next = self.filters.clone();
        let set = group.selection_mut(&mut next);
        if !set.remove(&value) {
            set.insert(value);
        }
        self.picker = None;
        self.apply_filter_mutation(next)
    }

    pub(in crate::tui) fn apply_command(
        &mut self,
        command: ChartsFilterCommand,
    ) -> ChartsCommandOutcome {
        match command {
            ChartsFilterCommand::SetTimeRange(time) => {
                let mut next = self.filters.clone();
                next.time = time;
                self.picker = None;
                self.apply_filter_mutation(next)
            }
            ChartsFilterCommand::ToggleWorkflow(value) => {
                self.toggle_set_filter(ChartsSetFilterKind::Workflow, value)
            }
            ChartsFilterCommand::ToggleStatus(value) => {
                self.toggle_set_filter(ChartsSetFilterKind::Status, value)
            }
            ChartsFilterCommand::ToggleHarness(value) => {
                self.toggle_set_filter(ChartsSetFilterKind::Harness, value)
            }
            ChartsFilterCommand::ToggleModel(value) => {
                self.toggle_set_filter(ChartsSetFilterKind::Model, value)
            }
            ChartsFilterCommand::ClearFilterGroup(group) => {
                let mut next = self.filters.clone();
                group.selection_mut(&mut next).clear();
                self.picker = None;
                self.apply_filter_mutation(next)
            }
            ChartsFilterCommand::ClearFilters => {
                let next = ChartsFilterState {
                    time: self.filters.time,
                    ..Default::default()
                };
                self.picker = None;
                self.apply_filter_mutation(next)
            }
            ChartsFilterCommand::SwitchView(view) => {
                self.nav = Navigation {
                    view,
                    period: self.nav.period,
                    ..Default::default()
                };
                ChartsCommandOutcome::default()
            }
            ChartsFilterCommand::CycleView { forward } => {
                let next =
                    ChartView::ALL[(self.nav.view as usize + if forward { 1 } else { 3 }) % 4];
                self.apply_command(ChartsFilterCommand::SwitchView(next))
            }
            ChartsFilterCommand::SelectRow(index) => {
                let Some(data) = self.cached_aggregation() else {
                    return ChartsCommandOutcome::default();
                };
                let mut nav = self.nav.clone();
                nav.row = index;
                nav.detail = 0;
                match nav.view {
                    ChartView::Trends => {
                        nav.period = data.periods.get(index).map(|period| period.start);
                    }
                    ChartView::Tasks => {
                        nav.task = nav.tasks(data).get(index).map(|task| task.task_id);
                    }
                    ChartView::Breakdown => {
                        nav.step = data
                            .step_cost_time
                            .get(index)
                            .map(|step| step.step_id.clone());
                    }
                    ChartView::Code => {}
                }
                self.nav = nav;
                ChartsCommandOutcome::default()
            }
            ChartsFilterCommand::Navigate(dir) => match dir {
                ChartsNavDirection::Up | ChartsNavDirection::Down
                    if self.nav.view == ChartView::Trends && self.nav.max_detail > 0 =>
                {
                    self.nav.detail =
                        navigate_index(dir, self.nav.detail, self.nav.max_detail + 1, 1);
                    ChartsCommandOutcome::default()
                }
                ChartsNavDirection::Left | ChartsNavDirection::Right
                    if matches!(self.nav.view, ChartView::Tasks | ChartView::Breakdown)
                        && self.nav.max_detail > 0 =>
                {
                    self.nav.detail =
                        navigate_index(dir, self.nav.detail, self.nav.max_detail + 1, 1);
                    ChartsCommandOutcome::default()
                }
                _ => {
                    let Some(data) = self.cached_aggregation() else {
                        return ChartsCommandOutcome::default();
                    };
                    let len = match self.nav.view {
                        ChartView::Trends => data.periods.len(),
                        ChartView::Tasks => self.nav.tasks(data).len(),
                        ChartView::Breakdown => self.nav.rows.max(data.step_cost_time.len()),
                        ChartView::Code => self.nav.rows,
                    };
                    let next = navigate_index(dir, self.nav.selected(data), len, self.nav.page);
                    self.apply_command(ChartsFilterCommand::SelectRow(next))
                }
            },
            ChartsFilterCommand::Scroll(delta) => {
                if self.picker.is_some() {
                    let dir = if delta > 0 {
                        ChartsNavDirection::Down
                    } else {
                        ChartsNavDirection::Up
                    };
                    return self.apply_command(ChartsFilterCommand::PickerNavigate(dir));
                }
                let dir = if self.nav.view == ChartView::Trends {
                    if delta > 0 {
                        ChartsNavDirection::Right
                    } else {
                        ChartsNavDirection::Left
                    }
                } else if delta > 0 {
                    ChartsNavDirection::Down
                } else {
                    ChartsNavDirection::Up
                };
                self.apply_command(ChartsFilterCommand::Navigate(dir))
            }
            ChartsFilterCommand::ActivateSelected => {
                let Some(data) = self.cached_aggregation() else {
                    return ChartsCommandOutcome::default();
                };
                let index = self.nav.selected(data);
                match self.nav.view {
                    ChartView::Trends if !data.tasks.is_empty() => {
                        if let Some(period) = data.periods.get(index) {
                            self.nav = Navigation {
                                view: ChartView::Tasks,
                                drilled: true,
                                period: Some(period.start),
                                ..Default::default()
                            };
                        }
                        ChartsCommandOutcome::default()
                    }
                    ChartView::Tasks => ChartsCommandOutcome {
                        open_task: self.nav.tasks(data).get(index).map(|row| row.task_id),
                        ..Default::default()
                    },
                    ChartView::Trends | ChartView::Breakdown | ChartView::Code => {
                        ChartsCommandOutcome::default()
                    }
                }
            }
            ChartsFilterCommand::ExitDrill => {
                if self.nav.drilled {
                    self.apply_command(ChartsFilterCommand::SwitchView(ChartView::Trends))
                } else {
                    ChartsCommandOutcome::default()
                }
            }
            ChartsFilterCommand::RequestRefresh => ChartsCommandOutcome {
                request_refresh: true,
                ..Default::default()
            },
            ChartsFilterCommand::OpenPicker(kind) => {
                let mut picker = ChartsPickerState {
                    range: kind == ChartsFilterKind::Time,
                    filter: ChartsSetFilterKind::Workflow,
                    selected: ChartsTimeFilter::ALL
                        .iter()
                        .position(|value| *value == self.filters.time)
                        .unwrap_or_default(),
                    draft: self.filters.clone(),
                    options: self.filter_options().clone(),
                    page: 1,
                };
                if let Some(filter) = kind.as_set_filter() {
                    picker.change_group(filter);
                }
                self.picker = Some(picker);
                ChartsCommandOutcome::default()
            }
            ChartsFilterCommand::PickerAction(action) => match action {
                ChartPickerAction::Group(filter) => {
                    if let Some(picker) = self.picker.as_mut() {
                        picker.change_group(filter);
                    }
                    ChartsCommandOutcome::default()
                }
                ChartPickerAction::All => {
                    if let Some(picker) = self.picker.as_mut() {
                        picker.filter.selection_mut(&mut picker.draft).clear();
                    }
                    ChartsCommandOutcome::default()
                }
                ChartPickerAction::Reset => {
                    if let Some(picker) = self.picker.as_mut() {
                        picker.draft = ChartsFilterState {
                            time: picker.draft.time,
                            ..Default::default()
                        };
                    }
                    ChartsCommandOutcome::default()
                }
                ChartPickerAction::Apply => {
                    let Some(mut picker) = self.picker.take() else {
                        return ChartsCommandOutcome::default();
                    };
                    if picker.range {
                        let index = picker.selected.min(ChartsTimeFilter::ALL.len() - 1);
                        picker.draft.time = ChartsTimeFilter::ALL[index];
                    }
                    self.apply_filter_mutation(picker.draft)
                }
                ChartPickerAction::Cancel => {
                    self.picker = None;
                    ChartsCommandOutcome::default()
                }
            },
            ChartsFilterCommand::TogglePickerRow(index) => {
                let Some(picker) = self.picker.as_mut() else {
                    return ChartsCommandOutcome::default();
                };
                if picker.range {
                    if index < ChartsTimeFilter::ALL.len() {
                        picker.selected = index;
                        return self.apply_command(ChartsFilterCommand::PickerAction(
                            ChartPickerAction::Apply,
                        ));
                    }
                } else if let Some(value) =
                    picker.filter.options(&picker.options).get(index).cloned()
                {
                    picker.selected = index;
                    let set = picker.filter.selection_mut(&mut picker.draft);
                    if !set.remove(&value) {
                        set.insert(value);
                    }
                }
                ChartsCommandOutcome::default()
            }
            ChartsFilterCommand::PickerNavigate(dir) => {
                let Some(picker) = self.picker.as_mut() else {
                    return ChartsCommandOutcome::default();
                };
                let len = if picker.range {
                    ChartsTimeFilter::ALL.len()
                } else {
                    picker.filter.options(&picker.options).len()
                };
                picker.selected = navigate_index(dir, picker.selected, len, picker.page);
                ChartsCommandOutcome::default()
            }
            ChartsFilterCommand::PickerCycleGroup { forward } => {
                let Some(picker) = self.picker.as_mut() else {
                    return ChartsCommandOutcome::default();
                };
                if picker.range {
                    let len = ChartsTimeFilter::ALL.len();
                    picker.selected = (picker.selected + if forward { 1 } else { len - 1 }) % len;
                } else {
                    picker.change_group(
                        ChartsSetFilterKind::ALL
                            [(picker.filter as usize + if forward { 1 } else { 3 }) % 4],
                    );
                }
                ChartsCommandOutcome::default()
            }
        }
    }
}

pub(super) fn key_event_to_charts_command(
    state: &ChartsState,
    key: KeyEvent,
) -> Option<ChartsFilterCommand> {
    if key.kind != KeyEventKind::Press {
        return None;
    }
    let back = key.code == KeyCode::BackTab
        || (key.code == KeyCode::Tab && key.modifiers.contains(KeyModifiers::SHIFT));
    if let Some(picker) = state.picker.as_ref() {
        let code = if back { KeyCode::BackTab } else { key.code };
        return match code {
            KeyCode::Esc => Some(ChartsFilterCommand::PickerAction(ChartPickerAction::Cancel)),
            KeyCode::Enter => Some(ChartsFilterCommand::PickerAction(ChartPickerAction::Apply)),
            KeyCode::Char('a' | 'A') if !picker.range => {
                Some(ChartsFilterCommand::PickerAction(ChartPickerAction::All))
            }
            KeyCode::Char('r' | 'R') if !picker.range => {
                Some(ChartsFilterCommand::PickerAction(ChartPickerAction::Reset))
            }
            KeyCode::Char(' ') => Some(ChartsFilterCommand::TogglePickerRow(picker.selected)),
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right => {
                let forward = matches!(code, KeyCode::Tab | KeyCode::Right);
                Some(ChartsFilterCommand::PickerCycleGroup { forward })
            }
            KeyCode::Home => Some(ChartsFilterCommand::PickerNavigate(
                ChartsNavDirection::Home,
            )),
            KeyCode::End => Some(ChartsFilterCommand::PickerNavigate(ChartsNavDirection::End)),
            KeyCode::PageUp => Some(ChartsFilterCommand::PickerNavigate(
                ChartsNavDirection::PageUp,
            )),
            KeyCode::PageDown => Some(ChartsFilterCommand::PickerNavigate(
                ChartsNavDirection::PageDown,
            )),
            KeyCode::Up => Some(ChartsFilterCommand::PickerNavigate(ChartsNavDirection::Up)),
            KeyCode::Down => Some(ChartsFilterCommand::PickerNavigate(
                ChartsNavDirection::Down,
            )),
            _ => None,
        };
    }
    match key.code {
        KeyCode::Char(c @ '1'..='4') => Some(ChartsFilterCommand::SwitchView(
            ChartView::ALL[c as usize - '1' as usize],
        )),
        KeyCode::Tab | KeyCode::BackTab => Some(ChartsFilterCommand::CycleView { forward: !back }),
        KeyCode::Char('t' | 'T') => Some(ChartsFilterCommand::OpenPicker(ChartsFilterKind::Time)),
        KeyCode::Char('f' | 'F') => {
            Some(ChartsFilterCommand::OpenPicker(ChartsFilterKind::Workflow))
        }
        KeyCode::Char('r' | 'R') => Some(ChartsFilterCommand::RequestRefresh),
        KeyCode::Esc if state.nav.drilled => Some(ChartsFilterCommand::ExitDrill),
        KeyCode::Enter => Some(ChartsFilterCommand::ActivateSelected),
        KeyCode::Home => Some(ChartsFilterCommand::Navigate(ChartsNavDirection::Home)),
        KeyCode::End => Some(ChartsFilterCommand::Navigate(ChartsNavDirection::End)),
        KeyCode::PageUp => Some(ChartsFilterCommand::Navigate(ChartsNavDirection::PageUp)),
        KeyCode::PageDown => Some(ChartsFilterCommand::Navigate(ChartsNavDirection::PageDown)),
        KeyCode::Up => Some(ChartsFilterCommand::Navigate(ChartsNavDirection::Up)),
        KeyCode::Down => Some(ChartsFilterCommand::Navigate(ChartsNavDirection::Down)),
        KeyCode::Left => Some(ChartsFilterCommand::Navigate(ChartsNavDirection::Left)),
        KeyCode::Right => Some(ChartsFilterCommand::Navigate(ChartsNavDirection::Right)),
        _ => None,
    }
}

impl TuiApp {
    fn apply_charts_command(&mut self, command: ChartsFilterCommand) {
        let outcome = self.charts.apply_command(command);
        if outcome.filters_changed {
            self.refresh_chart_filter_cache();
            self.persist_tui_state();
        }
        if outcome.request_refresh {
            self.chart_generation = None;
        }
        if let Some(task_id) = outcome.open_task {
            self.open_dashboard_task_output_tab(task_id);
        }
    }

    pub(in crate::tui) fn switch_chart_view(&mut self, view: ChartView) {
        self.apply_charts_command(ChartsFilterCommand::SwitchView(view));
    }

    pub(in crate::tui) fn select_chart_row(&mut self, index: usize) {
        self.apply_charts_command(ChartsFilterCommand::SelectRow(index));
    }

    pub(in crate::tui) fn handle_charts_key(&mut self, key: KeyEvent) {
        if let Some(command) = key_event_to_charts_command(&self.charts, key) {
            self.apply_charts_command(command);
        }
    }

    pub(in crate::tui) fn scroll_charts(&mut self, delta: isize) {
        self.apply_charts_command(ChartsFilterCommand::Scroll(delta));
    }

    pub(in crate::tui) fn activate_charts_filter(&mut self, kind: ChartsFilterKind) {
        self.apply_charts_command(ChartsFilterCommand::OpenPicker(kind));
    }

    pub(in crate::tui) fn chart_picker_action(&mut self, action: ChartPickerAction) {
        self.apply_charts_command(ChartsFilterCommand::PickerAction(action));
    }

    pub(in crate::tui) fn toggle_chart_picker_row(&mut self, index: usize) {
        self.apply_charts_command(ChartsFilterCommand::TogglePickerRow(index));
    }

    pub(super) fn update_ask_contributions(&mut self, now: OffsetDateTime) -> bool {
        self.charts
            .sync_ask_contributions(&self.interactive_sessions, &self.live_acp_usage, now)
    }

    pub(in crate::tui) fn refresh_ask_chart_cache(&mut self) {
        let now = OffsetDateTime::now_utc();
        if self.update_ask_contributions(now) {
            let options = chart_filter_options(&self.recent_tasks, self.charts.ask_replies());
            self.charts.set_filter_options(options);
            self.charts.refresh_filters(&self.recent_tasks, now);
        }
    }

    pub(in crate::tui) fn service_charts(&mut self, tx: &mpsc::UnboundedSender<TuiMessage>) {
        if !self.core_view_visible_in_any_pane(MainView::Charts) {
            if self.chart_loading {
                self.charts.cancel_background_refresh();
            }
            self.chart_generation = None;
            return;
        }
        // Generation zero is shared by the placeholder and the first publication.
        if !self.task_dashboard_projection.is_loaded() {
            return;
        }
        let generation = self.task_dashboard_projection.published_generation();
        let now = OffsetDateTime::now_utc();
        if self.charts.running_ask_due(now) {
            self.refresh_ask_chart_cache();
        }
        let scan = self.chart_generation != Some(generation);
        if self.chart_loading || (!scan && (self.charts.has_error() || !self.charts.clock_due(now)))
        {
            return;
        }
        self.chart_loading = true;
        let _token = self.charts.begin_background_refresh();
        self.update_ask_contributions(OffsetDateTime::now_utc());
        let mut charts = self.charts.clone();
        let snapshot = self.task_dashboard_projection.snapshot();
        let base = self.base_dir.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                let refresh_now = if scan { OffsetDateTime::now_utc() } else { now };
                charts.run_background_refresh(scan, &base, &snapshot.tasks, refresh_now);
                Box::new(charts)
            })
            .await
            .map_err(|error| error.to_string());
            let _ = tx.send(TuiMessage::Projection(TuiProjectionMessage::Charts {
                generation,
                result,
            }));
        });
    }

    pub(in crate::tui) fn publish_charts(
        &mut self,
        generation: u64,
        result: Result<Box<ChartsState>, String>,
    ) {
        self.chart_loading = false;
        if self.charts.is_cancelled() || !self.core_view_visible_in_any_pane(MainView::Charts) {
            return;
        }
        // Only one worker runs at a time. Publish its cache even if a newer
        // dashboard is ready, then catch up incrementally on the next pass.
        self.chart_generation = Some(generation);
        let loaded = match result {
            Ok(charts) => charts,
            Err(error) => {
                self.charts.set_error(Some(error));
                return;
            }
        };
        self.charts.merge_loaded_state(*loaded);
        let now = OffsetDateTime::now_utc();
        self.update_ask_contributions(now);
        let options = chart_filter_options(&self.recent_tasks, self.charts.ask_replies());
        self.charts.set_filter_options(options);
        self.charts.refresh_filters(&self.recent_tasks, now);
    }

    pub(in crate::tui) fn refresh_chart_filter_cache(&mut self) {
        let now = OffsetDateTime::now_utc();
        self.charts.refresh_filters(&self.recent_tasks, now);
    }
}
