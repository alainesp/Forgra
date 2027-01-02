use super::*;
use OnboardingAction as Action;
use OnboardingSetupFocus as Focus;
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum OnboardingAction {
    SelectTab(OnboardingStep),
    Key(KeyCode),
    Automation(OnboardingAutomationChoice),
    Preset(ModelPreset),
    Harness(usize, KeyCode),
    FocusSetting(Focus),
    Setting(Focus, KeyCode),
    RecheckGitHub,
    Command(usize),
}

impl TuiApp {
    pub(in crate::tui) fn click_onboarding(
        &mut self,
        x: u16,
        y: u16,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        let Some(&(_, action)) = self
            .layout
            .onboarding_actions
            .iter()
            .find(|(rect, _)| point_in_rect(x, y, *rect))
        else {
            return Ok(());
        };
        let Some(w) = self.onboarding.as_mut() else {
            return Ok(());
        };
        let key = match action {
            Action::SelectTab(step) => {
                self.select_onboarding_tab(step, tx);
                return Ok(());
            }
            Action::RecheckGitHub => {
                if w.step == OnboardingStep::GitHub
                    && !w.test_run_pending
                    && w.editing_command.is_none()
                {
                    self.start_onboarding_github_check(tx);
                }
                return Ok(());
            }
            Action::Key(key) => key,
            Action::Command(i) => {
                if w.step == OnboardingStep::Tests
                    && !w.busy()
                    && w.editing_command.is_none()
                    && i < w.test_commands.len()
                {
                    w.selected_command = i;
                }
                return Ok(());
            }
            _ if w.step == OnboardingStep::Tests => return Ok(()),
            Action::Preset(preset) => {
                w.setup_focus = Focus::Preset;
                w.reveal_focus = true;
                if w.model_preset == preset {
                    return Ok(());
                }
                w.model_preset = preset;
                self.reset_onboarding_detection();
                return Ok(());
            }
            Action::Automation(choice) => {
                w.setup_focus = Focus::Automation;
                w.automation = choice;
                w.reveal_focus = true;
                return Ok(());
            }
            Action::Harness(i, key) => {
                w.setup_focus = Focus::Harnesses;
                w.selected_harness = i;
                key
            }
            Action::FocusSetting(focus) => {
                if !w.setup_focus_enabled(focus) {
                    return Ok(());
                }
                w.setup_focus = focus;
                w.reveal_focus = true;
                return Ok(());
            }
            Action::Setting(focus, key) => {
                if !w.setup_focus_enabled(focus) {
                    return Ok(());
                }
                w.setup_focus = focus;
                key
            }
        };
        self.handle_onboarding_key(KeyEvent::new(key, KeyModifiers::NONE), tx)
    }
}

impl OnboardingWizard {
    fn busy(&self) -> bool {
        self.test_run_pending || self.detection_pending
    }
}

// Controls retain their display columns until the viewport is known.
#[derive(Default)]
struct Row {
    line: Line<'static>,
    controls: Vec<(Range<usize>, Action)>,
    focused: bool,
}

impl Row {
    fn push(&mut self, text: impl Into<String>, style: Style) {
        self.line.spans.push(Span::styled(text.into(), style));
    }
    fn pad(&mut self, col: usize) {
        self.push(
            " ".repeat(col.saturating_sub(self.line.width())),
            Style::default(),
        );
    }
    fn control(&mut self, text: &str, style: Style, action: Option<Action>) {
        let start = self.line.width();
        self.push(text, style);
        if let Some(action) = action {
            self.controls.push((start..self.line.width(), action));
        }
    }
    fn draw(
        mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        p: ThemePalette,
        hits: &mut Vec<(Rect, Action)>,
    ) {
        if area.is_empty() {
            return;
        }
        for (cols, action) in self.controls {
            if cols.end <= usize::from(area.width) && !cols.is_empty() {
                hits.push((
                    Rect::new(area.x + cols.start as u16, area.y, cols.len() as u16, 1),
                    action,
                ));
            }
        }
        let style = if self.focused {
            for span in &mut self.line.spans {
                span.style = p.selection_style();
            }
            p.selection_style()
        } else {
            p.text_style()
        };
        frame.render_widget(Paragraph::new(self.line).style(style), area);
    }
}

const PROFILE_INDENT: usize = 2;
const PROFILE_GAP: usize = 2;
const ROLE_PROFILE_HEADERS: [&str; 2] = ["Role", "Model / Effort"];

fn role_profile_label(role: HarnessRole) -> &'static str {
    match role {
        HarnessRole::WorkflowPlan => "Plan",
        HarnessRole::Classification => "Classification",
        HarnessRole::Labeling => "Labeling",
        HarnessRole::Replan => "Replan",
        HarnessRole::Refactor => "Refactor",
        HarnessRole::WorkflowAsk => "Ask",
        HarnessRole::Explain => "Explain",
        HarnessRole::UiPreview => "UI Preview",
        HarnessRole::Git => "Git",
        HarnessRole::ConflictResolution => "Conflict resolution",
        other => unreachable!("unexpected general role in onboarding role profiles: {other:?}"),
    }
}

struct ProfileCell {
    model: String,
    effort: String,
}

struct RoleProfileRow {
    name: String,
    cell: ProfileCell,
}

struct DifficultyProfileRow {
    range: String,
    cells: [ProfileCell; 2],
}

fn difficulty_range_width(rows: &[DifficultyProfileRow]) -> usize {
    rows.iter()
        .map(|row| display_width(&row.range))
        .max()
        .unwrap_or_default()
}

fn difficulty_label(row: &DifficultyProfileRow) -> String {
    row.range.clone()
}

fn difficulty_lines(row: &DifficultyProfileRow, aligned_width: usize, width: usize) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }
    if width >= aligned_width {
        return vec![difficulty_label(row)];
    }
    wrapped_profile_cell_lines(&row.range, width)
}

fn difficulty_role_headers() -> [String; 2] {
    crate::harness_config::DIFFICULTY_ROLES.map(|(role, _)| {
        let id = crate::harness_config::role_id(role);
        let mut chars = id.chars();
        match chars.next() {
            Some(first) => first.to_uppercase().chain(chars).collect(),
            None => String::new(),
        }
    })
}

fn preview_cell(
    catalog: Option<&crate::harness_catalog::HarnessCatalog>,
    primary: HarnessKind,
    preset: ModelPreset,
    role: HarnessRole,
) -> ProfileCell {
    let (model, effort) =
        crate::harness_config::preset_selection_with_catalog(primary, catalog, preset, Some(role))
            .map(|(model, effort)| (model, effort.unwrap_or_else(|| "Automatic".to_owned())))
            .unwrap_or_else(|| ("Automatic".to_owned(), "Automatic".to_owned()));
    ProfileCell {
        model: model_label(&model),
        effort,
    }
}

fn difficulty_profile_rows(
    catalog: Option<&crate::harness_catalog::HarnessCatalog>,
    preset: ModelPreset,
    primary: HarnessKind,
    ascii: bool,
) -> Vec<DifficultyProfileRow> {
    use crate::artifacts::Difficulty;
    use crate::harness_config::DIFFICULTY_ROLES;
    Difficulty::DESCENDING
        .into_iter()
        .map(|difficulty| {
            let roles = DIFFICULTY_ROLES.map(|(_, family)| {
                family
                    .into_iter()
                    .zip(Difficulty::DESCENDING)
                    .find_map(|(role, tier)| (tier == difficulty).then_some(role))
                    .expect("every difficulty tier has implement and review roles")
            });
            let cells = roles.map(|role| preview_cell(catalog, primary, preset, role));
            DifficultyProfileRow {
                range: difficulty.range_label(ascii),
                cells,
            }
        })
        .collect()
}

fn role_profile_groups(
    catalog: Option<&crate::harness_catalog::HarnessCatalog>,
    preset: ModelPreset,
    primary: HarnessKind,
) -> Vec<Vec<RoleProfileRow>> {
    crate::tui::shell::GENERAL_ROLE_GROUPS
        .iter()
        .map(|group| {
            group
                .iter()
                .copied()
                .map(|role| RoleProfileRow {
                    name: role_profile_label(role).to_owned(),
                    cell: preview_cell(catalog, primary, preset, role),
                })
                .collect()
        })
        .collect()
}

fn role_profile_rows(groups: &[Vec<RoleProfileRow>]) -> impl Iterator<Item = &RoleProfileRow> {
    groups.iter().flat_map(|group| group.iter())
}

fn role_profile_name_width(groups: &[Vec<RoleProfileRow>]) -> usize {
    role_profile_rows(groups)
        .map(|row| display_width(&row.name))
        .max()
        .unwrap_or_default()
        .max(display_width(ROLE_PROFILE_HEADERS[0]))
}

fn role_profile_wrapped_name_width(groups: &[Vec<RoleProfileRow>]) -> usize {
    role_profile_rows(groups)
        .flat_map(|row| row.name.split_whitespace())
        .map(display_width)
        .max()
        .unwrap_or_default()
        .max(display_width(ROLE_PROFILE_HEADERS[0]))
}

fn role_profile_max_model_width(groups: &[Vec<RoleProfileRow>]) -> usize {
    role_profile_rows(groups)
        .map(|row| display_width(&row.cell.model))
        .max()
        .unwrap_or_default()
}

fn role_profile_max_effort_width(groups: &[Vec<RoleProfileRow>]) -> usize {
    role_profile_rows(groups)
        .map(|row| display_width(&row.cell.effort))
        .max()
        .unwrap_or_default()
}

fn role_profiles_natural_width(
    catalog: Option<&crate::harness_catalog::HarnessCatalog>,
    preset: ModelPreset,
    primary: HarnessKind,
) -> usize {
    let groups = role_profile_groups(catalog, preset, primary);
    let role_width = role_profile_name_width(&groups);
    let value_width = display_width(ROLE_PROFILE_HEADERS[1])
        .max(role_profile_max_model_width(&groups) + 3 + role_profile_max_effort_width(&groups));
    PROFILE_INDENT + role_width + PROFILE_GAP + value_width
}

fn role_profiles_popup_width(
    catalog: Option<&crate::harness_catalog::HarnessCatalog>,
    preset: ModelPreset,
    primary: HarnessKind,
) -> u16 {
    let inner = role_profiles_natural_width(catalog, preset, primary);
    let popup = if inner >= 84 {
        inner + 6
    } else if inner >= 56 {
        inner + 4
    } else {
        inner + 2
    };
    popup.min(usize::from(u16::MAX)) as u16
}

fn wrapped_profile_cell_lines(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }
    let lines = wrap_display_columns(text, width);
    if lines.is_empty() {
        vec![String::new()]
    } else {
        lines
    }
}

fn profile_cell_lines(cell: &ProfileCell, width: usize, inline: bool) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }
    if inline {
        let combined = format!("{} / {}", cell.model, cell.effort);
        if display_width(&combined) <= width {
            return vec![combined];
        }
    }
    let mut lines = wrapped_profile_cell_lines(&cell.model, width);
    lines.extend(wrapped_profile_cell_lines(&cell.effort, width));
    lines
}

fn fit_profile_widths(desired: [usize; 2], minimums: [usize; 2], available: usize) -> [usize; 2] {
    if desired[0] + desired[1] <= available {
        return desired;
    }
    let minimum_total = minimums[0] + minimums[1];
    if available <= minimum_total {
        return minimums;
    }
    let extra = available - minimum_total;
    let deficits = [
        desired[0].saturating_sub(minimums[0]),
        desired[1].saturating_sub(minimums[1]),
    ];
    let total_deficit = deficits[0] + deficits[1];
    if total_deficit == 0 {
        return minimums;
    }
    let mut widths = minimums;
    let mut assigned = 0;
    for (width, deficit) in widths.iter_mut().zip(deficits) {
        let share = extra.saturating_mul(deficit) / total_deficit;
        *width += share;
        assigned += share;
    }
    let mut leftover = extra - assigned;
    for (width, desired) in widths.iter_mut().zip(desired) {
        let add = leftover.min(desired.saturating_sub(*width));
        *width += add;
        leftover -= add;
    }
    widths
}

struct Body {
    width: usize,
    ascii: bool,
    p: ThemePalette,
    rows: Vec<Row>,
    focus: Range<usize>,
    commands: Vec<Range<usize>>,
}
impl Body {
    fn marker(&self, selected: bool) -> &'static str {
        match (self.ascii, selected) {
            (true, true) => "(*)",
            (true, false) => "( )",
            (false, true) => "●",
            (false, false) => "○",
        }
    }
    fn row(&self, focused: bool) -> Row {
        let mut row = Row {
            focused,
            ..Row::default()
        };
        row.push(
            if !focused {
                "  "
            } else if self.ascii {
                "> "
            } else {
                "› "
            },
            self.p.text_style(),
        );
        row
    }
    fn heading(&mut self, title: &str) {
        if !self.rows.is_empty() {
            self.rows.push(Row::default())
        }
        self.rows.push(Row {
            line: Line::styled(title.to_owned(), primary_dialog_button_style(self.p)),
            ..Row::default()
        });
    }
    fn wrap(&mut self, indent: usize, text: &str, style: Style) {
        let indent = indent.min(self.width / 2);
        for s in wrap_display_columns(text, self.width.saturating_sub(indent).max(1)) {
            let mut row = Row::default();
            row.pad(indent);
            row.push(s, style);
            self.rows.push(row);
        }
    }
    fn warning(&mut self, text: &str) {
        self.wrap(0, text, Style::default().fg(self.p.warning))
    }
    fn truncate(&self, text: &str, max_width: usize) -> String {
        if self.ascii {
            truncate_display_width_ascii(text, max_width)
        } else {
            truncate_display_width(text, max_width)
        }
    }
    fn permissions(&mut self, w: &OnboardingWizard) {
        match w.automation {
            OnboardingAutomationChoice::Auto => {
                self.warning(
                    "Auto uses provider-native approval when the provider supports it and Forgra's local checks otherwise.",
                );
                if HarnessKind::REAL_HARNESSES
                    .iter()
                    .filter(|kind| w.enables(**kind))
                    .any(|kind| crate::harness_adapters::approval::supports_native_auto(*kind))
                {
                    self.warning(
                        "Providers with native Auto may approve actions outside this workspace.",
                    );
                }
                if w.enables(HarnessKind::Antigravity) {
                    self.warning("Antigravity may edit other repositories.")
                }
                if w.enables(HarnessKind::OpenCode) {
                    self.warning("OpenCode uses local permissions. F7 copy opencode auth login  F6 Check again.")
                }
            }
            OnboardingAutomationChoice::FullAccess => {
                self.warning("Full Access allows actions outside this workspace without approval.");
            }
        }
    }
    fn automation(&mut self, w: &OnboardingWizard) {
        let p = self.p;
        self.wrap(
            0,
            "Choose how much control agents have over approvals and workflow progress.",
            p.text_style(),
        );
        use OnboardingAutomationChoice::*;
        for (choice, description) in [
            (
                Auto,
                "Use provider-native approval where supported, Forgra's local checks otherwise, and workflow defaults. Also sets Default chat approval.",
            ),
            (
                FullAccess,
                "Allow agents to proceed automatically on trusted tasks. Also sets Default chat approval.",
            ),
        ] {
            let start = self.rows.len();
            let selected = choice == w.automation;
            let focused = selected && w.setup_focus == Focus::Automation;
            let mut row = self.row(focused);
            let label = format!("{} {}", self.marker(selected), choice.label());
            row.control(
                if row.line.width() + display_width(&label) > self.width {
                    choice.label()
                } else {
                    &label
                },
                if selected {
                    primary_dialog_button_style(p)
                } else {
                    p.text_style()
                },
                Some(Action::Automation(choice)),
            );
            self.rows.push(row);
            self.wrap(if self.ascii { 6 } else { 4 }, description, p.muted_style());
            if focused {
                self.focus = start..self.rows.len()
            }
        }
        self.permissions(w);
    }

    fn harnesses(&mut self, w: &OnboardingWizard, app: &TuiApp) {
        let p = self.p;
        self.wrap(
            0,
            "Enable the tools you want to use and choose a primary harness.",
            p.text_style(),
        );
        let narrow = self.width < 55;
        let on = if narrow { 14 } else { 17 };
        let primary = on + if narrow { 4 } else { 6 };
        let ready = primary + if narrow { 5 } else { 10 };
        let version = ready + 15;
        let mut header = Row::default();
        for (col, label) in [
            (2, "Harness"),
            (on, "On"),
            (primary, if narrow { "Main" } else { "Primary" }),
            (ready, "Readiness"),
            (version, "Version"),
        ] {
            if col + label.len() <= self.width {
                header.pad(col);
                header.push(label, p.muted_style())
            }
        }
        self.rows.push(header);
        for (i, h) in w.harnesses.iter().enumerate() {
            let focused = w.setup_focus == Focus::Harnesses && w.selected_harness == i;
            let main = w.primary_harness == Some(h.harness);
            let style = if main {
                primary_dialog_button_style(p)
            } else if h.available {
                p.text_style()
            } else {
                p.muted_style()
            };
            let mut row = self.row(focused);
            row.push(h.harness.display_name(), style);
            if self.width < primary + 4 {
                self.rows.push(row);
                row = self.row(focused);
                row.pad(2)
            } else {
                row.pad(on)
            }
            row.control(
                if h.enabled { "[x]" } else { "[ ]" },
                style,
                h.available
                    .then_some(Action::Harness(i, KeyCode::Char(' '))),
            );
            if self.width < primary + 4 {
                row.pad(6)
            } else {
                row.pad(
                    primary
                        + if narrow {
                            0
                        } else if self.ascii {
                            2
                        } else {
                            3
                        },
                )
            }
            row.control(
                self.marker(main),
                style,
                h.available
                    .then_some(Action::Harness(i, KeyCode::Char('p'))),
            );
            if focused {
                self.focus = self.rows.len()..self.rows.len() + 1
            }
            use crate::doctor::Readiness;
            let (state, color) = if h.harness == HarnessKind::Muse
                && (app.muse_recheck_pending || app.muse_recheck_queued)
            {
                // A targeted recheck is running: keep the previous selection
                // and enabled state, only the status reports the check.
                ("Detecting", p.muted_style())
            } else if h.harness == HarnessKind::Muse
                && matches!(
                    h.muse_detection,
                    Some(OnboardingMuseDetection::CheckDoctor | OnboardingMuseDetection::Missing)
                )
            {
                // A confirmed Muse capability (Detected) falls through to
                // the shared readiness path below and renders as Ready.
                match h.muse_detection.unwrap() {
                    OnboardingMuseDetection::CheckDoctor => {
                        ("Check Doctor", Style::default().fg(p.warning))
                    }
                    _ => ("Missing", Style::default().fg(p.error)),
                }
            } else if !h.available {
                if h.version == "detecting" {
                    ("Detecting", p.muted_style())
                } else {
                    ("Missing", Style::default().fg(p.error))
                }
            } else {
                match app
                    .doctor_report
                    .as_ref()
                    .and_then(|report| {
                        report
                            .harnesses
                            .iter()
                            .find(|c| c.name == h.harness.harness_id())
                    })
                    .map(|c| c.readiness())
                {
                    Some(Readiness::Ready) => ("Ready", Style::default().fg(p.success)),
                    Some(Readiness::Attention) => ("Check Doctor", Style::default().fg(p.warning)),
                    _ => ("Unknown", p.muted_style()),
                }
            };
            if self.width < ready + state.len() {
                self.rows.push(row);
                row = Row::default();
                row.pad(2)
            } else {
                row.pad(ready)
            }
            row.push(state, color);
            if self.width >= version + 7 {
                row.pad(version);
                row.push(if h.available { &h.version } else { "-" }, p.muted_style())
            } else if h.available {
                row.push(format!("  {}", h.version), p.muted_style())
            }
            self.rows.push(row);
        }
        if w.enables(HarnessKind::Muse) {
            self.warning("Muse Contributor mode can allow Meta to train on submitted content and responses. Forgra leaves your setting unchanged.");
        }
    }

    fn models(&mut self, w: &OnboardingWizard, catalog: &crate::harness_catalog::HarnessCatalog) {
        let p = self.p;
        self.wrap(
            0,
            "Choose how to balance model quality, speed and quota usage.",
            p.text_style(),
        );
        for preset in ModelPreset::ALL {
            let label = preset.label();
            let selected = preset == w.model_preset;
            let focused = selected && w.setup_focus == Focus::Preset;
            let start = self.rows.len();
            let mut row = self.row(focused);
            row.control(
                &format!("{} {label}", self.marker(selected)),
                if selected {
                    primary_dialog_button_style(p)
                } else {
                    p.text_style()
                },
                Some(Action::Preset(preset)),
            );
            self.rows.push(row);
            self.wrap(
                if self.ascii { 6 } else { 4 },
                preset.description(),
                p.muted_style(),
            );
            if focused {
                self.focus = start..self.rows.len();
            }
        }
        if let Some(primary) = w.primary_harness {
            self.role_profiles(catalog, w.model_preset, primary);
            self.difficulty_profiles(catalog, w.model_preset, primary);
            self.warning(&format!(
                "Applying onboarding resets model and effort for {} roles.",
                HARNESS_ROLE_INFOS.len()
            ));
            for warning in
                onboarding_catalog_warnings(catalog, primary, w.model_preset, w.uses_opencode())
            {
                self.warning(&warning);
            }
        } else if w.uses_opencode() {
            self.warning(DEEPSEEK_REGION_WARNING);
        }
    }

    fn tasks(&mut self, w: &OnboardingWizard) {
        use crate::harness_config::RefactorMinimum;

        let p = self.p;
        let count = w.active_count();
        let (limit, limit_description) = if w.max_active.is_none() {
            (
                format!("{count} (auto)"),
                "Use half the CPUs, rounded down (min 1).".to_owned(),
            )
        } else {
            let noun = if count == 1 { "task" } else { "tasks" };
            (
                count.to_string(),
                format!("Fixed limit of {count} active {noun}."),
            )
        };
        let subtask_description = match w.subtasks {
            RefactorMinimum::Disabled => "Skip automatic subtasks.".to_owned(),
            RefactorMinimum::Low => "Split all scored Auto Plans.".to_owned(),
            minimum => format!("Split scored Auto Plans rated {}.", minimum.threshold()),
        };
        let refactor_description = match w.refactor {
            RefactorMinimum::Disabled => "Skip Refactor.".to_owned(),
            RefactorMinimum::Low => "Run Refactor on all plans.".to_owned(),
            minimum => format!("Run Refactor on plans rated {}.", minimum.threshold()),
        };
        let options = [
            (
                Focus::MaxActive,
                "Max active tasks",
                "Tasks",
                limit.as_str(),
                limit_description.as_str(),
            ),
            (
                Focus::Review,
                "Minimum review impact",
                "Impact",
                w.minimum.label(),
                match w.minimum {
                    ReviewMinimum::Low => "Block on any finding.",
                    ReviewMinimum::Medium => "Block on Medium or High findings.",
                    ReviewMinimum::High => "Block on High findings only.",
                    ReviewMinimum::Disabled => "Tests proceed directly to Git.",
                },
            ),
            (
                Focus::Effort,
                "Review rework effort",
                "Effort",
                w.effort.label(),
                match w.effort {
                    ReviewReworkEffort::Same => "Reuse the original Implement effort.",
                    ReviewReworkEffort::Adaptive => "Raise effort as findings warrant.",
                    ReviewReworkEffort::AlwaysHigher => "Raise effort one level per repair.",
                },
            ),
            (
                Focus::Subtasks,
                "Minimum auto-subtask difficulty",
                "Subtasks",
                w.subtasks.threshold(),
                subtask_description.as_str(),
            ),
            (
                Focus::Refactor,
                "Minimum refactor difficulty",
                "Refactor",
                w.refactor.threshold(),
                refactor_description.as_str(),
            ),
        ];
        // Leave the two-column focus gutter and two spaces after the name.
        let description_start = |name: &str| 2 + display_width(name) + 2;
        let column = options
            .iter()
            .map(|(_, label, ..)| description_start(label))
            .max()
            .unwrap_or_default();
        let aligned = options
            .iter()
            .all(|(.., description)| column + display_width(description) <= self.width);
        for (index, (focus, label, short, value, description)) in options.into_iter().enumerate() {
            if index > 0 {
                self.rows.push(Row::default());
            }
            let start = self.rows.len();
            let disabled = !w.setup_focus_enabled(focus);
            let focused = focus == w.setup_focus && !disabled;
            let text_style = if disabled {
                p.muted_style()
            } else {
                p.text_style()
            };
            let description_width = display_width(description);
            let full_start = description_start(label);
            let (name, offset) = if aligned {
                (label, column)
            } else if full_start + description_width <= self.width {
                (label, full_start)
            } else {
                (short, description_start(short))
            };
            let mut heading = self.row(false);
            heading.push(name, text_style.add_modifier(Modifier::BOLD));
            if offset + description_width <= self.width {
                heading.pad(offset);
                heading.push(description, p.muted_style());
            }
            self.rows.push(heading);

            self.rows
                .push(self.task_controls(focus, value, focused, disabled));
            if focused {
                self.focus = start..self.rows.len()
            }
        }
    }

    fn task_controls(&self, focus: Focus, value: &str, focused: bool, disabled: bool) -> Row {
        let mut row = self.row(focused);
        let (prev, next) = match (focus, self.ascii) {
            (Focus::MaxActive, true) => ("[-]", "[+]"),
            (Focus::MaxActive, false) => ("[−]", "[+]"),
            (_, true) => ("[<]", "[>]"),
            _ => ("[‹]", "[›]"),
        };
        let (text, button) = if disabled {
            (self.p.muted_style(), self.p.muted_style())
        } else {
            (self.p.text_style(), primary_dialog_button_style(self.p))
        };
        let action = |key| (!disabled).then_some(Action::Setting(focus, key));

        // Reserve space for complete mouse targets before padding the value.
        let reset = "[Reset]";
        let next_width = display_width(next);
        let buttons_width = next_width + reset.len();
        let preferred_next = row.line.width() + 19;
        row.control(prev, button, action(KeyCode::Left));
        let gap = if preferred_next + buttons_width + 2 <= self.width {
            "  "
        } else if row.line.width() + display_width(value) + buttons_width + 2 <= self.width {
            " "
        } else {
            ""
        };
        row.push(gap, text);
        row.push(value, text);
        row.pad(preferred_next.min(self.width.saturating_sub(buttons_width + gap.len())));
        if row.line.width() + next_width <= self.width {
            row.control(next, button, action(KeyCode::Right));
            if row.line.width() + gap.len() + reset.len() <= self.width {
                row.push(gap, text);
                row.control(reset, text, action(KeyCode::Char(' ')));
            }
        }
        row
    }

    fn role_profiles(
        &mut self,
        catalog: &crate::harness_catalog::HarnessCatalog,
        preset: ModelPreset,
        primary: HarnessKind,
    ) {
        let p = self.p;
        self.heading("Role profiles");
        let groups = role_profile_groups(Some(catalog), preset, primary);
        let headers = ROLE_PROFILE_HEADERS;
        let indent = if self.width > 2 { PROFILE_INDENT } else { 0 };
        let role_width = role_profile_name_width(&groups);
        let wrapped_role_width = role_profile_wrapped_name_width(&groups);
        let max_model = role_profile_max_model_width(&groups);
        let max_effort = role_profile_max_effort_width(&groups);
        let header_value_width = display_width(headers[1]);
        let inline_value_width = header_value_width.max(max_model + 3 + max_effort);
        let stacked_value_width = header_value_width.max(max_model).max(max_effort);
        let inline_total = indent + role_width + PROFILE_GAP + inline_value_width;
        let effort_below_total = indent + role_width + PROFILE_GAP + stacked_value_width;
        let wrapped_total = indent + wrapped_role_width + PROFILE_GAP + stacked_value_width;
        let two_column_minimum = indent + wrapped_role_width + PROFILE_GAP + header_value_width;
        if self.width >= inline_total {
            self.role_profiles_table(
                &groups,
                headers,
                indent,
                role_width,
                inline_value_width,
                max_model,
                true,
                p,
            );
        } else if self.width >= effort_below_total {
            self.role_profiles_table(
                &groups,
                headers,
                indent,
                role_width,
                stacked_value_width,
                0,
                false,
                p,
            );
        } else if self.width >= wrapped_total {
            self.role_profiles_table(
                &groups,
                headers,
                indent,
                wrapped_role_width,
                stacked_value_width,
                0,
                false,
                p,
            );
        } else if self.width >= two_column_minimum {
            let value_width = self.width - indent - wrapped_role_width - PROFILE_GAP;
            self.role_profiles_table(
                &groups,
                headers,
                indent,
                wrapped_role_width,
                value_width,
                0,
                false,
                p,
            );
        } else {
            self.role_profiles_stacked(&groups, indent, p);
        }
    }

    fn push_role_profiles_divider(&mut self, indent: usize, rule_width: usize, p: ThemePalette) {
        let mut divider = Row::default();
        divider.pad(indent);
        if rule_width > 0 {
            let glyph = if self.ascii { "-" } else { "─" };
            divider.push(glyph.repeat(rule_width), p.muted_style());
        }
        self.rows.push(divider);
    }

    #[allow(clippy::too_many_arguments)]
    fn role_profiles_table(
        &mut self,
        groups: &[Vec<RoleProfileRow>],
        headers: [&str; 2],
        indent: usize,
        role_width: usize,
        value_width: usize,
        max_model: usize,
        inline_effort: bool,
        p: ThemePalette,
    ) {
        let value_x = indent + role_width + PROFILE_GAP;
        let divider_width =
            (role_width + PROFILE_GAP + value_width).min(self.width.saturating_sub(indent));
        let mut header = Row::default();
        header.pad(indent);
        header.push(headers[0], p.muted_style());
        header.pad(value_x);
        header.push(headers[1], p.muted_style());
        self.rows.push(header);
        for (group_index, group) in groups.iter().enumerate() {
            if group_index > 0 {
                self.push_role_profiles_divider(indent, divider_width, p);
            }
            for row in group {
                let role_lines = wrapped_profile_cell_lines(&row.name, role_width);
                let value_lines = if inline_effort {
                    vec![format!(
                        "{} / {}",
                        pad_display_width(&row.cell.model, max_model),
                        row.cell.effort
                    )]
                } else {
                    profile_cell_lines(&row.cell, value_width, false)
                };
                let height = role_lines.len().max(value_lines.len()).max(1);
                for line_index in 0..height {
                    let mut line = Row::default();
                    line.pad(indent);
                    if let Some(part) = role_lines.get(line_index) {
                        line.push(part.clone(), p.text_style());
                    }
                    line.pad(value_x);
                    if let Some(part) = value_lines.get(line_index) {
                        line.push(part.clone(), p.text_style());
                    }
                    self.rows.push(line);
                }
            }
        }
    }

    fn role_profiles_stacked(
        &mut self,
        groups: &[Vec<RoleProfileRow>],
        indent: usize,
        p: ThemePalette,
    ) {
        let width = self.width;
        let divider_width = width.saturating_sub(indent);
        for (group_index, group) in groups.iter().enumerate() {
            if group_index > 0 {
                self.push_role_profiles_divider(indent, divider_width, p);
            }
            for row in group {
                let role_width = width.saturating_sub(indent).max(1);
                for part in wrapped_profile_cell_lines(&row.name, role_width) {
                    let mut line = Row::default();
                    line.pad(indent);
                    line.push(part, p.text_style());
                    self.rows.push(line);
                }
                let value_indent = (indent + PROFILE_GAP).min(width.saturating_sub(1));
                let value_width = width.saturating_sub(value_indent).max(1);
                for part in profile_cell_lines(&row.cell, value_width, false) {
                    let mut line = Row::default();
                    line.pad(value_indent);
                    line.push(part, p.text_style());
                    self.rows.push(line);
                }
            }
        }
    }

    fn difficulty_profiles(
        &mut self,
        catalog: &crate::harness_catalog::HarnessCatalog,
        preset: ModelPreset,
        primary: HarnessKind,
    ) {
        let p = self.p;
        self.heading("Plan difficulty profiles");
        let rows = difficulty_profile_rows(Some(catalog), preset, primary, self.ascii);
        let headers = difficulty_role_headers();
        let indent = if self.width > 2 { PROFILE_INDENT } else { 0 };
        let available = self.width.saturating_sub(indent);
        let header_widths = headers.each_ref().map(|header| display_width(header));
        let minimums = [
            display_width("Difficulty"),
            header_widths[0],
            header_widths[1],
        ];
        let minimum_total = minimums[0] + minimums[1] + minimums[2] + 2 * PROFILE_GAP;
        if available < minimum_total {
            self.difficulty_profiles_stacked(&rows, &headers, indent, p);
            return;
        }

        let aligned_width = difficulty_range_width(&rows);
        let difficulty_desired = minimums[0].max(aligned_width);
        let difficulty_width = difficulty_desired.min(available - minimum_total + minimums[0]);
        let max_model: [usize; 2] = std::array::from_fn(|column| {
            rows.iter()
                .map(|row| display_width(&row.cells[column].model))
                .max()
                .unwrap_or_default()
        });
        let max_effort: [usize; 2] = std::array::from_fn(|column| {
            rows.iter()
                .map(|row| display_width(&row.cells[column].effort))
                .max()
                .unwrap_or_default()
        });
        let inline_widths: [usize; 2] = std::array::from_fn(|column| {
            header_widths[column].max(max_model[column] + 3 + max_effort[column])
        });
        let inline_total =
            difficulty_desired + 2 * PROFILE_GAP + inline_widths[0] + inline_widths[1];
        let impl_x = indent + difficulty_width + PROFILE_GAP;
        let mut header = Row::default();
        header.pad(indent);
        header.push("Difficulty", p.muted_style());

        if inline_total <= available {
            header.pad(impl_x);
            header.push(headers[0].clone(), p.muted_style());
            let review_x = impl_x + inline_widths[0] + PROFILE_GAP;
            header.pad(review_x);
            header.push(headers[1].clone(), p.muted_style());
            self.rows.push(header);
            for row in &rows {
                let mut line = Row::default();
                line.pad(indent);
                line.push(difficulty_label(row), p.text_style());
                line.pad(impl_x);
                line.push(
                    format!(
                        "{} / {}",
                        pad_display_width(&row.cells[0].model, max_model[0]),
                        row.cells[0].effort
                    ),
                    p.text_style(),
                );
                line.pad(review_x);
                line.push(
                    format!(
                        "{} / {}",
                        pad_display_width(&row.cells[1].model, max_model[1]),
                        row.cells[1].effort
                    ),
                    p.text_style(),
                );
                self.rows.push(line);
            }
            return;
        }

        let desired_widths: [usize; 2] = std::array::from_fn(|column| {
            header_widths[column]
                .max(max_model[column])
                .max(max_effort[column])
        });
        let role_available = available - difficulty_width - 2 * PROFILE_GAP;
        let role_widths = fit_profile_widths(
            desired_widths,
            [header_widths[0], header_widths[1]],
            role_available,
        );
        let review_x = impl_x + role_widths[0] + PROFILE_GAP;
        header.pad(impl_x);
        header.push(headers[0].clone(), p.muted_style());
        header.pad(review_x);
        header.push(headers[1].clone(), p.muted_style());
        self.rows.push(header);
        for row in &rows {
            let row_difficulty_lines = difficulty_lines(row, aligned_width, difficulty_width);
            let role_lines = [
                profile_cell_lines(&row.cells[0], role_widths[0], false),
                profile_cell_lines(&row.cells[1], role_widths[1], false),
            ];
            let height = row_difficulty_lines
                .len()
                .max(role_lines[0].len())
                .max(role_lines[1].len())
                .max(1);
            for line_index in 0..height {
                let mut line = Row::default();
                line.pad(indent);
                if let Some(part) = row_difficulty_lines.get(line_index) {
                    line.push(part.clone(), p.text_style());
                }
                line.pad(impl_x);
                if let Some(part) = role_lines[0].get(line_index) {
                    line.push(part.clone(), p.text_style());
                }
                line.pad(review_x);
                if let Some(part) = role_lines[1].get(line_index) {
                    line.push(part.clone(), p.text_style());
                }
                self.rows.push(line);
            }
        }
    }

    fn difficulty_profiles_stacked(
        &mut self,
        rows: &[DifficultyProfileRow],
        headers: &[String; 2],
        indent: usize,
        p: ThemePalette,
    ) {
        let width = self.width;
        let label_width = headers
            .iter()
            .map(|header| display_width(header))
            .max()
            .unwrap_or_default();
        let aligned_width = difficulty_range_width(rows);
        for row in rows {
            let difficulty_width = width.saturating_sub(indent).max(1);
            for part in difficulty_lines(row, aligned_width, difficulty_width) {
                let mut line = Row::default();
                line.pad(indent);
                line.push(part, p.text_style());
                self.rows.push(line);
            }
            let role_indent = (indent + 2).min(width.saturating_sub(1));
            let value_indent = role_indent + label_width + PROFILE_GAP;
            let same_line = width > value_indent;
            for (header, cell) in headers.iter().zip(&row.cells) {
                if same_line {
                    let value_width = width - value_indent;
                    for (line_index, part) in profile_cell_lines(cell, value_width, true)
                        .into_iter()
                        .enumerate()
                    {
                        let mut line = Row::default();
                        line.pad(role_indent);
                        if line_index == 0 {
                            line.push(header.clone(), p.muted_style());
                            line.pad(value_indent);
                        } else {
                            line.pad(value_indent);
                        }
                        line.push(part, p.text_style());
                        self.rows.push(line);
                    }
                } else {
                    let label_indent = role_indent;
                    let label_width = width.saturating_sub(label_indent).max(1);
                    for part in wrapped_profile_cell_lines(header, label_width) {
                        let mut line = Row::default();
                        line.pad(label_indent);
                        line.push(part, p.muted_style());
                        self.rows.push(line);
                    }
                    let value_indent = (label_indent + 2).min(width.saturating_sub(1));
                    let value_width = width.saturating_sub(value_indent).max(1);
                    for part in profile_cell_lines(cell, value_width, true) {
                        let mut line = Row::default();
                        line.pad(value_indent);
                        line.push(part, p.text_style());
                        self.rows.push(line);
                    }
                }
            }
        }
    }

    fn git_and_github(&mut self, w: &OnboardingWizard, app: &TuiApp) {
        struct ToggleRow<'a> {
            focus: Focus,
            label: &'a str,
            short_label: &'a str,
            value: &'a str,
            disabled: bool,
        }

        self.github_status_row(w, app);

        let value_col = if self.width < 56 {
            2 + display_width("Create local issues") + 2
        } else {
            2 + display_width("Create issues for local tasks") + 2
        };
        let on_off = |enabled| if enabled { "On" } else { "Off" };
        let destination = match w.pr_mode {
            GitHubPrMode::DirectApply => "Current branch",
            GitHubPrMode::PullRequest => "Pull request",
        };
        let effective_focus = w.effective_setup_focus();
        let active_focus = (w.step == OnboardingStep::GitHub).then_some(effective_focus);
        let issue_automation_disabled = !w.github_issue_automation_controls_enabled();

        let groups = [
            (
                "Delivery",
                [
                    ToggleRow {
                        focus: Focus::DeliveryDestination,
                        label: "Destination",
                        short_label: "Destination",
                        value: destination,
                        disabled: false,
                    },
                    ToggleRow {
                        focus: Focus::PushCurrentBranch,
                        label: "Push current branch",
                        short_label: "Push branch",
                        value: on_off(w.remote_push_after_task_delivery),
                        disabled: false,
                    },
                    ToggleRow {
                        focus: Focus::PrUiPreview,
                        label: "PR UI preview",
                        short_label: "PR UI preview",
                        value: on_off(w.pr_ui_preview),
                        disabled: false,
                    },
                ],
            ),
            (
                "GitHub",
                [
                    ToggleRow {
                        focus: Focus::GitHubEnabled,
                        label: "GitHub integration",
                        short_label: "GitHub sync",
                        value: on_off(w.github_enabled),
                        disabled: false,
                    },
                    ToggleRow {
                        focus: Focus::GitHubCreateForLocalTasks,
                        label: "Create issues for local tasks",
                        short_label: "Create local issues",
                        value: on_off(w.github_create_for_local_tasks),
                        disabled: issue_automation_disabled,
                    },
                    ToggleRow {
                        focus: Focus::GitHubClaimOnStart,
                        label: "Claim issues on start",
                        short_label: "Claim on start",
                        value: on_off(w.github_claim_on_start),
                        disabled: issue_automation_disabled,
                    },
                ],
            ),
        ];

        for (heading, rows) in groups {
            self.heading(heading);
            for row in rows {
                let focused = active_focus == Some(row.focus) && !row.disabled;
                self.git_github_toggle_row(
                    row.focus,
                    if self.width < 56 {
                        row.short_label
                    } else {
                        row.label
                    },
                    row.value,
                    value_col,
                    focused,
                    row.disabled,
                );
            }
        }

        let arrow = if self.ascii { "->" } else { "→" };
        // Fall back to the first control when equalizing heights from another tab.
        let description_focus = match effective_focus {
            Focus::DeliveryDestination
            | Focus::PushCurrentBranch
            | Focus::PrUiPreview
            | Focus::GitHubEnabled
            | Focus::GitHubCreateForLocalTasks
            | Focus::GitHubClaimOnStart => effective_focus,
            _ => Focus::DeliveryDestination,
        };
        let description = match description_focus {
            Focus::DeliveryDestination => match &w.github_pr_base_branch {
                Some(base) => format!(
                    "Choose Current branch or Pull request delivery (PR base branch: {base})."
                ),
                None => "Choose whether completed tasks apply to the current branch or open a pull request."
                    .to_owned(),
            },
            Focus::PushCurrentBranch => {
                if w.pr_mode == GitHubPrMode::PullRequest {
                    "Push after current-branch delivery. Pull requests always push their own branch."
                        .to_owned()
                } else {
                    "Push the current branch to its remote after local task delivery succeeds."
                        .to_owned()
                }
            }
            Focus::PrUiPreview => {
                if w.pr_mode == GitHubPrMode::DirectApply {
                    "Capture UI screenshots on the Git step whenever a task delivers via pull request."
                        .to_owned()
                } else {
                    "Capture UI screenshots on the Git step and attach them to GitHub pull requests."
                        .to_owned()
                }
            }
            Focus::GitHubEnabled => format!(
                "Enable GitHub issue tracking and PR hosting together. Customize repo and labels in Settings {arrow} Git & GitHub."
            ),
            Focus::GitHubCreateForLocalTasks => {
                "Automatically create and track GitHub issues for locally created plan_implement_review tasks."
                    .to_owned()
            }
            Focus::GitHubClaimOnStart => {
                "Verify open and unassigned status before starting, then assign GitHub issues to you."
                    .to_owned()
            }
            _ => unreachable!("description_focus is constrained to Git & GitHub controls"),
        };
        self.rows.push(Row::default());
        self.wrap(0, &description, self.p.muted_style());

        if let OnboardingGitHubProbe::Checked(report) = &w.github_probe {
            if w.github_enabled || w.pr_mode == GitHubPrMode::PullRequest {
                match &report.status {
                    GitHubReadinessStatus::Ready => {}
                    GitHubReadinessStatus::CliMissing => {
                        self.warning(
                            "Install GitHub CLI (gh) and run `gh auth login` to use GitHub features.",
                        );
                    }
                    GitHubReadinessStatus::NotAuthenticated { .. } => {
                        self.warning(
                            "Run `gh auth login` to authenticate GitHub CLI before syncing or opening PRs.",
                        );
                    }
                    GitHubReadinessStatus::NoGitHubRepo => {
                        self.warning(&format!(
                            "No GitHub origin remote detected. Set Repository in Settings {arrow} Git & GitHub."
                        ));
                    }
                    GitHubReadinessStatus::RepoInaccessible { detail } => {
                        self.warning(&format!("Cannot access GitHub repository: {detail}"));
                    }
                    GitHubReadinessStatus::Error { detail } => {
                        self.warning(&format!("GitHub readiness check failed: {detail}"));
                    }
                }
            }
            if w.pr_ui_preview && report.supports_pr_attach == Some(false) {
                let version = report.gh_version.as_deref().unwrap_or("unknown");
                self.warning(&format!(
                    "gh {version} does not support --attach; upgrade to v2.99.0+ for PR UI preview images (PRs fall back to text-only)."
                ));
            }
        }
        if w.has_workflow_delivery_override {
            self.warning(
                "Saved workflow delivery settings for plan_implement_review override this default.",
            );
        }
    }

    fn github_status_row(&mut self, w: &OnboardingWizard, app: &TuiApp) {
        let p = self.p;
        let sep = if self.ascii { " - " } else { " · " };
        let recheck_label = "[R Recheck]";
        let recheck_width = display_width(recheck_label);
        let (badge, badge_style, detail) = match &w.github_probe {
            OnboardingGitHubProbe::Pending => (
                format!(
                    "{} Checking GitHub CLI and repository...",
                    tui_running_status_icon(app.icon_mode, tui_running_status_frame())
                ),
                p.muted_style(),
                String::new(),
            ),
            OnboardingGitHubProbe::Checked(report) => match &report.status {
                GitHubReadinessStatus::Ready => {
                    let mut detail = match (&report.authenticated_user, &report.repo) {
                        (Some(user), Some(repo)) => format!("@{user}{sep}{}", repo.slug()),
                        (Some(user), None) => format!("@{user}"),
                        (None, Some(repo)) => repo.slug(),
                        (None, None) => String::new(),
                    };
                    if let Some(branch) = &report.default_branch {
                        let with_branch = if detail.is_empty() {
                            format!("(default: {branch})")
                        } else {
                            format!("{detail} (default: {branch})")
                        };
                        let prefix_width = display_width("GitHub  Ready  ");
                        if prefix_width + display_width(&with_branch) + 1 + recheck_width
                            <= self.width
                        {
                            detail = with_branch;
                        }
                    }
                    (
                        "Ready".to_owned(),
                        Style::default().fg(p.success).add_modifier(Modifier::BOLD),
                        detail,
                    )
                }
                GitHubReadinessStatus::CliMissing => (
                    "gh missing".to_owned(),
                    Style::default().fg(p.error).add_modifier(Modifier::BOLD),
                    "Install GitHub CLI (gh)".to_owned(),
                ),
                GitHubReadinessStatus::NotAuthenticated { .. } => (
                    "Sign in required".to_owned(),
                    Style::default().fg(p.warning).add_modifier(Modifier::BOLD),
                    "Run gh auth login".to_owned(),
                ),
                GitHubReadinessStatus::NoGitHubRepo => {
                    let label = match &report.authenticated_user {
                        Some(user) => format!("@{user}{sep}No GitHub origin"),
                        None => "No GitHub origin".to_owned(),
                    };
                    (label, Style::default().fg(p.warning), String::new())
                }
                GitHubReadinessStatus::RepoInaccessible { detail } => (
                    "Repo inaccessible".to_owned(),
                    Style::default().fg(p.warning).add_modifier(Modifier::BOLD),
                    detail.clone(),
                ),
                GitHubReadinessStatus::Error { detail } => (
                    "Check failed".to_owned(),
                    Style::default().fg(p.warning).add_modifier(Modifier::BOLD),
                    detail.clone(),
                ),
            },
        };

        let recheck_action =
            (!w.test_run_pending && w.editing_command.is_none()).then_some(Action::RecheckGitHub);
        let recheck_style = if recheck_action.is_some() {
            primary_dialog_button_style(p)
        } else {
            p.muted_style()
        };
        let prefix = "GitHub  ";
        let left_budget = self.width.saturating_sub(recheck_width + 1);
        if self.width >= 44 && display_width(prefix) + display_width(&badge) <= left_budget {
            let mut row = Row::default();
            row.push(prefix, p.text_style().add_modifier(Modifier::BOLD));
            row.push(badge, badge_style);
            if !detail.is_empty() {
                let remaining = left_budget.saturating_sub(row.line.width() + 2);
                if remaining >= 4 {
                    row.push("  ", p.muted_style());
                    let shown = if display_width(&detail) <= remaining {
                        detail
                    } else {
                        self.truncate(&detail, remaining)
                    };
                    row.push(shown, p.muted_style());
                }
            }
            row.pad(self.width.saturating_sub(recheck_width));
            row.control(recheck_label, recheck_style, recheck_action);
            self.rows.push(row);
        } else {
            let mut row = Row::default();
            if display_width(prefix) + display_width(&badge) + 1 + recheck_width <= self.width {
                row.push(prefix, p.text_style().add_modifier(Modifier::BOLD));
                row.push(badge, badge_style);
                row.pad(self.width.saturating_sub(recheck_width));
                row.control(recheck_label, recheck_style, recheck_action);
                self.rows.push(row);
            } else {
                let badge_budget = self.width.saturating_sub(display_width(prefix));
                row.push(prefix, p.text_style().add_modifier(Modifier::BOLD));
                let shown_badge = if display_width(&badge) <= badge_budget {
                    badge
                } else if badge_budget > 0 {
                    self.truncate(&badge, badge_budget)
                } else {
                    String::new()
                };
                if !shown_badge.is_empty() {
                    row.push(shown_badge, badge_style);
                }
                self.rows.push(row);
                if self.width >= recheck_width {
                    let mut btn = Row::default();
                    btn.pad(2.min(self.width.saturating_sub(recheck_width)));
                    btn.control(recheck_label, recheck_style, recheck_action);
                    self.rows.push(btn);
                }
            }
            if !detail.is_empty() {
                self.wrap(2, &detail, p.muted_style());
            }
        }
    }

    fn git_github_toggle_row(
        &mut self,
        focus: Focus,
        label_text: &str,
        value: &str,
        value_col: usize,
        focused: bool,
        disabled: bool,
    ) {
        let p = self.p;
        let start = self.rows.len();
        let (prev, next) = if self.ascii {
            ("[<]", "[>]")
        } else {
            ("[‹]", "[›]")
        };
        let (text_style, button_style) = if disabled {
            (p.muted_style(), p.muted_style())
        } else {
            (p.text_style(), primary_dialog_button_style(p))
        };
        let focus_action = (!disabled).then_some(Action::FocusSetting(focus));
        let toggle_action = |key| (!disabled).then_some(Action::Setting(focus, key));
        let push_controls = |row: &mut Row| {
            row.control(prev, button_style, toggle_action(KeyCode::Left));
            row.push(" ", text_style);
            row.control(value, text_style, toggle_action(KeyCode::Char(' ')));
            row.push(" ", text_style);
            row.control(next, button_style, toggle_action(KeyCode::Right));
        };
        let control_width =
            display_width(prev) + 1 + display_width(value) + 1 + display_width(next);

        let mut row = self.row(focused);
        row.control(label_text, text_style, focus_action);
        let inline_col = value_col.max(row.line.width() + 1);
        if inline_col + control_width <= self.width {
            row.pad(inline_col);
            push_controls(&mut row);
            self.rows.push(row);
        } else if row.line.width() + 1 + control_width <= self.width {
            row.push(" ", text_style);
            push_controls(&mut row);
            self.rows.push(row);
        } else {
            self.rows.push(row);
            let mut value_row = Row {
                focused,
                ..Row::default()
            };
            value_row.pad(2);
            push_controls(&mut value_row);
            self.rows.push(value_row);
        }
        if focused {
            self.focus = start..self.rows.len();
        }
    }

    fn git_github_summary(&self, w: &OnboardingWizard) -> String {
        let sep = if self.ascii { ", " } else { " · " };
        let mut parts = Vec::new();
        match w.pr_mode {
            GitHubPrMode::DirectApply => {
                if w.remote_push_after_task_delivery {
                    parts.push("Current branch (push)");
                } else {
                    parts.push("Current branch (no push)");
                }
            }
            GitHubPrMode::PullRequest => {
                parts.push("Pull request");
                if w.pr_ui_preview {
                    parts.push("PR UI preview");
                }
            }
        }
        parts.push(if w.github_enabled {
            "GitHub On"
        } else {
            "GitHub Off"
        });
        parts.join(sep)
    }

    fn tests(&mut self, w: &OnboardingWizard, app: &TuiApp, commands: &[String]) {
        let p = self.p;
        if !self.rows.is_empty() {
            self.rows.push(Row::default());
        }
        let delivery_summary = self.git_github_summary(w);
        if w.project_setup_only {
            self.wrap(0, &delivery_summary, primary_dialog_button_style(p));
        } else if let Some(primary) = w.primary_harness {
            self.wrap(
                0,
                &format!(
                    "Primary {}  |  {}  |  {:?}  |  {delivery_summary}",
                    primary.display_name(),
                    w.automation.label(),
                    w.model_preset
                ),
                primary_dialog_button_style(p),
            );
        }
        let d = &w.detection_result;
        let indent = if d.environment_setup.is_some() {
            13
        } else {
            10
        };
        let mut defaults = onboarding_detection_defaults_status(w);
        if w.detection_pending {
            defaults = format!(
                "{} {defaults}",
                tui_running_status_icon(app.icon_mode, tui_running_status_frame())
            );
        }
        let environment = d
            .environment_setup
            .as_ref()
            .map(|s| s.display_label().to_string())
            .unwrap_or_default();
        for (label, value) in [
            ("Project", &d.project_type_label),
            ("Defaults", &defaults),
            ("Source", &d.source),
            ("Environment", &environment),
            ("Reason", &d.rationale),
        ] {
            if value.trim().is_empty() {
                continue;
            }
            if self.width < indent + 8 {
                self.wrap(0, label, p.muted_style());
                self.wrap(2, value, p.text_style());
                continue;
            }
            for (i, part) in wrap_display_columns(value, self.width - indent)
                .into_iter()
                .enumerate()
            {
                let mut row = Row::default();
                if i == 0 {
                    row.push(label, p.muted_style())
                }
                row.pad(indent);
                row.push(part, p.text_style());
                self.rows.push(row)
            }
        }
        if let Some(message) = &w.detection_warning {
            self.warning(message)
        }

        self.heading("Test Commands");
        if commands.is_empty() {
            self.wrap(
                2,
                if w.command_source == CommandSource::Omitted {
                    "Existing tests will be preserved unless you edit this list."
                } else {
                    "No commands configured"
                },
                p.muted_style(),
            );
        }
        for (i, text) in commands.iter().enumerate() {
            let start = self.rows.len();
            let selected = i == w.selected_command && !w.busy();
            let editing = selected && w.editing_command.is_some();
            let status = w
                .test_commands
                .get(i)
                .and_then(|cmd| onboarding_command_status(w, i, cmd));
            let (icon, style) = app.onboarding_command_status_icon(if editing {
                OnboardingCommandStatus::NotStarted
            } else {
                status.unwrap_or(OnboardingCommandStatus::NotStarted)
            });
            let indent = if self.width > 6 { 4 } else { 0 };
            for (j, part) in
                command_parts(text, self.width.saturating_sub(indent).max(1)).enumerate()
            {
                let mut row = if j == 0 && indent > 0 {
                    self.row(selected)
                } else {
                    Row {
                        focused: selected,
                        ..Row::default()
                    }
                };
                if j == 0 && indent > 0 {
                    row.push(icon, style)
                }
                row.pad(indent);
                row.control(
                    part,
                    if w.detection_pending {
                        p.muted_style()
                    } else {
                        p.text_style()
                    },
                    (!w.busy() && w.editing_command.is_none()).then_some(Action::Command(i)),
                );
                self.rows.push(row);
            }
            if selected {
                self.focus = start..self.rows.len()
            }
            if !editing && status == Some(OnboardingCommandStatus::Failed) {
                let detail = w
                    .failure_detail
                    .as_ref()
                    .filter(|(index, _)| *index == i)
                    .map(|(_, s)| s.clone())
                    .or_else(|| {
                        w.last_test_result
                            .as_ref()?
                            .commands
                            .get(i)
                            .and_then(failure_detail)
                    });
                if let Some(detail) = detail {
                    self.wrap(4, &detail, Style::default().fg(p.error))
                }
            }
            self.commands.push(start..self.rows.len());
        }
    }
}

fn command_parts(mut text: &str, width: usize) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        if text.is_empty() {
            return None;
        }
        let mut cols = 0;
        let mut end = 0;
        for (i, ch) in text.char_indices() {
            cols += char_display_width(ch);
            if cols > width && i > 0 {
                break;
            }
            end = i + ch.len_utf8();
        }
        let (part, rest) = text.split_at(end);
        text = rest;
        Some(part)
    })
}

const DEEPSEEK_REGION_WARNING: &str = "OpenCode Go DeepSeek Flash requires Global in the OpenCode workspace privacy region settings. Forgra leaves workspace privacy settings unchanged.";

fn onboarding_catalog_warnings(
    catalog: &crate::harness_catalog::HarnessCatalog,
    primary: HarnessKind,
    preset: ModelPreset,
    opencode_enabled: bool,
) -> Vec<String> {
    use std::collections::BTreeSet;
    let mut warnings = BTreeSet::new();
    let harness = primary.real_kind();
    let raw = catalog.harnesses.get(&harness);
    let static_catalog = crate::harness_catalog::HarnessCatalog::with_static_fallbacks();
    let static_entry = static_catalog.harnesses.get(&harness);
    let usable = raw.is_some_and(|entry| {
        if entry.models.is_empty() {
            return false;
        }
        // Static fallback entries are never proof of provider access.
        let Some(static_entry) = static_entry else {
            return true;
        };
        !(entry.models == static_entry.models
            && entry.antigravity_model_labels == static_entry.antigravity_model_labels)
    });
    if harness == HarnessKind::Copilot
        && crate::harness_config::onboarding_roles().any(|info| {
            crate::harness_config::copilot_selection(catalog, preset, info.role).is_none()
        })
    {
        warnings.insert("Copilot needs a ranked model pair with supported efforts. Select missing models in Settings before running tasks.".to_owned());
    }
    if usable {
        let entry = raw.expect("usable catalog has an entry");
        let mut seen = BTreeSet::new();
        for info in crate::harness_config::onboarding_roles() {
            let Some((model, effort)) =
                crate::harness_config::onboarding_selection(primary, preset, info.role)
            else {
                continue;
            };
            if !seen.insert((model, effort)) {
                continue;
            }
            let found = entry.models.iter().find(|candidate| {
                candidate.value == model
                    || (harness == HarnessKind::Antigravity
                        && crate::harness_catalog::antigravity::model_family(&candidate.value)
                            == crate::harness_catalog::antigravity::model_family(model))
            });
            let Some(found) = found else {
                warnings.insert(format!(
                    "Preset model '{model}' is not advertised in the cached {} catalog; verify provider access.",
                    primary.display_name()
                ));
                continue;
            };
            let requested_supported = found
                .efforts
                .iter()
                .any(|known| known.eq_ignore_ascii_case(effort));
            if !found.efforts.is_empty() && !requested_supported {
                warnings.insert(format!(
                    "Preset effort '{effort}' is not offered for model '{}' in the cached {} catalog (offered: {}).",
                    found.value,
                    primary.display_name(),
                    found.efforts.join(", ")
                ));
            } else if found.efforts.is_empty() {
                let probed = matches!(harness, HarnessKind::OpenCode | HarnessKind::Muse)
                    && entry
                        .discovered_effort_models
                        .iter()
                        .any(|probed| probed == &found.value || probed == model);
                if probed {
                    warnings.insert(format!(
                        "Model '{}' was confirmed with no effort variants (Default only); preset effort '{effort}' is unavailable. Change it in Settings before launch.",
                        found.value
                    ));
                } else if harness != HarnessKind::Codex {
                    warnings.insert(format!(
                        "Model '{}' has not been probed for effort variants yet; preset effort '{effort}' is unverified.",
                        found.value
                    ));
                }
            }
        }
    }
    if opencode_enabled || harness == HarnessKind::OpenCode {
        warnings.insert(DEEPSEEK_REGION_WARNING.to_owned());
    }
    warnings.into_iter().collect()
}

pub(super) fn failure_detail(result: &TestCommandResult) -> Option<String> {
    first_output_line(&result.stderr)
        .or_else(|| first_output_line(&result.stdout))
        .map(|s| truncate_for_prompt(s, 160))
        .or_else(|| result.status_code.map(|code| format!("Exit status {code}")))
}

fn feedback(w: &OnboardingWizard) -> Option<String> {
    if w.editing_command.is_some() {
        return w.edit_error.clone();
    }
    if w.step != OnboardingStep::Tests {
        return (!w.project_setup_only
            && w.step != OnboardingStep::Harnesses
            && !w.enabled_primary_harness_exists())
        .then(|| "Back to Harnesses to enable a primary harness.".into());
    }
    if w.detection_pending {
        return Some("[Detecting]".into());
    }
    if w.test_run_pending {
        return Some(match w.test_run_phase {
            Some(OnboardingTestRunPhase::CargoTestFallback) => {
                "nextest unavailable, retrying tests with cargo test...".into()
            }
            Some(OnboardingTestRunPhase::HarnessRepair) => format!(
                "asking {} to revise tests and retrying once...",
                w.primary_harness
                    .map(|h| h.display_name())
                    .unwrap_or("primary harness")
            ),
            _ => "running test commands before saving onboarding...".into(),
        });
    }
    w.test_run_error
        .clone()
        .or_else(|| w.last_test_result.as_ref().map(|r| r.summary.clone()))
}

fn inline_test_stop(w: &OnboardingWizard) -> bool {
    w.step == OnboardingStep::Tests
        && w.test_run_pending
        && !w.detection_pending
        && w.editing_command.is_none()
}

fn test_run_status_row(message: &str, width: usize, p: ThemePalette) -> Row {
    const STOP: &str = "[S Stop]";
    const GAP: usize = 1;
    const MIN_TRUNCATED_MESSAGE: usize = 4;
    let stop_width = display_width(STOP);
    let style = primary_dialog_button_style(p);
    let available = width.saturating_sub(stop_width + GAP);
    let visible = if display_width(message) <= available {
        message.to_owned()
    } else if available >= MIN_TRUNCATED_MESSAGE {
        truncate_display_width(message, available)
    } else {
        String::new()
    };
    let mut row = Row::default();
    if !visible.is_empty() {
        row.push(visible, style);
    }
    row.pad(width.saturating_sub(stop_width));
    row.control(STOP, style, Some(Action::Key(KeyCode::Char('s'))));
    row
}

fn footer(w: &OnboardingWizard, width: usize, p: ThemePalette, owner: bool) -> Vec<Row> {
    if inline_test_stop(w) {
        return Vec::new();
    }
    use KeyCode::*;
    let mut left = Row::default();
    let mut right = Row::default();
    let button = |row: &mut Row, label: &str, key, enabled: bool, primary: bool| {
        if row.line.width() > 0 {
            row.push(" ", p.muted_style())
        }
        let style = if !enabled {
            p.muted_style()
        } else if primary {
            primary_dialog_button_style(p)
        } else {
            p.text_style()
        };
        row.control(label, style, enabled.then_some(Action::Key(key)));
    };
    let small = width < 42;
    let first_step = w.steps()[0];
    let can_advance = w.project_setup_only || w.enabled_primary_harness_exists();
    if w.step != OnboardingStep::Tests {
        if w.detection_pending {
            button(&mut left, "[S Stop]", Char('s'), true, true);
        } else if w.step == OnboardingStep::GitHub {
            left.push(
                if width < 46 {
                    "Arrows Move/Toggle  R Recheck"
                } else {
                    "Up/Down Focus  Space/Arrows Toggle  R Recheck"
                },
                p.muted_style(),
            );
        } else {
            left.push(
                if small {
                    match w.setup_focus {
                        Focus::Harnesses => "Arrows  Space Toggle  P Primary",
                        Focus::Automation => "Arrows Change",
                        Focus::Preset => "Arrows Change  Space Balance",
                        _ => "Tab Focus  Arrows Change  Space Reset",
                    }
                } else {
                    match w.setup_focus {
                        Focus::Harnesses => "Tab Focus  Arrows Move  Space Toggle  P Primary",
                        Focus::Automation => "Arrows Change  N Next",
                        Focus::Preset => "Arrows Change  Space Balance  N Next",
                        _ => "Tab Focus  Arrows Change  Space Reset",
                    }
                },
                p.muted_style(),
            );
        }
        if w.step != first_step {
            button(&mut right, "[Back]", Backspace, true, false);
        }
        button(
            &mut right,
            if width < 70 { "[Next]" } else { "[Enter Next]" },
            Enter,
            can_advance,
            true,
        );
    } else if w.editing_command.is_some() {
        button(&mut left, "[Esc Cancel]", Esc, true, false);
        button(&mut right, "[Enter Accept]", Enter, true, true);
    } else {
        if w.busy() {
            button(&mut left, "[S Stop]", Char('s'), true, true)
        } else {
            let any = !w.test_commands.is_empty();
            button(
                &mut left,
                if small { "[Edit]" } else { "[E Edit]" },
                Char('e'),
                any,
                false,
            );
            button(
                &mut left,
                if small { "[Add]" } else { "[A Add]" },
                Char('a'),
                true,
                false,
            );
            button(
                &mut left,
                if small { "[Remove]" } else { "[D Remove]" },
                Delete,
                any,
                false,
            );
        }
        if !w.test_run_pending {
            if w.step != first_step {
                button(
                    &mut right,
                    if small { "[Back]" } else { "[Backspace Back]" },
                    Backspace,
                    true,
                    false,
                );
            }
            let save = if small {
                "[Save]"
            } else if w.test_commands.is_empty() {
                "[Enter Save setup]"
            } else {
                "[Enter Run tests & save]"
            };
            button(&mut right, save, Enter, owner && w.apply_enabled(), true);
        }
    }
    let setup = w.step != OnboardingStep::Tests;
    if setup && width < 36 {
        if w.detection_pending && width < 22 {
            let mut compact = Row::default();
            button(&mut compact, "[S]", Char('s'), true, false);
            if w.step != first_step {
                button(&mut compact, "[<]", Backspace, true, false);
            } else {
                compact.pad(7);
            }
            button(&mut compact, "[>]", Enter, can_advance, true);
            return vec![compact];
        }
        if !w.detection_pending {
            left = Row::default();
        }
    }
    let offset = width.saturating_sub(right.line.width());
    let mut rows = vec![];
    let split = if setup {
        (36..70).contains(&width)
    } else {
        right.line.width() > 0 && left.line.width() + 3 > offset
    };
    if split {
        rows.push(std::mem::take(&mut left))
    }
    left.pad(offset);
    left.line.spans.extend(right.line.spans);
    for (cols, action) in right.controls {
        left.controls
            .push((cols.start + offset..cols.end + offset, action))
    }
    rows.push(left);
    rows
}

impl TuiApp {
    pub(in crate::tui) fn render_onboarding(&mut self, frame: &mut Frame<'_>, area: Rect) {
        self.layout.onboarding_actions.clear();
        self.layout.onboarding_body_hit = None;
        let Some(w) = self.onboarding.as_ref() else {
            return;
        };
        let p = self.palette;
        let owner = self.owns_workspace();
        let ascii = self.icon_mode == IconMode::Ascii;
        let mut commands = Vec::new();
        if w.step == OnboardingStep::Tests {
            commands.extend(w.test_commands.iter().map(|c| command_line(c)));
            if let Some(draft) = &w.editing_command {
                let text = format!("{draft}{}", if ascii { "|" } else { "▏" });
                if let Some(row) = commands.get_mut(w.selected_command) {
                    *row = text
                } else {
                    commands.push(text)
                }
            }
        }
        let longest = commands
            .iter()
            .map(|s| display_width(s))
            .max()
            .unwrap_or_default();
        let outer = if area.width >= 90 { 4 } else { 0 };
        let requested_popup_width = (longest + 10).clamp(100, 65535) as u16;
        let desired_popup_width = if !w.project_setup_only && w.step != OnboardingStep::Tests {
            match w.primary_harness {
                Some(primary) => requested_popup_width.max(role_profiles_popup_width(
                    Some(&self.model_catalog),
                    w.model_preset,
                    primary,
                )),
                None => requested_popup_width,
            }
        } else {
            requested_popup_width
        };
        let popup_width = area.width.saturating_sub(outer).min(desired_popup_width);
        let inset = if popup_width >= 90 {
            3
        } else if popup_width >= 60 {
            2
        } else {
            1
        };
        let width = usize::from(popup_width.saturating_sub(2 * inset));
        if width == 0 || area.height < 3 {
            return;
        }
        let build_body = |step| {
            let mut body = Body {
                width,
                ascii,
                p,
                rows: vec![],
                focus: 0..0,
                commands: vec![],
            };
            match w.git {
                OnboardingGit::Unavailable => {
                    body.warning(
                        "Git is unavailable. Install Git or add it to PATH, then restart Forgra.",
                    );
                }
                OnboardingGit::NoRepository => {
                    body.warning("No usable Git repository detected. Open Forgra inside a Git repository to run workflows.");
                }
                _ => {}
            }
            if !owner {
                body.warning("Saving requires workspace ownership. Esc dismisses onboarding for this session.")
            }
            match step {
                OnboardingStep::Harnesses => body.harnesses(w, self),
                OnboardingStep::Automation => body.automation(w),
                OnboardingStep::Models => body.models(w, &self.model_catalog),
                OnboardingStep::Tasks => body.tasks(w),
                OnboardingStep::GitHub => body.git_and_github(w, self),
                OnboardingStep::Tests => body.tests(w, self, &commands),
            }
            body
        };
        let body = build_body(w.step);
        let mut rows = body.rows.len();
        if !w.project_setup_only && w.step != OnboardingStep::Tests {
            for step in OnboardingStep::ALL {
                if step != w.step && step != OnboardingStep::Tests {
                    rows = rows.max(build_body(step).rows.len());
                }
            }
        }
        let mut footer = footer(w, width, p, owner);
        let mut status = feedback(w);
        let inline_stop = inline_test_stop(w);
        let height = usize::from(area.height) - if area.height >= 34 { 4 } else { 0 };
        // Reserve both borders and one body row before allocating chrome.
        let mut spare = height - 3;
        let header = usize::from(spare > 0);
        spare -= header;
        if spare == 1
            && footer.len() == 2
            && (w.step != OnboardingStep::Tests || (!w.busy() && w.editing_command.is_none()))
        {
            footer.remove(0);
        }
        footer.truncate(spare);
        spare -= footer.len();
        if spare == 0 {
            if w.step != OnboardingStep::Tests
                && status.is_some()
                && let Some(row) = footer.last_mut()
            {
                *row = Row::default();
                row.control(
                    "[Back]",
                    p.text_style(),
                    Some(Action::Key(KeyCode::Backspace)),
                );
                row.push(
                    if width < 17 {
                        " No main"
                    } else {
                        " No primary"
                    },
                    Style::default().fg(p.warning),
                );
            }
            status = None
        }
        spare -= usize::from(status.is_some());
        let spacing = spare.saturating_add(1).saturating_sub(rows);
        let gap = usize::from(spacing >= 2);
        let edge = usize::from(spacing >= 4);
        let visible = rows.min(spare + 1 - 2 * (gap + edge));
        let max_scroll = body.rows.len().saturating_sub(visible);
        let h = (2
            + 2 * (gap + edge)
            + visible
            + header
            + footer.len()
            + usize::from(status.is_some())) as u16;
        let popup = Rect::new(
            area.x + (area.width - popup_width) / 2,
            area.y + (area.height - h) / 2,
            popup_width,
            h,
        );
        let line = |y| Rect::new(popup.x + inset, y, width as u16, 1);
        let top = popup.y + 1 + edge as u16;
        let mut body_area = line(top + (header + gap) as u16);
        body_area.height = visible as u16;
        let w = self.onboarding.as_mut().unwrap();
        let resized = match w.last_area.replace(area) {
            Some(old) => old != area,
            None => w.step != OnboardingStep::Tests,
        };
        let target = w.reveal_command.take().or_else(|| {
            if resized && w.test_run_pending {
                w.test_run_command_statuses
                    .iter()
                    .position(|s| *s == OnboardingCommandStatus::Running)
            } else {
                None
            }
        });
        if target.is_some() || w.reveal_focus || resized {
            let range = target
                .and_then(|i| body.commands.get(i))
                .unwrap_or(&body.focus);
            if !range.is_empty() {
                let start = if w.editing_command.is_some() || w.step == OnboardingStep::Tasks {
                    range.start.max(range.end.saturating_sub(visible))
                } else {
                    range.start
                };
                w.body_scroll = w.body_scroll.clamp(
                    range.end.min(start + visible).saturating_sub(visible),
                    start,
                );
            }
        }
        w.reveal_focus = false;
        w.clamp_body_scroll(max_scroll);
        let scroll = w.body_scroll;
        render_dialog_backdrop(frame, area, popup, p, self.icon_mode, None);
        clear_surface(frame, popup, p);
        frame.render_widget(
            panel_block(" Onboarding ", p).title_style(primary_dialog_button_style(p)),
            popup,
        );
        let hits = &mut self.layout.onboarding_actions;
        if w.editing_command.is_none() {
            let label = if !owner {
                "Esc Dismiss"
            } else {
                "Esc Skip setup"
            };
            let label = if popup_width < 30 { "Esc" } else { label };
            if popup_width >= label.len() as u16 + 15 {
                let rect = Rect::new(
                    popup.right() - 2 - label.len() as u16,
                    popup.y,
                    label.len() as u16,
                    1,
                );
                frame.render_widget(Paragraph::new(label).style(p.muted_style()), rect);
                hits.push((rect, Action::Key(KeyCode::Esc)));
            }
        }
        if header > 0 {
            let mut row = Row::default();
            let count = (max_scroll > 0)
                .then(|| format!("{}-{}/{}", scroll + 1, scroll + visible, body.rows.len()));
            let tab_width = match &count {
                Some(count) if width > count.len() + 2 => width - count.len() - 2,
                _ => width,
            };
            let steps = w.steps();
            let n = steps.len();
            let gaps = n.saturating_sub(1);
            let full = steps
                .iter()
                .map(|step| step.label().len() + 2)
                .sum::<usize>();
            let active_only = n + 1 + w.step.label().len();
            let gap = if tab_width >= full + 2 * gaps
                || (tab_width < full + gaps && tab_width >= active_only + 2 * gaps)
            {
                "  "
            } else if tab_width >= n + gaps {
                " "
            } else {
                ""
            };
            let available = tab_width.saturating_sub(gaps * gap.len());
            for (index, &step) in steps.iter().enumerate() {
                if index > 0 {
                    row.push(gap, p.muted_style());
                }
                let active = step == w.step;
                let mut label = (index + 1).to_string();
                if available >= full || (active && available >= n + 1 + step.label().len()) {
                    label.push(' ');
                    label.push_str(step.label());
                }
                row.control(
                    &label,
                    if active {
                        primary_dialog_button_style(p)
                    } else {
                        p.muted_style()
                    },
                    (!active && w.can_select(step)).then_some(Action::SelectTab(step)),
                );
            }
            if let Some(count) = count
                && row.line.width() + count.len() < width
            {
                row.pad(width - count.len());
                row.push(count, p.muted_style());
            }
            row.draw(frame, line(top), p, hits);
        }
        for (i, row) in body.rows.into_iter().skip(scroll).take(visible).enumerate() {
            row.draw(frame, line(body_area.y + i as u16), p, hits);
        }
        let mut y = body_area.bottom() + gap as u16;
        if let Some(message) = status {
            if inline_stop {
                test_run_status_row(&message, width, p).draw(frame, line(y), p, hits);
            } else {
                let style = if w.busy() {
                    primary_dialog_button_style(p)
                } else {
                    Style::default().fg(p.warning)
                };
                frame.render_widget(Paragraph::new(message).style(style), line(y));
            }
            y += 1;
        }
        for row in footer {
            row.draw(frame, line(y), p, hits);
            y += 1
        }
        self.layout.onboarding_body_hit = Some(OnboardingBodyHit {
            body_area,
            viewport_height: body_area.height,
            max_scroll,
        });
    }
}
