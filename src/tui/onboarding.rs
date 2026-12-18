use super::*;

use crate::harness_config::ForgraConfig;
use crate::harness_config::ReviewReworkEffort;
use crate::task_tests::{
    DEFAULT_TEST_TIMEOUT, TestCommandProgress, TestFailurePolicy, TestRunOptions, run_test_commands,
};
use crate::workflows::types::ReviewImpact;
use crate::workflows::types::TestCommandResult;
use time::format_description::well_known::Rfc3339;

const PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID: &str = "plan_implement_review";
const ASK_WORKFLOW_ID: &str = "ask";
const TESTS_STEP_ID: &str = "tests";
const ONBOARDING_DETECTION_STEP_ID: &str = "onboarding_project_detection";
const ONBOARDING_REPAIR_STEP_ID: &str = "onboarding_test_command_repair";
const ONBOARDING_DETECTION_TIMEOUT: Duration = Duration::ZERO;
const ONBOARDING_VISIBLE_WORKFLOWS: [&str; 2] =
    [ASK_WORKFLOW_ID, PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID];
const ONBOARDING_DIALOG_MARGIN: u16 = 4;
const ONBOARDING_CONTENT_HORIZONTAL_INSET: u16 = 2;
const ONBOARDING_CONTENT_VERTICAL_INSET: u16 = 1;
const ONBOARDING_HEADER_HEIGHT: u16 = 1;
const ONBOARDING_FOOTER_HEIGHT: u16 = 1;
const ONBOARDING_SEPARATOR_ROWS: u16 = 2;
const ONBOARDING_TITLE: &str = "Onboarding";
const ONBOARDING_REASON_WRAP_COLUMNS: usize = 88;
const ONBOARDING_TEST_RUN_STOPPED_MESSAGE: &str = "test run stopped";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OnboardingStep {
    Setup,
    Tests,
}

impl OnboardingStep {
    fn next(self) -> Self {
        match self {
            Self::Setup => Self::Tests,
            Self::Tests => Self::Tests,
        }
    }

    fn previous(self) -> Self {
        match self {
            Self::Setup => Self::Setup,
            Self::Tests => Self::Setup,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Setup => "Setup",
            Self::Tests => "Project Tests",
        }
    }

    fn ordinal(self) -> u8 {
        match self {
            Self::Setup => 1,
            Self::Tests => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum OnboardingSetupFocus {
    #[default]
    Automation,
    Harnesses,
    OpenCodeModel,
    MaxActive,
    Review,
    Effort,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OnboardingGit {
    Pending,
    Unavailable,
    NoRepository,
    Ready,
}

impl OnboardingGit {
    fn check(base: &Utf8Path) -> Self {
        Self::from_checks(crate::doctor::git_available(), || {
            matches!(crate::git::GitRepo::discover(base), Ok(Some(_)))
        })
    }

    fn from_checks(available: bool, repository: impl FnOnce() -> bool) -> Self {
        if !available {
            Self::Unavailable
        } else if repository() {
            Self::Ready
        } else {
            Self::NoRepository
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum OnboardingAutomationChoice {
    Manual,
    #[default]
    SemiAuto,
    Auto,
}

impl OnboardingAutomationChoice {
    #[cfg(all(test, feature = "tui-harness-tests"))]
    pub(super) fn id(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::SemiAuto => "semi-auto",
            Self::Auto => "auto",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Manual => "Manual",
            Self::SemiAuto => "Semi-auto",
            Self::Auto => "Full Access",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Self::Manual => "Best for first tasks or sensitive repos; review every step.",
            Self::SemiAuto => {
                "Native Auto can act outside the workspace. Antigravity may edit other repositories."
            }
            Self::Auto => "Best for trusted tasks in disposable branches; let agents proceed.",
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Manual => Self::SemiAuto,
            Self::SemiAuto => Self::Auto,
            Self::Auto => Self::Manual,
        }
    }

    fn previous(self) -> Self {
        match self {
            Self::Manual => Self::Auto,
            Self::SemiAuto => Self::Manual,
            Self::Auto => Self::SemiAuto,
        }
    }

    fn step_automation(self) -> Option<StepAutomationMode> {
        match self {
            Self::Manual => Some(StepAutomationMode::Manual),
            Self::SemiAuto => None,
            Self::Auto => Some(StepAutomationMode::Automatic),
        }
    }

    fn approval_policy(self) -> ApprovalPolicy {
        match self {
            Self::Manual => ApprovalPolicy::AskUser,
            Self::SemiAuto => ApprovalPolicy::ProviderAuto,
            Self::Auto => ApprovalPolicy::FullAccess,
        }
    }

    fn remote_push_after_task_delivery(self) -> bool {
        matches!(self, Self::SemiAuto | Self::Auto)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OnboardingHarnessChoice {
    pub(super) harness: HarnessKind,
    pub(super) available: bool,
    pub(super) enabled: bool,
    pub(super) version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ProjectDetectionResult {
    pub(super) project_type_label: String,
    pub(super) commands: Vec<Vec<String>>,
    pub(super) source: String,
    #[serde(default)]
    pub(super) rationale: String,
    #[serde(skip)]
    pub(super) environment_setup: Option<ProjectEnvironmentSetup>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OnboardingTestRunPhase {
    InitialTests,
    CargoTestFallback,
    HarnessRepair,
}

#[derive(Debug, Clone)]
pub(super) struct OnboardingTestRunOutcome {
    pub(super) phase: OnboardingTestRunPhase,
    pub(super) commands: Vec<Vec<String>>,
    pub(super) result: Option<RunTestsResult>,
    pub(super) initial_result: Option<RunTestsResult>,
    pub(super) error: Option<String>,
}

impl OnboardingTestRunOutcome {
    fn passed(&self) -> bool {
        self.error.is_none() && self.result.as_ref().is_some_and(|result| result.passed)
    }
}

#[derive(Debug, Clone)]
pub(super) enum OnboardingTestRunProgress {
    CommandStarted {
        phase: OnboardingTestRunPhase,
        index: usize,
        command: Vec<String>,
    },
    CommandFinished {
        phase: OnboardingTestRunPhase,
        index: usize,
        result: TestCommandResult,
    },
    CommandErrored {
        phase: OnboardingTestRunPhase,
        index: usize,
        command: Vec<String>,
        error: String,
    },
    RepairStarted {
        result: Option<RunTestsResult>,
        error: Option<String>,
    },
    RevisedCommandsReady {
        phase: OnboardingTestRunPhase,
        commands: Vec<Vec<String>>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OnboardingCommandStatus {
    NotStarted,
    Running,
    Success,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct TestCommandRepairResult {
    commands: Vec<Vec<String>>,
    #[serde(default)]
    rationale: String,
}

struct OnboardingInitialTestFailure {
    result: Option<RunTestsResult>,
    error: Option<String>,
}

struct OnboardingTestRunContext {
    base: Utf8PathBuf,
    primary_harness: HarnessKind,
    harness_options: HarnessOptions,
    environment_setup: Option<ProjectEnvironmentSetup>,
    adapters: HarnessAdapterMap,
    cancellation_token: CancellationToken,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommandSource {
    Suggested,
    Omitted,
    Edited,
}

#[derive(Debug, Clone)]
struct OpenCodePicker {
    query: String,
    selected: Option<usize>,
}

impl OpenCodePicker {
    fn choices<'a>(&self, models: &'a [HarnessModel]) -> Vec<&'a HarnessModel> {
        let query = self.query.trim().to_lowercase();
        models
            .iter()
            .filter(|model| {
                query.is_empty()
                    || model.value.to_lowercase().contains(&query)
                    || model_label(&model.value).to_lowercase().contains(&query)
                    || model
                        .display
                        .as_deref()
                        .is_some_and(|name| name.to_lowercase().contains(&query))
            })
            .collect()
    }
}

// OpenCode has no static fallback models. Borrow the last published catalog.
fn opencode_models(catalog: &HarnessCatalog) -> &[HarnessModel] {
    catalog
        .harnesses
        .get(&HarnessKind::OpenCode)
        .map_or(&[], |entry| entry.models.as_slice())
}

fn opencode_model_labels(models: &[HarnessModel], selected: Option<&str>) -> Vec<String> {
    let mut values: Vec<&str> = models.iter().map(|model| model.value.as_str()).collect();
    if let Some(selected) = selected
        && !values.contains(&selected)
    {
        values.push(selected);
    }
    model_labels(values)
}

#[derive(Debug, Clone)]
pub(super) struct OnboardingWizard {
    pub(super) max_active: Option<usize>,
    pub(super) effort: ReviewReworkEffort,
    pub(super) minimum: ReviewImpact,
    cpu_limit: usize,
    git_request: Option<u64>,
    git: OnboardingGit,
    local: ProjectDetectionResult,
    command_source: CommandSource,
    reveal_focus: bool,
    notice_rows: usize,
    pub(super) step: OnboardingStep,
    pub(super) setup_focus: OnboardingSetupFocus,
    pub(super) automation: OnboardingAutomationChoice,
    pub(super) harnesses: Vec<OnboardingHarnessChoice>,
    pub(super) selected_harness: usize,
    manual_primary: bool,
    pub(super) primary_harness: Option<HarnessKind>,
    pub(super) opencode_model: Option<String>,
    opencode_picker: Option<OpenCodePicker>,
    pub(super) detection_pending: bool,
    pub(super) detection_started: bool,
    pub(super) detection_request_id: u64,
    pub(super) detection_cancellation_token: Option<CancellationToken>,
    pub(super) detection_result: ProjectDetectionResult,
    pub(super) detection_warning: Option<String>,
    pub(super) test_commands: Vec<Vec<String>>,
    pub(super) selected_command: usize,
    pub(super) editing_command: Option<String>,
    pub(super) body_scroll: usize,
    pub(super) test_run_pending: bool,
    pub(super) test_run_request_id: u64,
    pub(super) test_run_cancellation_token: Option<CancellationToken>,
    pub(super) test_run_phase: Option<OnboardingTestRunPhase>,
    pub(super) test_run_command_statuses: Vec<OnboardingCommandStatus>,
    pub(super) last_test_result: Option<RunTestsResult>,
    pub(super) test_run_error: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct OnboardingDialogLayout {
    pub(super) popup: Rect,
    pub(super) header_area: Rect,
    pub(super) body_area: Rect,
    pub(super) footer_area: Rect,
    pub(super) body_viewport_height: u16,
    pub(super) body_line_count: usize,
    pub(super) max_scroll: usize,
}

#[derive(Debug, Clone, Copy)]
struct OnboardingBodyViewport {
    viewport_height: u16,
    max_scroll: usize,
}

impl OnboardingWizard {
    pub(super) fn new(base: &Utf8Path, doctor_report: Option<&DoctorReport>) -> Self {
        let fallback = detect_project_locally(base);
        let mut wizard = Self {
            max_active: None,
            minimum: ReviewImpact::default(),
            effort: ReviewReworkEffort::Adaptive,
            cpu_limit: crate::runtime_config::available_cpus(),
            git_request: None,
            git: OnboardingGit::Pending,
            local: fallback.clone(),
            command_source: CommandSource::Suggested,
            reveal_focus: false,
            notice_rows: 0,
            step: OnboardingStep::Setup,
            setup_focus: OnboardingSetupFocus::default(),
            automation: OnboardingAutomationChoice::default(),
            harnesses: HarnessKind::REAL_HARNESSES
                .iter()
                .copied()
                .map(|harness| OnboardingHarnessChoice {
                    harness,
                    available: false,
                    enabled: false,
                    version: "detecting".to_owned(),
                })
                .collect(),
            selected_harness: 0,
            manual_primary: false,
            primary_harness: None,
            opencode_model: None,
            opencode_picker: None,
            detection_pending: false,
            detection_started: false,
            detection_request_id: 0,
            detection_cancellation_token: None,
            test_commands: Vec::new(),
            detection_result: fallback,
            detection_warning: None,
            selected_command: 0,
            editing_command: None,
            body_scroll: 0,
            test_run_pending: false,
            test_run_request_id: 0,
            test_run_cancellation_token: None,
            test_run_phase: None,
            test_run_command_statuses: Vec::new(),
            last_test_result: None,
            test_run_error: None,
        };
        wizard.refresh_suggestion();
        if let Some(report) = doctor_report {
            wizard.apply_doctor_report(report);
        }
        wizard
    }

    pub(super) fn apply_doctor_report(&mut self, report: &DoctorReport) -> bool {
        let previous_primary = self.primary_harness;
        for choice in &mut self.harnesses {
            if let Some(capability) = report
                .harnesses
                .iter()
                .find(|capability| capability.name == choice.harness.harness_id())
            {
                let available = capability.executable_available();
                if choice.available != available {
                    choice.available = available;
                    choice.enabled = available;
                }
                choice.version = capability.version.clone().unwrap_or_else(|| "-".to_owned());
            } else {
                choice.available = false;
                choice.enabled = false;
                choice.version = "-".to_owned();
            }
        }

        if !self.manual_primary || !self.enabled_primary_harness_exists() {
            self.manual_primary = false;
            self.primary_harness = self
                .harnesses
                .iter()
                .filter(|choice| choice.available && choice.enabled)
                .min_by_key(|choice| {
                    report
                        .harnesses
                        .iter()
                        .find(|h| h.name == choice.harness.harness_id())
                        .map(|h| h.readiness())
                })
                .map(|choice| choice.harness);
        }
        previous_primary != self.primary_harness
    }

    fn enabled_harnesses(&self) -> Vec<HarnessKind> {
        self.harnesses
            .iter()
            .filter_map(|choice| (choice.available && choice.enabled).then_some(choice.harness))
            .collect()
    }

    fn enables(&self, harness: HarnessKind) -> bool {
        let kind = harness.real_kind();
        self.harnesses
            .iter()
            .any(|choice| choice.harness.real_kind() == kind && choice.available && choice.enabled)
    }

    fn uses_opencode(&self) -> bool {
        self.enables(HarnessKind::OpenCode)
    }

    fn focus_order(&self) -> Vec<OnboardingSetupFocus> {
        let mut order = vec![
            OnboardingSetupFocus::Automation,
            OnboardingSetupFocus::Harnesses,
        ];
        if self.uses_opencode() {
            order.push(OnboardingSetupFocus::OpenCodeModel);
        }
        order.extend([
            OnboardingSetupFocus::MaxActive,
            OnboardingSetupFocus::Review,
            OnboardingSetupFocus::Effort,
        ]);
        order
    }

    fn apply_enabled(&self) -> bool {
        self.enabled_primary_harness_exists()
            && (!self.uses_opencode() || self.opencode_model.is_some())
            && self
                .test_commands
                .iter()
                .all(|command| valid_command(command))
            && !self.detection_pending
            && !self.test_run_pending
            && self.editing_command.is_none()
    }

    fn enabled_primary_harness_exists(&self) -> bool {
        self.primary_harness.is_some_and(|primary| {
            self.harnesses
                .iter()
                .any(|choice| choice.harness == primary && choice.available && choice.enabled)
        })
    }

    pub(super) fn with_effort(mut self, value: Option<ReviewReworkEffort>) -> Self {
        self.effort = value.unwrap_or(ReviewReworkEffort::Adaptive);
        self
    }
    pub(super) fn with_settings(
        mut self,
        max_active: Option<usize>,
        minimum: ReviewImpact,
    ) -> Self {
        self.max_active = max_active;
        self.minimum = minimum;
        self
    }

    fn active_count(&self) -> usize {
        self.max_active
            .unwrap_or_else(|| crate::runtime_config::default_for_cpus(self.cpu_limit))
    }

    fn move_focus(&mut self, delta: isize) {
        let order = self.focus_order();
        let current = order
            .iter()
            .position(|focus| *focus == self.setup_focus)
            .unwrap_or(0);
        self.setup_focus = order[offset_index(current, order.len(), delta)];
        self.opencode_picker = None;
    }

    fn adjust(&mut self, delta: isize) {
        match self.setup_focus {
            OnboardingSetupFocus::Automation => {
                self.automation = if delta < 0 {
                    self.automation.previous()
                } else {
                    self.automation.next()
                }
            }
            OnboardingSetupFocus::Harnesses => self.move_selected_harness(delta),
            OnboardingSetupFocus::OpenCodeModel => {}
            OnboardingSetupFocus::MaxActive => {
                self.max_active = Some(
                    self.active_count()
                        .saturating_add_signed(delta)
                        .clamp(1, self.cpu_limit),
                )
            }
            OnboardingSetupFocus::Effort => {
                self.effort = ReviewReworkEffort::ALL[offset_index(self.effort as usize, 3, delta)]
            }
            OnboardingSetupFocus::Review => {
                let values = [ReviewImpact::Low, ReviewImpact::Medium, ReviewImpact::High];
                let index = values.iter().position(|v| *v == self.minimum).unwrap();
                self.minimum = values[offset_index(index, values.len(), delta)];
            }
        }
    }

    fn set_step(&mut self, step: OnboardingStep) {
        if self.step != step {
            self.step = step;
            self.reset_body_scroll();
        }
    }

    fn reset_body_scroll(&mut self) {
        self.body_scroll = 0;
    }

    fn scroll_body_by_rows(&mut self, delta: isize, max_scroll: usize) {
        self.body_scroll = if delta.is_negative() {
            self.body_scroll.saturating_sub(delta.unsigned_abs())
        } else {
            self.body_scroll
                .saturating_add(delta as usize)
                .min(max_scroll)
        };
    }

    fn set_body_scroll(&mut self, scroll: usize, max_scroll: usize) {
        self.body_scroll = scroll.min(max_scroll);
    }

    fn clamp_body_scroll(&mut self, max_scroll: usize) {
        self.body_scroll = self.body_scroll.min(max_scroll);
    }

    fn clamp_selected_command(&mut self) {
        self.selected_command = self
            .selected_command
            .min(self.test_commands.len().saturating_sub(1));
    }

    fn replace_test_commands(&mut self, commands: Vec<Vec<String>>) {
        self.test_commands = commands;
        self.clamp_selected_command();
    }

    fn set_detection_result(&mut self, result: ProjectDetectionResult) {
        self.detection_result = result;
        self.refresh_suggestion();
    }

    fn refresh_suggestion(&mut self) {
        if self.command_source == CommandSource::Edited {
            return;
        }
        let commands = &self.detection_result.commands;
        if self.git != OnboardingGit::Ready
            && matches!(commands.as_slice(), [only] if only == &["git", "status", "--short"])
        {
            self.command_source = CommandSource::Omitted;
            self.replace_test_commands(Vec::new());
        } else {
            self.command_source = CommandSource::Suggested;
            self.replace_test_commands(commands.clone());
        }
    }

    fn reset_detection(&mut self, detection_request_id: u64, test_run_request_id: u64) {
        self.cancel_detection_token();
        self.cancel_test_run_token();
        self.detection_request_id = detection_request_id;
        self.detection_pending = false;
        self.detection_started = false;
        self.detection_warning = None;
        self.set_detection_result(self.local.clone());
        self.test_run_request_id = test_run_request_id;
        self.test_run_pending = false;
        self.test_run_phase = None;
        self.clear_test_run_feedback();
        self.reset_body_scroll();
    }

    fn stop_defaults_detection(&mut self, request_id: u64) {
        self.cancel_detection_token();
        self.detection_request_id = request_id;
        self.detection_pending = false;
        self.detection_started = true;
        self.detection_warning =
            Some("Defaults detection stopped; using local commands.".to_owned());
        self.set_detection_result(self.local.clone());
        self.clear_test_run_feedback();
        self.reset_body_scroll();
    }

    fn stop_test_run(&mut self, request_id: u64) {
        self.cancel_test_run_token();
        self.test_run_request_id = request_id;
        self.test_run_pending = false;
        self.test_run_phase = None;
        self.last_test_result = None;
        self.test_run_error = Some(ONBOARDING_TEST_RUN_STOPPED_MESSAGE.to_owned());
        self.test_run_command_statuses.clear();
        self.step = OnboardingStep::Tests;
        self.clamp_selected_command();
    }

    fn use_local_detection_without_primary_harness(&mut self) {
        self.detection_warning =
            Some("No primary harness selected; using local detection.".to_owned());
        self.detection_started = true;
    }

    fn start_detection(&mut self, request_id: u64, cancellation_token: CancellationToken) {
        self.set_detection_result(self.local.clone());
        self.reset_body_scroll();
        self.clear_test_run_feedback();
        self.detection_request_id = request_id;
        self.cancel_detection_token();
        self.detection_cancellation_token = Some(cancellation_token);
        self.detection_pending = true;
        self.detection_started = true;
        self.detection_warning = None;
    }

    fn finish_detection(&mut self, result: ProjectDetectionResult) {
        self.detection_cancellation_token = None;
        self.detection_pending = false;
        self.detection_warning = None;
        self.set_detection_result(result);
        self.clear_test_run_feedback();
        self.reset_body_scroll();
    }

    fn cancel_detection_token(&mut self) {
        if let Some(token) = self.detection_cancellation_token.take() {
            token.cancel();
        }
    }

    fn cancel_test_run_token(&mut self) {
        if let Some(token) = self.test_run_cancellation_token.take() {
            token.cancel();
        }
    }

    fn cancel_pending_tokens(&mut self) {
        self.cancel_detection_token();
        self.cancel_test_run_token();
    }

    fn toggle_selected_harness(&mut self) -> bool {
        let previous_primary = self.primary_harness;
        let Some(choice) = self.harnesses.get_mut(self.selected_harness) else {
            return false;
        };
        if !choice.available {
            return false;
        }
        self.manual_primary = true;
        choice.enabled = !choice.enabled;
        if choice.enabled {
            if self.primary_harness.is_none() {
                self.primary_harness = Some(choice.harness);
            }
        } else if self.primary_harness == Some(choice.harness) {
            self.primary_harness = self
                .harnesses
                .iter()
                .find_map(|choice| (choice.available && choice.enabled).then_some(choice.harness));
        }
        previous_primary != self.primary_harness
    }

    fn make_selected_primary(&mut self) -> bool {
        let previous_primary = self.primary_harness;
        let Some(choice) = self.harnesses.get_mut(self.selected_harness) else {
            return false;
        };
        if choice.available {
            self.manual_primary = true;
            choice.enabled = true;
            self.primary_harness = Some(choice.harness);
        }
        previous_primary != self.primary_harness
    }

    fn move_selected_harness(&mut self, delta: isize) {
        if self.harnesses.is_empty() {
            return;
        }
        self.selected_harness = offset_index(self.selected_harness, self.harnesses.len(), delta);
    }

    fn handle_opencode_picker_key(&mut self, key: KeyEvent, models: &[HarnessModel]) {
        let typed = match key.code {
            KeyCode::Char(ch)
                if !ch.is_control()
                    && (key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT) =>
            {
                Some(ch)
            }
            _ => None,
        };
        let Some(picker) = &mut self.opencode_picker else {
            self.opencode_picker = match key.code {
                KeyCode::Enter | KeyCode::Char(' ') => Some(OpenCodePicker {
                    query: String::new(),
                    selected: models
                        .iter()
                        .position(|model| Some(&model.value) == self.opencode_model.as_ref())
                        .or_else(|| (!models.is_empty()).then_some(0)),
                }),
                _ => typed.map(|ch| OpenCodePicker {
                    query: ch.to_string(),
                    selected: None,
                }),
            };
            return;
        };
        let choices = picker.choices(models);
        match key.code {
            KeyCode::Esc => self.opencode_picker = None,
            KeyCode::Up => {
                picker.selected = previous_optional_index(picker.selected, choices.len())
            }
            KeyCode::Down => picker.selected = next_optional_index(picker.selected, choices.len()),
            KeyCode::Enter => {
                let selected = picker
                    .selected
                    .and_then(|index| choices.get(index).map(|model| model.value.clone()))
                    .or_else(|| normalized_optional_value(Some(&picker.query)));
                if selected.is_some() {
                    self.opencode_model = selected;
                    self.opencode_picker = None;
                }
            }
            _ => {
                if key.code == KeyCode::Backspace {
                    picker.query.pop();
                } else if let Some(ch) = typed {
                    picker.query.push(ch);
                } else {
                    return;
                }
                picker.selected = (!choices.is_empty()).then_some(0);
            }
        }
    }

    fn move_selected_command(&mut self, delta: isize) {
        if self.test_commands.is_empty() {
            self.selected_command = 0;
            return;
        }
        self.selected_command =
            offset_index(self.selected_command, self.test_commands.len(), delta);
    }

    fn ensure_selected_command_visible(&mut self, viewport_height: u16, max_scroll: usize) {
        if self.step != OnboardingStep::Tests || self.test_commands.is_empty() {
            self.clamp_body_scroll(max_scroll);
            return;
        }
        self.ensure_command_index_visible(self.selected_command, viewport_height, max_scroll);
    }

    fn ensure_command_index_visible(
        &mut self,
        command_index: usize,
        viewport_height: u16,
        max_scroll: usize,
    ) {
        if self.step != OnboardingStep::Tests || self.test_commands.is_empty() {
            self.clamp_body_scroll(max_scroll);
            return;
        }
        let viewport = usize::from(viewport_height.max(1));
        let command_row = onboarding_command_body_offset(self)
            .saturating_add(command_index.min(self.test_commands.len() - 1));
        if command_row < self.body_scroll {
            self.body_scroll = command_row;
        } else if command_row >= self.body_scroll.saturating_add(viewport) {
            self.body_scroll = command_row.saturating_add(1).saturating_sub(viewport);
        }
        self.clamp_body_scroll(max_scroll);
    }

    fn reset_test_run_command_statuses(&mut self) {
        self.test_run_command_statuses =
            vec![OnboardingCommandStatus::NotStarted; self.test_commands.len()];
    }

    fn set_test_run_command_status(&mut self, index: usize, status: OnboardingCommandStatus) {
        if self.test_run_command_statuses.len() != self.test_commands.len() {
            self.reset_test_run_command_statuses();
        }
        if let Some(slot) = self.test_run_command_statuses.get_mut(index) {
            *slot = status;
        }
    }

    fn start_editing_selected_command(&mut self) {
        let value = self
            .test_commands
            .get(self.selected_command)
            .map(|command| command_line(command))
            .unwrap_or_default();
        self.editing_command = Some(value);
    }

    fn start_adding_command(&mut self) {
        self.selected_command = self.test_commands.len();
        self.editing_command = Some(String::new());
    }

    fn delete_selected_command(&mut self) {
        if self.selected_command < self.test_commands.len() {
            self.command_source = CommandSource::Edited;
            self.test_commands.remove(self.selected_command);
            self.clear_test_run_feedback();
            self.clamp_selected_command();
        }
    }

    fn commit_command_edit(&mut self) -> Result<()> {
        let Some(value) = self.editing_command.take() else {
            return Ok(());
        };
        let command = parse_command_line(&value)?;
        if !command.is_empty() {
            self.command_source = CommandSource::Edited;
            if self.selected_command < self.test_commands.len() {
                self.test_commands[self.selected_command] = command;
            } else {
                self.test_commands.push(command);
                self.selected_command = self.test_commands.len().saturating_sub(1);
            }
            self.clear_test_run_feedback();
        } else if self.selected_command < self.test_commands.len() {
            self.command_source = CommandSource::Edited;
            self.test_commands.remove(self.selected_command);
            self.clear_test_run_feedback();
            self.clamp_selected_command();
        }
        Ok(())
    }

    fn cancel_command_edit(&mut self) {
        self.editing_command = None;
        if self.command_source == CommandSource::Omitted && self.git == OnboardingGit::Ready {
            self.refresh_suggestion();
        }
        self.clamp_selected_command();
    }

    fn reset_test_run_feedback_for_start(&mut self) {
        self.last_test_result = None;
        self.test_run_error = None;
        self.reset_test_run_command_statuses();
    }

    fn clear_test_run_feedback(&mut self) {
        self.last_test_result = None;
        self.test_run_error = None;
        self.test_run_command_statuses.clear();
        if !self.test_run_pending {
            self.test_run_phase = None;
        }
    }

    fn start_test_run(&mut self, request_id: u64, cancellation_token: CancellationToken) {
        self.test_run_request_id = request_id;
        self.cancel_test_run_token();
        self.test_run_cancellation_token = Some(cancellation_token);
        self.test_run_pending = true;
        self.test_run_phase = Some(OnboardingTestRunPhase::InitialTests);
        self.reset_test_run_feedback_for_start();
        self.step = OnboardingStep::Tests;
    }

    fn handle_test_run_progress(
        &mut self,
        progress: OnboardingTestRunProgress,
        viewport: OnboardingBodyViewport,
    ) {
        self.step = OnboardingStep::Tests;
        match progress {
            OnboardingTestRunProgress::CommandStarted {
                phase,
                index,
                command: _command,
            } => {
                self.test_run_phase = Some(phase);
                self.set_test_run_command_status(index, OnboardingCommandStatus::Running);
                self.ensure_command_index_visible(
                    index,
                    viewport.viewport_height,
                    viewport.max_scroll,
                );
            }
            OnboardingTestRunProgress::CommandFinished {
                phase,
                index,
                result,
            } => {
                self.test_run_phase = Some(phase);
                let status = if result.success {
                    OnboardingCommandStatus::Success
                } else {
                    OnboardingCommandStatus::Failed
                };
                self.set_test_run_command_status(index, status);
            }
            OnboardingTestRunProgress::CommandErrored {
                phase,
                index,
                command: _command,
                error: _error,
            } => {
                self.test_run_phase = Some(phase);
                self.set_test_run_command_status(index, OnboardingCommandStatus::Failed);
            }
            OnboardingTestRunProgress::RepairStarted {
                result,
                error: _error,
            } => {
                self.test_run_phase = Some(OnboardingTestRunPhase::HarnessRepair);
                if let Some(result) = result {
                    self.test_run_command_statuses =
                        onboarding_statuses_from_result(&self.test_commands, &result);
                    self.last_test_result = Some(result);
                }
            }
            OnboardingTestRunProgress::RevisedCommandsReady { phase, commands } => {
                self.test_run_phase = Some(phase);
                self.replace_test_commands(commands);
                self.last_test_result = None;
                self.test_run_error = None;
                self.reset_test_run_command_statuses();
                self.reset_body_scroll();
            }
        }
    }

    fn finish_test_run(&mut self, outcome: &OnboardingTestRunOutcome) {
        self.test_run_cancellation_token = None;
        self.test_run_pending = false;
        self.test_run_phase = Some(outcome.phase);
        self.last_test_result =
            onboarding_result_matching_commands(&outcome.commands, outcome).cloned();
        self.test_run_error = outcome.error.clone();
        if outcome.phase != OnboardingTestRunPhase::InitialTests {
            self.replace_test_commands(outcome.commands.clone());
        }
        if let Some(result) = self.last_test_result.as_ref() {
            self.test_run_command_statuses =
                onboarding_statuses_from_result(&self.test_commands, result);
        } else if self.test_run_command_statuses.len() != self.test_commands.len()
            || self
                .test_run_command_statuses
                .iter()
                .all(|status| *status == OnboardingCommandStatus::NotStarted)
        {
            self.test_run_command_statuses.clear();
        }
        self.step = OnboardingStep::Tests;
    }

    fn reveal_first_failed_command(&mut self, viewport: OnboardingBodyViewport) {
        if let Some(index) = onboarding_first_failed_command_index(self) {
            self.selected_command = index;
            self.ensure_selected_command_visible(viewport.viewport_height, viewport.max_scroll);
        }
    }
}

impl TuiApp {
    fn next_onboarding_request_id(&mut self) -> u64 {
        self.onboarding_request_id = self.onboarding_request_id.saturating_add(1);
        self.onboarding_request_id
    }

    fn onboarding_body_viewport(&self, max_scroll_fallback: usize) -> OnboardingBodyViewport {
        self.layout
            .onboarding_body_hit
            .as_ref()
            .map(|hit| OnboardingBodyViewport {
                viewport_height: hit.viewport_height.max(1),
                max_scroll: hit.max_scroll,
            })
            .unwrap_or(OnboardingBodyViewport {
                viewport_height: 1,
                max_scroll: max_scroll_fallback,
            })
    }

    pub(super) fn sync_onboarding_harnesses_from_doctor(&mut self) {
        let (Some(report), Some(onboarding)) = (&self.doctor_report, &mut self.onboarding) else {
            return;
        };
        if onboarding.step == OnboardingStep::Setup && onboarding.apply_doctor_report(report) {
            self.reset_onboarding_detection();
        }
    }

    pub(super) fn start_onboarding_git_check(&mut self, tx: &mpsc::UnboundedSender<TuiMessage>) {
        if self.onboarding.is_none() {
            return;
        }
        let request_id = self.next_onboarding_request_id();
        if let Some(wizard) = &mut self.onboarding {
            wizard.git_request = Some(request_id);
        }
        let base = self.base_dir.clone();
        let tx = tx.clone();
        tokio::task::spawn_blocking(move || {
            let status = OnboardingGit::check(&base);
            let _ = tx.send(TuiMessage::Onboarding(TuiOnboardingMessage::GitChecked {
                request_id,
                status,
            }));
        });
    }

    pub(super) fn finish_onboarding_git_check(&mut self, request_id: u64, status: OnboardingGit) {
        if let Some(wizard) = &mut self.onboarding
            && wizard.git_request == Some(request_id)
        {
            wizard.git_request = None;
            wizard.git = status;
            if wizard.command_source == CommandSource::Omitted
                && status == OnboardingGit::Ready
                && !wizard.test_run_pending
                && wizard.editing_command.is_none()
            {
                wizard.refresh_suggestion();
            }
            wizard.reveal_focus = wizard.setup_focus != OnboardingSetupFocus::Automation;
        }
    }

    pub(super) fn start_onboarding_from_settings(&mut self) {
        self.settings.popover = None;
        self.command_palette = None;
        if let Some(onboarding) = &mut self.onboarding {
            onboarding.cancel_pending_tokens();
        }
        self.onboarding = Some(
            OnboardingWizard::new(&self.base_dir, self.doctor_report.as_ref())
                .with_effort(Some(
                    self.forgra_config.review.rework_effort.unwrap_or_default(),
                ))
                .with_settings(
                    self.max_active_tasks_config,
                    self.forgra_config.review.minimum_impact,
                ),
        );
        if let Some(tx) = self.runtime_tx.clone()
            && tokio::runtime::Handle::try_current().is_ok()
        {
            self.start_onboarding_git_check(&tx);
            self.refresh_provider_account(&tx, &CancellationToken::new());
        }
        self.status_message = Some("onboarding opened".to_owned());
    }

    pub(super) fn handle_onboarding_key(
        &mut self,
        key: KeyEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        if key.code == KeyCode::F(7) {
            self.copy_login();
            return Ok(());
        }
        if key.code == KeyCode::F(6) {
            self.check_opencode(app_tx);
            return Ok(());
        }
        let mut reset_detection = false;
        let mut apply_onboarding = false;
        let mut error_message = None;
        if self.handle_onboarding_scroll_key(key) {
            return Ok(());
        }
        if is_onboarding_stop_key(key) && self.stop_pending_onboarding_work() {
            return Ok(());
        }
        let viewport = self.onboarding_body_viewport(0);
        {
            let Some(onboarding) = &mut self.onboarding else {
                return Ok(());
            };
            if let Some(value) = &mut onboarding.editing_command {
                match key.code {
                    KeyCode::Esc => onboarding.cancel_command_edit(),
                    KeyCode::Backspace => {
                        value.pop();
                    }
                    KeyCode::Enter => {
                        if let Err(error) = onboarding.commit_command_edit() {
                            self.error_message = Some(format!("{error:#}"));
                        }
                    }
                    KeyCode::Char(ch)
                        if !ch.is_control()
                            && (key.modifiers.is_empty()
                                || key.modifiers == KeyModifiers::SHIFT) =>
                    {
                        value.push(ch);
                    }
                    _ => {}
                }
                return Ok(());
            }

            let opencode_picker_open = onboarding.step == OnboardingStep::Setup
                && onboarding.setup_focus == OnboardingSetupFocus::OpenCodeModel
                && onboarding.opencode_picker.is_some();
            if key.code == KeyCode::Esc && key.modifiers.is_empty() && !opencode_picker_open {
                if self.workspace_owner.is_some() {
                    self.skip_onboarding();
                } else {
                    onboarding.cancel_pending_tokens();
                    self.onboarding = None;
                    self.status_message = Some("Onboarding dismissed for this session".into());
                }
                return Ok(());
            }

            if onboarding.test_run_pending {
                return Ok(());
            }

            match onboarding.step {
                OnboardingStep::Setup => match key.code {
                    KeyCode::BackTab => onboarding.move_focus(-1),
                    KeyCode::Tab => {
                        onboarding.move_focus(if key.modifiers.contains(KeyModifiers::SHIFT) {
                            -1
                        } else {
                            1
                        })
                    }
                    _ if onboarding.setup_focus == OnboardingSetupFocus::OpenCodeModel => {
                        onboarding
                            .handle_opencode_picker_key(key, opencode_models(&self.model_catalog));
                    }
                    KeyCode::Left | KeyCode::Up => onboarding.adjust(-1),
                    KeyCode::Right | KeyCode::Down => onboarding.adjust(1),
                    KeyCode::Char(' ') => match onboarding.setup_focus {
                        OnboardingSetupFocus::Harnesses => {
                            reset_detection = onboarding.toggle_selected_harness()
                        }
                        OnboardingSetupFocus::MaxActive => onboarding.max_active = None,
                        OnboardingSetupFocus::Review => {
                            onboarding.minimum = ReviewImpact::default()
                        }
                        OnboardingSetupFocus::Effort => {
                            onboarding.effort = ReviewReworkEffort::Adaptive
                        }
                        OnboardingSetupFocus::Automation | OnboardingSetupFocus::OpenCodeModel => {}
                    },
                    KeyCode::Char('p') | KeyCode::Char('P')
                        if onboarding.setup_focus == OnboardingSetupFocus::Harnesses =>
                    {
                        reset_detection = onboarding.make_selected_primary();
                    }
                    KeyCode::Enter | KeyCode::Char('n') | KeyCode::Char('N') => {
                        if onboarding.enabled_primary_harness_exists() {
                            onboarding.set_step(onboarding.step.next());
                        } else {
                            error_message =
                                Some("enable a primary harness before continuing".to_owned());
                        }
                    }
                    _ => {}
                },
                OnboardingStep::Tests => match key.code {
                    KeyCode::Up => {
                        onboarding.move_selected_command(-1);
                        onboarding.ensure_selected_command_visible(
                            viewport.viewport_height,
                            viewport.max_scroll,
                        );
                    }
                    KeyCode::Down | KeyCode::Tab => {
                        onboarding.move_selected_command(1);
                        onboarding.ensure_selected_command_visible(
                            viewport.viewport_height,
                            viewport.max_scroll,
                        );
                    }
                    KeyCode::Enter | KeyCode::Char('e') | KeyCode::Char('E')
                        if !onboarding.detection_pending =>
                    {
                        onboarding.start_editing_selected_command();
                    }
                    KeyCode::Char('a') | KeyCode::Char('A') if !onboarding.detection_pending => {
                        onboarding.start_adding_command();
                    }
                    KeyCode::Delete | KeyCode::Char('d') | KeyCode::Char('D')
                        if !onboarding.detection_pending =>
                    {
                        onboarding.delete_selected_command();
                    }
                    KeyCode::Char('p') | KeyCode::Char('P') if !onboarding.detection_pending => {
                        apply_onboarding = true;
                    }
                    KeyCode::Backspace => {
                        onboarding.set_step(onboarding.step.previous());
                    }
                    _ => {}
                },
            }
        }
        if reset_detection {
            self.reset_onboarding_detection();
        }
        if let Some(wizard) = &mut self.onboarding {
            wizard.reveal_focus = wizard.step == OnboardingStep::Setup;
        }
        if let Some(message) = error_message {
            self.error_message = Some(message);
        }
        if apply_onboarding {
            self.apply_onboarding(app_tx);
        } else {
            self.start_onboarding_detection_if_needed(app_tx);
        }
        Ok(())
    }

    fn stop_pending_onboarding_work(&mut self) -> bool {
        let (stop_detection, stop_test_run) = match &self.onboarding {
            Some(onboarding) => (onboarding.detection_pending, onboarding.test_run_pending),
            None => return false,
        };
        let mut stopped = false;
        let detection_request_id = stop_detection.then(|| self.next_onboarding_request_id());
        let test_run_request_id = stop_test_run.then(|| self.next_onboarding_request_id());
        let Some(onboarding) = &mut self.onboarding else {
            return false;
        };
        if let Some(request_id) = detection_request_id {
            onboarding.stop_defaults_detection(request_id);
            stopped = true;
        }
        if let Some(request_id) = test_run_request_id {
            onboarding.stop_test_run(request_id);
            stopped = true;
        }
        stopped
    }

    pub(super) fn handle_onboarding_paste(&mut self, text: &str) {
        let Some(onboarding) = &mut self.onboarding else {
            return;
        };
        let Some(value) = &mut onboarding.editing_command else {
            return;
        };
        value.push_str(&normalize_single_line_paste(text));
    }

    fn handle_onboarding_scroll_key(&mut self, key: KeyEvent) -> bool {
        let viewport = self.onboarding_body_viewport(0);
        let viewport_height = viewport.viewport_height as isize;
        match key.code {
            KeyCode::PageUp => self.scroll_onboarding_body_by_rows(-viewport_height),
            KeyCode::PageDown => self.scroll_onboarding_body_by_rows(viewport_height),
            KeyCode::Home => self.set_onboarding_body_scroll(0),
            KeyCode::End => self.set_onboarding_body_scroll(viewport.max_scroll),
            _ => return false,
        }
        true
    }

    pub(super) fn scroll_onboarding_body_by_mouse(&mut self, delta: isize) {
        self.scroll_onboarding_body_by_rows(delta.saturating_mul(3));
    }

    fn scroll_onboarding_body_by_rows(&mut self, delta: isize) {
        let max_scroll = self.onboarding_body_viewport(0).max_scroll;
        if let Some(onboarding) = &mut self.onboarding {
            onboarding.scroll_body_by_rows(delta, max_scroll);
        }
    }

    fn set_onboarding_body_scroll(&mut self, scroll: usize) {
        let max_scroll = self.onboarding_body_viewport(scroll).max_scroll;
        if let Some(onboarding) = &mut self.onboarding {
            onboarding.set_body_scroll(scroll, max_scroll);
        }
    }

    pub(super) fn reset_onboarding_detection(&mut self) {
        if self.onboarding.is_none() {
            return;
        }
        let detection_request_id = self.next_onboarding_request_id();
        let test_run_request_id = self.next_onboarding_request_id();
        if let Some(onboarding) = &mut self.onboarding {
            onboarding.reset_detection(detection_request_id, test_run_request_id);
        }
    }

    pub(super) fn start_onboarding_detection_if_needed(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        self.start_onboarding_detection_if_needed_with_adapters(app_tx, HarnessAdapterMap::real());
    }

    pub(super) fn start_onboarding_detection_if_needed_with_adapters(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        adapters: HarnessAdapterMap,
    ) {
        let Some(onboarding) = self.onboarding.as_ref() else {
            return;
        };
        if onboarding.step != OnboardingStep::Tests
            || onboarding.detection_started
            || onboarding.detection_pending
        {
            return;
        }
        if onboarding.primary_harness.is_none() {
            if let Some(onboarding) = &mut self.onboarding {
                onboarding.use_local_detection_without_primary_harness();
            }
            return;
        }
        let Some(plan_profile) = self.onboarding_plan_profile() else {
            return;
        };
        let plan_harness = plan_profile.harness;
        let harness_options = plan_profile.harness_options();
        let request_id = self.next_onboarding_request_id();
        let Some(onboarding) = &mut self.onboarding else {
            return;
        };
        let cancellation_token = CancellationToken::new();
        onboarding.start_detection(request_id, cancellation_token.clone());
        let tx = app_tx.clone();
        let base = self.base_dir.clone();
        tokio::spawn(async move {
            let result = detect_project_with_harness(
                base,
                plan_harness,
                harness_options,
                adapters,
                cancellation_token,
            )
            .await;
            let _ = tx.send(TuiMessage::Onboarding(
                TuiOnboardingMessage::DetectionFinished { request_id, result },
            ));
        });
    }

    pub(super) fn handle_onboarding_detection_finished(
        &mut self,
        request_id: u64,
        result: ProjectDetectionResult,
    ) {
        let Some(onboarding) = &mut self.onboarding else {
            return;
        };
        if request_id != onboarding.detection_request_id {
            return;
        }
        onboarding.finish_detection(result);
    }

    pub(super) fn handle_onboarding_test_run_progress(
        &mut self,
        request_id: u64,
        progress: OnboardingTestRunProgress,
    ) {
        let viewport = self.onboarding_body_viewport(0);
        let Some(onboarding) = &mut self.onboarding else {
            return;
        };
        if request_id != onboarding.test_run_request_id || !onboarding.test_run_pending {
            return;
        }
        onboarding.handle_test_run_progress(progress, viewport);
    }

    pub(super) fn skip_onboarding(&mut self) {
        if !self.ensure_workspace_owner("skip onboarding") {
            return;
        }
        let completed_at = onboarding_completed_at();
        match save_tui_onboarding_marker_config(&self.state_dir, true, &completed_at) {
            Ok(()) => {
                if let Some(onboarding) = &mut self.onboarding {
                    onboarding.cancel_pending_tokens();
                }
                self.onboarding = None;
                self.config_warning = None;
                self.status_message = Some("onboarding skipped".to_owned());
            }
            Err(error) => {
                self.error_message = Some(format!("TUI config save failed: {error:#}"));
            }
        }
    }

    pub(super) fn apply_onboarding(&mut self, app_tx: &mpsc::UnboundedSender<TuiMessage>) {
        self.apply_onboarding_with_adapters(app_tx, HarnessAdapterMap::real());
    }

    pub(super) fn apply_onboarding_with_adapters(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        adapters: HarnessAdapterMap,
    ) {
        if !self.ensure_workspace_owner("apply onboarding") {
            return;
        }
        let (commands, environment_setup) = {
            let Some(onboarding) = self.onboarding.as_ref() else {
                return;
            };
            if !onboarding.apply_enabled() {
                self.error_message = Some(
                    if onboarding.uses_opencode() && onboarding.opencode_model.is_none() {
                        "select one explicit OpenCode starting model before applying".to_owned()
                    } else {
                        "enable at least one available harness and finish command edits".to_owned()
                    },
                );
                return;
            }
            (
                onboarding.test_commands.clone(),
                onboarding.detection_result.environment_setup.clone(),
            )
        };
        let Some(plan_profile) = self.onboarding_plan_profile() else {
            return;
        };
        let plan_harness = plan_profile.harness;
        let harness_options = plan_profile.harness_options();
        let request_id = self.next_onboarding_request_id();
        let cancellation_token = CancellationToken::new();
        let Some(onboarding) = &mut self.onboarding else {
            return;
        };
        onboarding.start_test_run(request_id, cancellation_token.clone());

        let tx = app_tx.clone();
        let progress_tx = app_tx.clone();
        let context = OnboardingTestRunContext {
            base: self.base_dir.clone(),
            primary_harness: plan_harness,
            harness_options,
            environment_setup,
            adapters,
            cancellation_token,
        };
        tokio::spawn(async move {
            let outcome = run_onboarding_tests_with_progress(context, commands, move |progress| {
                let _ = progress_tx.send(TuiMessage::Onboarding(
                    TuiOnboardingMessage::TestRunProgress {
                        request_id,
                        progress,
                    },
                ));
            })
            .await;
            let _ = tx.send(TuiMessage::Onboarding(
                TuiOnboardingMessage::TestRunFinished {
                    request_id,
                    outcome,
                },
            ));
        });
    }

    pub(super) fn handle_onboarding_test_run_finished(
        &mut self,
        request_id: u64,
        outcome: OnboardingTestRunOutcome,
    ) {
        let viewport = self.onboarding_body_viewport(0);
        let passed = outcome.passed();
        let error = outcome.error.clone();
        {
            let Some(onboarding) = &mut self.onboarding else {
                return;
            };
            if request_id != onboarding.test_run_request_id {
                return;
            }
            onboarding.finish_test_run(&outcome);
            if !passed {
                onboarding.reveal_first_failed_command(viewport);
            }
        }

        if passed {
            if !self.ensure_workspace_owner("apply onboarding") {
                return;
            }
            let persist_result = self.persist_onboarding_config(&outcome.commands);
            if let Err(error) = persist_result {
                self.error_message = Some(error);
            } else if outcome.phase == OnboardingTestRunPhase::CargoTestFallback {
                self.status_message = Some(
                    "Onboarding saved with cargo test because nextest is unavailable".to_owned(),
                );
            }
            return;
        }

        if let Some(error) = error {
            self.error_message = Some(error);
        }
    }

    fn persist_onboarding_config(
        &mut self,
        commands: &[Vec<String>],
    ) -> std::result::Result<(), String> {
        if !self.ensure_workspace_owner("apply onboarding") {
            return Ok(());
        }
        let Some(onboarding) = &self.onboarding else {
            return Ok(());
        };
        let enabled_harnesses = onboarding.enabled_harnesses();
        let primary_harness = onboarding
            .primary_harness
            .expect("apply_enabled checked primary harness");
        let uses_opencode = onboarding.uses_opencode();
        let opencode_model = if uses_opencode {
            onboarding.opencode_model.clone().or_else(|| {
                // Preserve a previously configured OpenCode model if the
                // primary harness did not require a new selection.
                self.forgra_config
                    .harness_profiles
                    .get(&profile_name_for_role_or_default(
                        &self.forgra_config,
                        HarnessRole::WorkflowPlan,
                    ))
                    .filter(|profile| profile.harness.real_kind() == HarnessKind::OpenCode)
                    .and_then(|profile| profile.model.clone())
            })
        } else {
            None
        };
        if uses_opencode && opencode_model.is_none() {
            return Err(
                "Select one explicit OpenCode starting model before applying onboarding.".into(),
            );
        }
        let automation = onboarding.automation;
        let approval_policy = automation.approval_policy();
        let max_active = onboarding.max_active;
        let commands = (onboarding.command_source != CommandSource::Omitted
            || !commands.is_empty())
        .then_some(commands);
        let minimum = onboarding.minimum;
        let effort = onboarding.effort;
        let previous_review = crate::harness_config::apply_onboarding_config(
            &self.state_dir,
            &enabled_harnesses,
            primary_harness,
            (primary_harness.real_kind() == HarnessKind::OpenCode)
                .then_some(opencode_model.as_deref())
                .flatten(),
            approval_policy,
            commands,
            onboarding.detection_result.environment_setup.as_ref(),
            Some((minimum, effort)),
        )
        .map_err(|error| format!("Forgra config save failed: {error:#}"))?;
        self.invalidate_pending_project_refresh();
        let git = GitConfig {
            remote_push_after_task_delivery: automation.remote_push_after_task_delivery(),
        };
        let (config, overrides) = (|| {
            let config = load_validated_forgra_config(&self.state_dir)
                .map_err(|error| format!("Forgra config reload failed: {error:#}"))?;
            if primary_harness == HarnessKind::Codex
                && approval_policy == ApprovalPolicy::FullAccess
            {
                trust_onboarding_profiles(&config, |name| {
                    trust_codex_profile(&self.state_dir, &config, name)
                })
                .map_err(|error| format!("Codex trust update failed: {error:#}"))?;
            }
            if uses_opencode {
                crate::opencode_trust::trust_opencode_repository_only(&self.state_dir)
                    .map_err(|error| format!("OpenCode trust update failed: {error:#}"))?;
                if approval_policy == ApprovalPolicy::FullAccess {
                    trust_onboarding_profiles(&config, |name| {
                        crate::opencode_trust::sync_opencode_profile_trust(
                            &self.state_dir,
                            &config,
                            name,
                        )
                    })
                    .map_err(|error| format!("OpenCode trust update failed: {error:#}"))?;
                }
            }
            let (current, warning) = load_tui_config(&self.state_dir);
            if let Some(error) = warning {
                return Err(format!("TUI config save failed: {error}"));
            }
            let mut overrides = current.workflow_overrides;
            apply_onboarding_workflow_overrides(
                &mut overrides,
                &self.base_dir,
                automation,
                commands,
            )
            .map_err(|error| format!("TUI config save failed: {error:#}"))?;
            let marker = OnboardingConfig {
                completed_version: Some(ONBOARDING_VERSION),
                completed_at: Some(onboarding_completed_at()),
                skipped: false,
            };
            save_tui_onboarding_apply_config(&self.state_dir, marker, &overrides, git, max_active)
                .map_err(|error| format!("TUI config save failed: {error:#}"))?;
            if let Some(model) = &opencode_model {
                self.composer
                    .targets
                    .entry(InteractiveHarness::OpenCode)
                    .or_default()
                    .model = Some(model.clone());
            }
            save_tui_composer_config(&self.state_dir, &self.composer.config())
                .map_err(|error| format!("TUI config save failed: {error:#}"))?;
            Ok::<_, String>((config, overrides))
        })()
        .map_err(|error| {
            match crate::harness_config::restore_onboarding_review(
                &self.state_dir,
                (minimum, effort),
                previous_review,
            ) {
                Ok(()) => error,
                Err(restore) => format!("{error}. Restoring review settings failed: {restore:#}"),
            }
        })?;

        self.codex_trust_evaluation = evaluate_codex_trust(&self.state_dir, &config).ok();
        self.opencode_trust_evaluation =
            crate::opencode_trust::evaluate_opencode_trust(&self.state_dir, &config).ok();
        self.max_active_tasks_config = max_active;
        self.max_active_tasks = effective_max_active_tasks(max_active);
        self.forgra_config = config;
        self.workflow_overrides = overrides;
        self.remote_push_after_task_delivery = git.remote_push_after_task_delivery;
        self.config_warning = None;
        self.harness_limits_refresh_due = true;
        self.onboarding = None;
        self.status_message = Some("onboarding applied".to_owned());
        Ok(())
    }

    pub(super) fn render_onboarding(&mut self, frame: &mut Frame<'_>, area: Rect) {
        let Some(onboarding) = self.onboarding.as_ref() else {
            return;
        };
        let header_line = onboarding_header_line(onboarding, self.palette);
        let mut notices = Vec::new();
        match onboarding.git {
            OnboardingGit::Unavailable => notices.push("Git is unavailable. Install Git or add it to PATH, then restart Forgra."),
            OnboardingGit::NoRepository => notices.push("No usable Git repository detected. Open Forgra inside a Git repository to run workflows."),
            _ => {}
        }
        if !self.owns_workspace() {
            notices.push(
                "Saving requires workspace ownership. Esc dismisses onboarding for this session.",
            );
        }
        let width = usize::from(
            onboarding_available_extent(area.width)
                .saturating_sub(2 + 2 * ONBOARDING_CONTENT_HORIZONTAL_INSET)
                .max(1),
        );
        let warnings: Vec<_> = notices
            .into_iter()
            .flat_map(|text| wrap_display_columns(text, width))
            .map(|line| Line::styled(line, Style::default().fg(self.palette.warning)))
            .collect();
        let notice_rows = warnings.len();
        let mut body_lines = warnings;
        let focus = match onboarding.step {
            OnboardingStep::Setup => {
                self.onboarding_setup_lines(onboarding, width, &mut body_lines)
            }
            OnboardingStep::Tests => {
                body_lines.extend(self.onboarding_tests_lines(onboarding));
                0..0
            }
        };
        let footer_line = self.onboarding_footer_line(onboarding, None);
        let layout = onboarding_dialog_layout(area, &header_line, &body_lines, &footer_line);
        let scroll = if let Some(onboarding) = &mut self.onboarding {
            onboarding.notice_rows = notice_rows;
            if onboarding.step == OnboardingStep::Setup && onboarding.reveal_focus {
                let height = usize::from(layout.body_viewport_height.max(1));
                let end = focus.end.min(focus.start + height);
                onboarding.body_scroll = onboarding
                    .body_scroll
                    .clamp(end.saturating_sub(height), focus.start);
                onboarding.reveal_focus = false;
            }
            onboarding.clamp_body_scroll(layout.max_scroll);
            onboarding.body_scroll
        } else {
            0
        };
        let Some(onboarding) = self.onboarding.as_ref() else {
            return;
        };
        let scroll_indicator = onboarding_scroll_indicator(&layout, scroll);
        let footer_line = self.onboarding_footer_line(onboarding, scroll_indicator);

        frame.render_widget(Clear, layout.popup);
        let block = panel_block(ONBOARDING_TITLE, self.palette);
        frame.render_widget(block, layout.popup);
        frame.render_widget(
            Paragraph::new(header_line).style(self.palette.text_style()),
            layout.header_area,
        );
        let visible_body = body_lines
            .iter()
            .skip(scroll)
            .take(usize::from(layout.body_viewport_height))
            .cloned()
            .collect::<Vec<_>>();
        frame.render_widget(
            Paragraph::new(visible_body).style(self.palette.text_style()),
            layout.body_area,
        );
        frame.render_widget(
            Paragraph::new(footer_line).style(self.palette.text_style()),
            layout.footer_area,
        );
        self.layout.onboarding_body_hit = Some(OnboardingBodyHit {
            body_area: layout.body_area,
            viewport_height: layout.body_viewport_height,
            max_scroll: layout.max_scroll,
        });
    }

    fn onboarding_footer_line(
        &self,
        onboarding: &OnboardingWizard,
        scroll_indicator: Option<String>,
    ) -> Line<'static> {
        let mut spans = Vec::new();
        let muted = self.palette.muted_style();
        match onboarding.step {
            OnboardingStep::Setup => {
                spans.push(Span::styled("[Tab Focus] ", muted));
                let hint = match onboarding.setup_focus {
                    OnboardingSetupFocus::Automation => "[Arrows Mode] ",
                    OnboardingSetupFocus::Harnesses => "[Arrows] [Space Toggle] [P Primary] ",
                    OnboardingSetupFocus::OpenCodeModel => "[Enter Search] [Type Filter] ",
                    OnboardingSetupFocus::MaxActive => "[Arrows Count] [Space Default] ",
                    OnboardingSetupFocus::Effort => "[Arrows Effort] [Space Default] ",
                    OnboardingSetupFocus::Review => "[Arrows Impact] [Space Default] ",
                };
                spans.push(Span::styled(hint, muted));
                spans.push(Span::styled("[Enter/N Next]", muted));
            }
            OnboardingStep::Tests => {
                if onboarding.test_run_pending {
                    spans.push(Span::styled(
                        "[S Stop] ",
                        Style::default().fg(self.palette.warning),
                    ));
                    if let Some(indicator) = scroll_indicator {
                        spans.push(Span::styled(indicator, muted));
                    }
                    return Line::from(spans);
                }
                if onboarding.detection_pending {
                    spans.push(Span::styled(
                        "[Detecting] ",
                        Style::default().fg(self.palette.accent),
                    ));
                    spans.push(Span::styled(
                        "[S Stop] ",
                        Style::default().fg(self.palette.warning),
                    ));
                    spans.push(Span::styled("[Apply disabled] ", muted));
                    spans.push(Span::styled("[Backspace Back]", muted));
                    if let Some(indicator) = scroll_indicator {
                        spans.push(Span::styled(format!("  {indicator}"), muted));
                    }
                    return Line::from(spans);
                }
                spans.push(Span::styled("[E Edit] ", muted));
                spans.push(Span::styled("[A Add] ", muted));
                spans.push(Span::styled("[D/Delete Remove] ", muted));
                let apply_style = if onboarding.apply_enabled() {
                    Style::default().fg(self.palette.accent)
                } else {
                    muted
                };
                let apply_label = if onboarding.apply_enabled() {
                    "[P Apply] "
                } else {
                    "[Apply disabled] "
                };
                spans.push(Span::styled(apply_label, apply_style));
                spans.push(Span::styled("[Backspace Back]", muted));
            }
        }
        if let Some(indicator) = scroll_indicator {
            spans.push(Span::styled(format!("  {indicator}"), muted));
        }
        Line::from(spans)
    }

    fn onboarding_describe(&self, lines: &mut Vec<Line<'static>>, width: usize, text: &str) {
        for row in wrap_display_columns(text, width.saturating_sub(4).max(1)) {
            lines.push(Line::styled(
                format!("    {row}"),
                self.palette.muted_style(),
            ));
        }
    }

    fn push_onboarding_opencode_model_lines(
        &self,
        onboarding: &OnboardingWizard,
        width: usize,
        lines: &mut Vec<Line<'static>>,
    ) {
        let model_focused = onboarding.setup_focus == OnboardingSetupFocus::OpenCodeModel;
        let models = opencode_models(&self.model_catalog);
        let labels = opencode_model_labels(models, onboarding.opencode_model.as_deref());
        let selected_label = onboarding.opencode_model.as_deref().map(|selected| {
            models
                .iter()
                .position(|model| model.value == selected)
                .map(|index| labels[index].clone())
                .unwrap_or_else(|| {
                    labels
                        .last()
                        .cloned()
                        .unwrap_or_else(|| model_label(selected))
                })
        });
        let value = selected_label
            .as_deref()
            .unwrap_or("Select model (required)");
        let marker = if model_focused { ">" } else { " " };
        lines.push(Line::styled(
            format!("{marker} {:<25}{value}", "OpenCode model"),
            if model_focused {
                self.palette.selection_style()
            } else if onboarding.opencode_model.is_some() {
                self.palette.text_style()
            } else {
                Style::default().fg(self.palette.warning)
            },
        ));
        self.onboarding_describe(
            lines,
            width,
            "One explicit starting model seeds OpenCode chats and assigned roles. You can change it later.",
        );
        if model_focused && let Some(picker) = &onboarding.opencode_picker {
            lines.push(Line::from(vec![
                Span::styled("    Search  ", self.palette.muted_style()),
                Span::styled(
                    picker.query.clone(),
                    Style::default().fg(self.palette.accent),
                ),
                Span::styled("▌", Style::default().fg(self.palette.accent)),
            ]));
            let choices = picker.choices(models);
            if choices.is_empty() {
                lines.push(Line::styled(
                    "    No matching OpenCode models. Type provider/model and press Enter.",
                    self.palette.muted_style(),
                ));
            } else {
                let selected = picker.selected.unwrap_or(0).min(choices.len() - 1);
                for (index, model) in choices
                    .iter()
                    .enumerate()
                    .skip(selected.saturating_sub(4))
                    .take(10)
                {
                    let active = index == selected;
                    let label = models
                        .iter()
                        .position(|candidate| candidate.value == model.value)
                        .map(|index| labels[index].clone())
                        .unwrap_or_else(|| model_label(&model.value));
                    let label = match model.display.as_deref() {
                        Some(display) if display != model.value && display != label => {
                            format!("{label} ({display})")
                        }
                        _ => label,
                    };
                    lines.push(Line::styled(
                        format!("    {} {label}", if active { ">" } else { " " }),
                        if active {
                            self.palette.selection_style()
                        } else {
                            self.palette.text_style()
                        },
                    ));
                }
            }
        } else if model_focused {
            lines.push(Line::styled(
                "    Press Enter to search provider/model choices.",
                self.palette.muted_style(),
            ));
        }
    }

    fn onboarding_setup_lines(
        &self,
        onboarding: &OnboardingWizard,
        width: usize,
        lines: &mut Vec<Line<'static>>,
    ) -> std::ops::Range<usize> {
        let mut focused = lines.len()..lines.len() + 1;
        let automation_focused = onboarding.setup_focus == OnboardingSetupFocus::Automation;
        let choices = [
            OnboardingAutomationChoice::Manual,
            OnboardingAutomationChoice::SemiAuto,
            OnboardingAutomationChoice::Auto,
        ];
        lines.push(Line::from(Span::styled(
            if automation_focused {
                "> Automation"
            } else {
                "  Automation"
            },
            if automation_focused {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                self.palette.muted_style()
            },
        )));
        for choice in choices {
            let start = lines.len();
            let selected = choice == onboarding.automation;
            let style = if selected && automation_focused {
                self.palette.selection_style()
            } else if selected {
                Style::default().fg(self.palette.accent)
            } else {
                self.palette.text_style()
            };
            lines.push(Line::from(vec![
                Span::styled(if selected { "> " } else { "  " }, style),
                Span::styled(choice.label(), style),
            ]));
            self.onboarding_describe(lines, width, choice.subtitle());
            if selected && automation_focused {
                focused = start..lines.len();
            }
        }
        lines.push(Line::from(""));

        let harness_focused = onboarding.setup_focus == OnboardingSetupFocus::Harnesses;
        let header_style = if harness_focused {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            self.palette.muted_style()
        };
        let harness_width = onboarding
            .harnesses
            .iter()
            .map(|choice| display_width(choice.harness.display_name()))
            .max()
            .unwrap_or(0)
            .max(display_width("Harness"));
        let state_width = onboarding
            .harnesses
            .iter()
            .map(|choice| display_width(onboarding_harness_marker(onboarding, choice)))
            .max()
            .unwrap_or(0)
            .max(display_width("State"));
        let version_width = onboarding
            .harnesses
            .iter()
            .map(|choice| display_width(&choice.version))
            .max()
            .unwrap_or(0)
            .max(display_width("Version"));
        lines.push(Line::from(vec![
            Span::styled(if harness_focused { "> " } else { "  " }, header_style),
            Span::styled(
                pad_display_width("Harness", harness_width),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(
                pad_display_width("State", state_width),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(
                pad_display_width("Version", version_width),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::styled("  Readiness", Style::default().add_modifier(Modifier::BOLD)),
        ]));
        for (index, choice) in onboarding.harnesses.iter().enumerate() {
            let selected = index == onboarding.selected_harness;
            let marker = onboarding_harness_marker(onboarding, choice);
            if selected && harness_focused {
                focused = lines.len()..lines.len() + 1;
            }
            let style = if selected && harness_focused {
                self.palette.selection_style()
            } else if choice.available {
                self.palette.text_style()
            } else {
                self.palette.muted_style()
            };
            lines.push(Line::from(Span::styled(
                format!(
                    "  {}  {}  {}  {}",
                    pad_display_width(choice.harness.display_name(), harness_width),
                    pad_display_width(marker, state_width),
                    pad_display_width(&choice.version, version_width),
                    self.doctor_report
                        .as_ref()
                        .and_then(|report| report
                            .harnesses
                            .iter()
                            .find(|h| h.name == choice.harness.harness_id()))
                        .map_or("", |h| match h.readiness() {
                            crate::doctor::Readiness::Ready => "ready",
                            crate::doctor::Readiness::Unknown => "unknown",
                            crate::doctor::Readiness::Attention => "check Doctor",
                            crate::doctor::Readiness::Unavailable => "",
                        }),
                ),
                style,
            )));
        }
        lines.push(Line::from(""));
        if onboarding.uses_opencode() {
            let start = lines.len();
            self.push_onboarding_opencode_model_lines(onboarding, width, lines);
            if onboarding.setup_focus == OnboardingSetupFocus::OpenCodeModel {
                focused = start..lines.len();
            }
            lines.push(Line::from(""));
        }
        let suffix = if onboarding.max_active.is_none() {
            "  default"
        } else {
            ""
        };
        let count = onboarding.active_count();
        let noun = if count == 1 { "task" } else { "tasks" };
        let limit = if onboarding.max_active.is_none() {
            format!(
                "Up to {count} {noun} at once, based on half the available CPUs, rounded down (minimum 1)."
            )
        } else {
            format!("Up to {count} {noun} at once. This limit stays fixed.")
        };
        for (focus, label, value, description) in [
            (
                OnboardingSetupFocus::MaxActive,
                "Max active tasks",
                format!("{count}{suffix}"),
                limit.as_str(),
            ),
            (
                OnboardingSetupFocus::Review,
                "Minimum review impact",
                format!("{:?}", onboarding.minimum),
                match onboarding.minimum {
                    ReviewImpact::Low => "All review findings block progress.",
                    ReviewImpact::Medium => "Medium and High findings block progress.",
                    ReviewImpact::High => "Only High findings block progress.",
                },
            ),
            (
                OnboardingSetupFocus::Effort,
                "Review rework effort",
                onboarding.effort.label().to_string(),
                match onboarding.effort {
                    ReviewReworkEffort::Same => {
                        "Uses the original implementation effort for every repair."
                    }
                    ReviewReworkEffort::Adaptive => {
                        "Raises effort when possible for 2+ High findings, 5+ High or Medium findings combined, or a repeated High finding."
                    }
                    ReviewReworkEffort::AlwaysHigher => {
                        "Raises effort by one supported level for every repair, up to the limit."
                    }
                },
            ),
        ] {
            let start = lines.len();
            let selected = focus == onboarding.setup_focus;
            let marker = if selected { ">" } else { " " };
            lines.push(Line::styled(
                format!("{marker} {label:<25}{value}"),
                if selected {
                    self.palette.selection_style()
                } else {
                    self.palette.text_style()
                },
            ));
            self.onboarding_describe(lines, width, description);
            if selected {
                focused = start..lines.len();
            }
        }
        focused
    }

    fn onboarding_project_detection_lines(
        &self,
        onboarding: &OnboardingWizard,
    ) -> Vec<Line<'static>> {
        let defaults_status = onboarding_detection_defaults_status(onboarding);
        let defaults_line = if onboarding.detection_pending {
            Line::from(vec![
                Span::styled("Defaults  ", self.palette.muted_style()),
                Span::styled(
                    tui_running_status_icon(self.icon_mode, tui_running_status_frame()),
                    Style::default()
                        .fg(self.palette.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
                Span::styled(defaults_status, Style::default().fg(self.palette.accent)),
            ])
        } else {
            Line::from(vec![
                Span::styled("Defaults  ", self.palette.muted_style()),
                Span::raw(defaults_status),
            ])
        };
        let mut lines = vec![
            Line::from(vec![
                Span::styled("Project  ", self.palette.muted_style()),
                Span::raw(onboarding.detection_result.project_type_label.clone()),
            ]),
            defaults_line,
            Line::from(vec![
                Span::styled("Source   ", self.palette.muted_style()),
                Span::raw(onboarding.detection_result.source.clone()),
            ]),
        ];
        if let Some(setup) = &onboarding.detection_result.environment_setup {
            lines.push(Line::from(vec![
                Span::styled("Environment  ", self.palette.muted_style()),
                Span::raw(setup.display_label()),
            ]));
        }
        if !onboarding.detection_result.rationale.trim().is_empty() {
            lines.extend(onboarding_reason_lines(
                &onboarding.detection_result.rationale,
                self.palette.muted_style(),
            ));
        }
        if let Some(warning) = &onboarding.detection_warning {
            lines.push(Line::from(Span::styled(
                warning.clone(),
                Style::default().fg(self.palette.warning),
            )));
        }
        lines
    }

    fn onboarding_tests_lines(&self, onboarding: &OnboardingWizard) -> Vec<Line<'static>> {
        let mut lines = self.onboarding_project_detection_lines(onboarding);
        for &warning in native_approval_warnings(onboarding) {
            lines.push(Line::styled(
                warning,
                Style::default().fg(self.palette.warning),
            ));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "Test Commands",
            Style::default().add_modifier(Modifier::BOLD),
        )));
        for (index, command) in onboarding.test_commands.iter().enumerate() {
            let selected = index == onboarding.selected_command;
            let command_selected = selected && !onboarding.test_run_pending;
            let style = if onboarding.detection_pending {
                self.palette.muted_style()
            } else if command_selected {
                self.palette.selection_style()
            } else {
                self.palette.text_style()
            };
            let mut spans = vec![Span::styled(
                if command_selected { "> " } else { "  " },
                style,
            )];
            if let Some(status) = onboarding_command_status(onboarding, index, command) {
                let (icon, icon_style) = self.onboarding_command_status_icon(status);
                spans.push(Span::styled(icon, icon_style));
                spans.push(Span::styled(" ", style));
            }
            spans.push(Span::styled(command_line(command), style));
            lines.push(Line::from(spans));
        }
        if onboarding.test_commands.is_empty() {
            lines.push(Line::from(Span::styled(
                if onboarding.command_source == CommandSource::Omitted {
                    "Existing tests will be preserved unless you edit this list."
                } else {
                    "No commands configured"
                },
                self.palette.muted_style(),
            )));
        }
        if let Some(value) = &onboarding.editing_command {
            lines.push(Line::from(""));
            lines.push(Line::from(vec![
                Span::styled("Edit  ", self.palette.muted_style()),
                Span::styled(value.clone(), Style::default().fg(self.palette.accent)),
            ]));
        }
        if onboarding.test_run_pending {
            lines.push(Line::from(""));
            let message = match onboarding.test_run_phase {
                Some(OnboardingTestRunPhase::CargoTestFallback) => {
                    "nextest unavailable, retrying tests with cargo test...".to_owned()
                }
                Some(OnboardingTestRunPhase::HarnessRepair) => {
                    let harness = onboarding
                        .primary_harness
                        .map(|harness| harness.display_name())
                        .unwrap_or("primary harness");
                    format!("asking {harness} to revise tests and retrying once...")
                }
                _ => "running test commands before saving onboarding...".to_owned(),
            };
            lines.push(Line::from(Span::styled(
                message,
                Style::default().fg(self.palette.accent),
            )));
        } else if let Some(error) = &onboarding.test_run_error {
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                error.clone(),
                Style::default().fg(self.palette.warning),
            )));
        } else if let Some(result) = &onboarding.last_test_result {
            lines.push(Line::from(""));
            lines.push(Line::from(Span::raw(result.summary.clone())));
        }
        lines
    }

    fn onboarding_command_status_icon(
        &self,
        status: OnboardingCommandStatus,
    ) -> (&'static str, Style) {
        match status {
            OnboardingCommandStatus::NotStarted => (" ", self.palette.text_style()),
            OnboardingCommandStatus::Running => (
                tui_running_status_icon(self.icon_mode, tui_running_status_frame()),
                Style::default()
                    .fg(self.palette.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            OnboardingCommandStatus::Success => (
                tui_success_status_icon(self.icon_mode),
                Style::default().fg(self.palette.success),
            ),
            OnboardingCommandStatus::Failed => (
                tui_failure_status_icon(self.icon_mode),
                Style::default().fg(self.palette.error),
            ),
        }
    }
}

pub(super) fn onboarding_dialog_layout(
    area: Rect,
    header_line: &Line<'_>,
    body_lines: &[Line<'_>],
    footer_line: &Line<'_>,
) -> OnboardingDialogLayout {
    if area.width == 0 || area.height == 0 {
        return OnboardingDialogLayout {
            popup: Rect {
                x: area.x,
                y: area.y,
                width: 0,
                height: 0,
            },
            header_area: Rect {
                x: area.x,
                y: area.y,
                width: 0,
                height: 0,
            },
            body_area: Rect {
                x: area.x,
                y: area.y,
                width: 0,
                height: 0,
            },
            footer_area: Rect {
                x: area.x,
                y: area.y,
                width: 0,
                height: 0,
            },
            body_viewport_height: 0,
            body_line_count: body_lines.len(),
            max_scroll: 0,
        };
    }

    let body_line_count = body_lines.len();
    let body_line_count_u16 = body_line_count.min(usize::from(u16::MAX)) as u16;
    let available_height = onboarding_available_extent(area.height);
    let desired_height = body_line_count_u16
        .saturating_add(ONBOARDING_HEADER_HEIGHT)
        .saturating_add(ONBOARDING_FOOTER_HEIGHT)
        .saturating_add(ONBOARDING_SEPARATOR_ROWS)
        .saturating_add(2)
        .saturating_add(ONBOARDING_CONTENT_VERTICAL_INSET.saturating_mul(2));
    let popup_height = desired_height.min(available_height).max(1).min(area.height);
    let inner_height = popup_height
        .saturating_sub(2)
        .saturating_sub(ONBOARDING_CONTENT_VERTICAL_INSET.saturating_mul(2));
    let header_height = ONBOARDING_HEADER_HEIGHT.min(inner_height);
    let footer_height = if inner_height > header_height {
        ONBOARDING_FOOTER_HEIGHT.min(inner_height.saturating_sub(header_height))
    } else {
        0
    };
    let body_min_height =
        if body_line_count > 0 && inner_height > header_height.saturating_add(footer_height) {
            1
        } else {
            0
        };
    let separator_rows = inner_height
        .saturating_sub(header_height)
        .saturating_sub(footer_height)
        .saturating_sub(body_min_height)
        .min(ONBOARDING_SEPARATOR_ROWS);
    let header_body_gap = separator_rows.min(1);
    let body_footer_gap = separator_rows.saturating_sub(header_body_gap);
    let body_viewport_height = inner_height
        .saturating_sub(header_height)
        .saturating_sub(header_body_gap)
        .saturating_sub(body_footer_gap)
        .saturating_sub(footer_height);
    let max_scroll = body_line_count.saturating_sub(usize::from(body_viewport_height));
    let indicator_width = if max_scroll > 0 {
        display_width(&format!(
            "{}-{}/{}",
            body_line_count, body_line_count, body_line_count
        ))
        .saturating_add(2)
    } else {
        0
    };

    let content_width = [
        display_width(ONBOARDING_TITLE),
        line_display_width(header_line),
        body_lines
            .iter()
            .map(line_display_width)
            .max()
            .unwrap_or_default(),
        line_display_width(footer_line).saturating_add(indicator_width),
    ]
    .into_iter()
    .max()
    .unwrap_or_default();
    let available_width = onboarding_available_extent(area.width);
    let desired_width = (content_width.min(usize::from(u16::MAX)) as u16)
        .saturating_add(2)
        .saturating_add(ONBOARDING_CONTENT_HORIZONTAL_INSET.saturating_mul(2));
    let popup_width = desired_width.min(available_width).max(1).min(area.width);
    let popup = centered_rect(popup_width, popup_height, area);
    let inner = inset_rect(
        inner_panel_rect(popup),
        ONBOARDING_CONTENT_HORIZONTAL_INSET,
        ONBOARDING_CONTENT_VERTICAL_INSET,
    );
    let header_area = Rect {
        x: inner.x,
        y: inner.y,
        width: inner.width,
        height: header_height,
    };
    let body_area = Rect {
        x: inner.x,
        y: inner
            .y
            .saturating_add(header_height)
            .saturating_add(header_body_gap),
        width: inner.width,
        height: body_viewport_height,
    };
    let footer_area = Rect {
        x: inner.x,
        y: body_area
            .y
            .saturating_add(body_area.height)
            .saturating_add(body_footer_gap),
        width: inner.width,
        height: footer_height,
    };

    OnboardingDialogLayout {
        popup,
        header_area,
        body_area,
        footer_area,
        body_viewport_height,
        body_line_count,
        max_scroll,
    }
}

fn onboarding_header_line(onboarding: &OnboardingWizard, palette: ThemePalette) -> Line<'static> {
    Line::from(vec![
        Span::styled(
            format!("Step {} of 2  ", onboarding.step.ordinal()),
            palette.muted_style(),
        ),
        Span::styled(
            onboarding.step.title(),
            Style::default().add_modifier(Modifier::BOLD),
        ),
    ])
}

fn onboarding_scroll_indicator(layout: &OnboardingDialogLayout, scroll: usize) -> Option<String> {
    if layout.max_scroll == 0 || layout.body_viewport_height == 0 || layout.body_line_count == 0 {
        return None;
    }
    let start = scroll.saturating_add(1).min(layout.body_line_count);
    let end = scroll
        .saturating_add(usize::from(layout.body_viewport_height))
        .min(layout.body_line_count)
        .max(start);
    Some(format!("{start}-{end}/{}", layout.body_line_count))
}

fn onboarding_detection_defaults_status(onboarding: &OnboardingWizard) -> String {
    if onboarding.detection_pending {
        let harness = onboarding
            .primary_harness
            .map(|harness| harness.display_name())
            .unwrap_or("primary harness");
        format!("asking {harness} for better test commands...")
    } else {
        "ready".to_owned()
    }
}

fn native_approval_warnings(onboarding: &OnboardingWizard) -> &'static [&'static str] {
    const WARNING: &str = "Auto (Native) lets providers approve actions outside this workspace.";
    if onboarding.automation != OnboardingAutomationChoice::SemiAuto {
        return &[];
    }
    match (
        onboarding.uses_opencode(),
        onboarding.enables(HarnessKind::Antigravity),
    ) {
        (true, false) => &[
            WARNING,
            "OpenCode uses local permissions. F7 copy opencode auth login · F6 Check again.",
        ],
        (true, true) => &[
            WARNING,
            "Antigravity may edit other repositories; OpenCode uses its local permissions.",
        ],
        (false, _) => &[WARNING, "Antigravity may edit other repositories."],
    }
}

fn onboarding_command_body_offset(onboarding: &OnboardingWizard) -> usize {
    onboarding.notice_rows
        + onboarding_project_detection_line_count(onboarding).saturating_add(2)
        + native_approval_warnings(onboarding).len()
}

fn onboarding_project_detection_line_count(onboarding: &OnboardingWizard) -> usize {
    let mut count = 3;
    if onboarding.detection_result.environment_setup.is_some() {
        count += 1;
    }
    let rationale = onboarding.detection_result.rationale.trim();
    if !rationale.is_empty() {
        count += wrap_display_columns(rationale, ONBOARDING_REASON_WRAP_COLUMNS).len();
    }
    if onboarding.detection_warning.is_some() {
        count += 1;
    }
    count
}

fn onboarding_reason_lines(rationale: &str, muted: Style) -> Vec<Line<'static>> {
    let prefix = "Reason   ";
    let indent = " ".repeat(display_width(prefix));
    wrap_display_columns(rationale.trim(), ONBOARDING_REASON_WRAP_COLUMNS)
        .into_iter()
        .enumerate()
        .map(|(index, line)| {
            if index == 0 {
                Line::from(vec![
                    Span::styled(prefix.to_owned(), muted),
                    Span::raw(line),
                ])
            } else {
                Line::from(vec![Span::raw(indent.clone()), Span::raw(line)])
            }
        })
        .collect()
}

fn wrap_display_columns(text: &str, width: usize) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    if width == 0 {
        return vec![String::new()];
    }

    let mut lines = Vec::new();
    for source_line in text.lines() {
        let mut remaining = source_line.trim();
        while !remaining.is_empty() && display_width(remaining) > width {
            let mut current_width: usize = 0;
            let mut end = 0;
            let mut last_break = None;
            for (byte_index, ch) in remaining.char_indices() {
                let next_width = current_width.saturating_add(char_display_width(ch));
                if next_width > width {
                    break;
                }
                current_width = next_width;
                end = byte_index + ch.len_utf8();
                if ch.is_whitespace() {
                    last_break = Some(byte_index);
                }
            }

            let split = last_break.filter(|index| *index > 0).unwrap_or(end);
            if split == 0 {
                break;
            }
            let line = remaining[..split].trim_end();
            if !line.is_empty() {
                lines.push(line.to_owned());
            }
            remaining = remaining[split..].trim_start();
        }
        if !remaining.is_empty() || lines.is_empty() {
            lines.push(remaining.to_owned());
        }
    }

    lines
}

fn char_display_width(ch: char) -> usize {
    let mut buffer = [0; 4];
    display_width(ch.encode_utf8(&mut buffer))
}

fn onboarding_command_status(
    onboarding: &OnboardingWizard,
    index: usize,
    command: &[String],
) -> Option<OnboardingCommandStatus> {
    if onboarding.test_run_pending {
        return Some(
            onboarding
                .test_run_command_statuses
                .get(index)
                .copied()
                .unwrap_or(OnboardingCommandStatus::NotStarted),
        );
    }
    if onboarding.test_run_command_statuses.len() == onboarding.test_commands.len() {
        return onboarding.test_run_command_statuses.get(index).copied();
    }
    if let Some(status) = onboarding.test_run_command_statuses.get(index).copied()
        && status != OnboardingCommandStatus::NotStarted
    {
        return Some(status);
    }
    if let Some(result) = &onboarding.last_test_result
        && !result.passed
        && let Some(command_result) = result
            .commands
            .get(index)
            .filter(|candidate| candidate.command == command)
            .or_else(|| {
                result
                    .commands
                    .iter()
                    .find(|candidate| candidate.command == command)
            })
    {
        return Some(if command_result.success {
            OnboardingCommandStatus::Success
        } else {
            OnboardingCommandStatus::Failed
        });
    }
    onboarding.test_run_error.as_ref().and_then(|error| {
        (error != ONBOARDING_TEST_RUN_STOPPED_MESSAGE).then_some(OnboardingCommandStatus::Failed)
    })
}

fn onboarding_statuses_from_result(
    commands: &[Vec<String>],
    result: &RunTestsResult,
) -> Vec<OnboardingCommandStatus> {
    commands
        .iter()
        .enumerate()
        .map(|(index, command)| {
            result
                .commands
                .get(index)
                .filter(|candidate| candidate.command == *command)
                .or_else(|| {
                    result
                        .commands
                        .iter()
                        .find(|candidate| candidate.command == *command)
                })
                .map(|command_result| {
                    if command_result.success {
                        OnboardingCommandStatus::Success
                    } else {
                        OnboardingCommandStatus::Failed
                    }
                })
                .unwrap_or(OnboardingCommandStatus::NotStarted)
        })
        .collect()
}

fn onboarding_result_matching_commands<'a>(
    commands: &[Vec<String>],
    outcome: &'a OnboardingTestRunOutcome,
) -> Option<&'a RunTestsResult> {
    outcome
        .result
        .as_ref()
        .filter(|result| onboarding_result_commands_match(commands, result))
        .or_else(|| {
            outcome
                .initial_result
                .as_ref()
                .filter(|result| onboarding_result_commands_match(commands, result))
        })
}

fn onboarding_result_commands_match(commands: &[Vec<String>], result: &RunTestsResult) -> bool {
    result.commands.len() == commands.len()
        && result
            .commands
            .iter()
            .zip(commands)
            .all(|(result, command)| result.command == *command)
}

fn onboarding_first_failed_command_index(onboarding: &OnboardingWizard) -> Option<usize> {
    onboarding
        .test_run_command_statuses
        .iter()
        .position(|status| *status == OnboardingCommandStatus::Failed)
        .or_else(|| {
            onboarding.test_run_error.as_ref().and_then(|error| {
                (error != ONBOARDING_TEST_RUN_STOPPED_MESSAGE
                    && !onboarding.test_commands.is_empty())
                .then_some(0)
            })
        })
}

fn onboarding_available_extent(extent: u16) -> u16 {
    if extent > ONBOARDING_DIALOG_MARGIN {
        extent.saturating_sub(ONBOARDING_DIALOG_MARGIN)
    } else {
        extent
    }
}

fn line_display_width(line: &Line<'_>) -> usize {
    line.spans
        .iter()
        .map(|span| display_width(span.content.as_ref()))
        .sum()
}

fn onboarding_harness_marker(
    onboarding: &OnboardingWizard,
    choice: &OnboardingHarnessChoice,
) -> &'static str {
    if !choice.available {
        "missing"
    } else if onboarding.primary_harness == Some(choice.harness) && choice.enabled {
        "primary"
    } else if choice.enabled {
        "enabled"
    } else {
        "disabled"
    }
}

fn is_onboarding_stop_key(key: KeyEvent) -> bool {
    matches!(key.code, KeyCode::Char('s') | KeyCode::Char('S')) && key.modifiers.is_empty()
}

impl TuiApp {
    fn onboarding_plan_profile(&mut self) -> Option<HarnessProfile> {
        if let Err(error) = crate::runtime_config::check_launch_harness_settings(&self.state_dir) {
            self.error_message = Some(error.to_string());
            return None;
        }
        let (config, _) = load_forgra_config(&self.state_dir);
        let configured_role_profile =
            crate::harness_config::profile_for_role(&config, HarnessRole::WorkflowPlan).is_some();
        let selected_opencode_model = self
            .onboarding
            .as_ref()
            .and_then(|onboarding| onboarding.opencode_model.clone());
        let onboarding_opencode = self.onboarding.as_ref().is_some_and(|onboarding| {
            onboarding
                .primary_harness
                .is_some_and(|primary| primary.real_kind() == HarnessKind::OpenCode)
        });
        let mut profile =
            effective_profile_for_role(&config, &self.model_catalog, HarnessRole::WorkflowPlan);
        if !configured_role_profile
            && onboarding_opencode
            && profile.harness.real_kind() != HarnessKind::OpenCode
        {
            profile.harness = HarnessKind::OpenCode;
            profile.model = None;
            profile.effort = None;
            profile.codex_service_tier = None;
            profile.codex_sandbox = None;
        }
        match profile.harness.real_kind() {
            HarnessKind::Codex => {
                profile.model = Some("gpt-6.2-sol".to_owned());
                profile.effort = Some("high".to_owned());
            }
            HarnessKind::OpenCode => {
                if let Some(model) = selected_opencode_model {
                    profile.model = Some(model);
                    profile.effort = None;
                }
            }
            _ => {}
        }
        Some(profile)
    }
}

pub(super) async fn detect_project_with_harness(
    base: Utf8PathBuf,
    primary_harness: HarnessKind,
    harness_options: HarnessOptions,
    adapters: HarnessAdapterMap,
    cancellation_token: CancellationToken,
) -> ProjectDetectionResult {
    let local = detect_project_locally(&base);
    match prompt_project_detection(
        &base,
        primary_harness,
        harness_options,
        &local,
        adapters,
        cancellation_token,
    )
    .await
    {
        Ok(mut result) if validate_project_detection_commands(&result.commands).is_ok() => {
            result.environment_setup = local.environment_setup;
            result
        }
        Ok(result) => {
            let mut fallback = local;
            fallback.source = format!(
                "{}; {} returned invalid commands for {}",
                fallback.source,
                primary_harness.harness_id(),
                result.project_type_label
            );
            fallback
        }
        Err(error) => {
            let mut fallback = local;
            fallback.source = format!(
                "{}; {} prompt failed: {error:#}",
                fallback.source,
                primary_harness.harness_id()
            );
            fallback
        }
    }
}

async fn prompt_project_detection(
    base: &Utf8Path,
    primary_harness: HarnessKind,
    harness_options: HarnessOptions,
    local: &ProjectDetectionResult,
    adapters: HarnessAdapterMap,
    cancellation_token: CancellationToken,
) -> Result<ProjectDetectionResult> {
    let prompt = PromptCatalog::load_for_target(base)?.render(
        "tui.onboarding.project_detection",
        None,
        &crate::prompt_catalog::PromptValues::new()
            .with("target", base.to_string())
            .with("local_project_type", local.project_type_label.clone())
            .with(
                "local_commands",
                local
                    .commands
                    .iter()
                    .map(|command| command_line(command))
                    .collect::<Vec<_>>()
                    .join("; "),
            )
            .with("root_files", root_file_summary(base)),
    )?;
    let request = HarnessRequest {
        harness: primary_harness,
        harness_role: Some(HarnessRole::WorkflowPlan),
        step_id: ONBOARDING_DETECTION_STEP_ID.to_owned(),
        skill: None,
        skill_source: None,
        prompt: prompt.clone(),
        image_attachments: Vec::new(),
        cwd: base.to_path_buf(),
        output_schema: project_detection_schema(),
        output_format: StepArtifactFormat::Json,
        timeout: ONBOARDING_DETECTION_TIMEOUT,
        mode: StepMode::ReadOnly,
        permission: PermissionPosture::ReadOnly,
        options: harness_options,
        execution: HarnessExecution::new(
            HarnessExecutionControl::new(cancellation_token, 0),
            HarnessExecutionOutput::default(),
            HarnessExecutionWorkspace::default(),
        ),
    };
    let result = crate::structured_output::execute_direct_v2::<ProjectDetectionResult, _>(
        &adapters,
        request,
        &prompt,
        |result| {
            validate_project_detection_commands(&result.commands)?;
            if result.project_type_label.trim().is_empty() || result.source.trim().is_empty() {
                bail!("project detection labels must be non-empty");
            }
            Ok(())
        },
    )
    .await?
    .parsed;
    Ok(ProjectDetectionResult {
        project_type_label: normalized_detection_label(&result.project_type_label),
        commands: result.commands,
        source: normalized_detection_label(&result.source),
        rationale: result.rationale.trim().to_owned(),
        environment_setup: None,
    })
}

fn project_detection_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "required": ["project_type_label", "commands", "source"],
        "properties": {
            "project_type_label": { "type": "string" },
            "commands": {
                "type": "array",
                "items": {
                    "type": "array",
                    "minItems": 1,
                    "items": { "type": "string", "minLength": 1 }
                }
            },
            "source": { "type": "string" },
            "rationale": { "type": "string" }
        },
        "additionalProperties": false
    })
}

async fn run_onboarding_tests_with_progress<F>(
    context: OnboardingTestRunContext,
    commands: Vec<Vec<String>>,
    mut on_progress: F,
) -> OnboardingTestRunOutcome
where
    F: FnMut(OnboardingTestRunProgress),
{
    let initial = run_onboarding_test_commands(
        &context.base,
        &commands,
        context.environment_setup.as_ref(),
        OnboardingTestRunPhase::InitialTests,
        &context.cancellation_token,
        &mut on_progress,
    )
    .await;
    match initial {
        Ok(result) if context.cancellation_token.is_cancelled() => {
            onboarding_test_run_stopped_outcome(
                OnboardingTestRunPhase::InitialTests,
                commands,
                Some(result.clone()),
                Some(result),
            )
        }
        Ok(result) if result.passed => OnboardingTestRunOutcome {
            phase: OnboardingTestRunPhase::InitialTests,
            commands,
            result: Some(result),
            initial_result: None,
            error: None,
        },
        Ok(result) => {
            if context.cancellation_token.is_cancelled() {
                return onboarding_test_run_stopped_outcome(
                    OnboardingTestRunPhase::InitialTests,
                    commands,
                    Some(result.clone()),
                    Some(result),
                );
            }
            repair_and_retry_onboarding_tests(
                context,
                commands,
                OnboardingInitialTestFailure {
                    result: Some(result),
                    error: None,
                },
                &mut on_progress,
            )
            .await
        }
        Err(error) => {
            let message = format!("{error:#}");
            if context.cancellation_token.is_cancelled()
                || crate::task_runner::is_user_abort_error(&message)
            {
                return onboarding_test_run_stopped_outcome(
                    OnboardingTestRunPhase::InitialTests,
                    commands,
                    None,
                    None,
                );
            }
            repair_and_retry_onboarding_tests(
                context,
                commands,
                OnboardingInitialTestFailure {
                    result: None,
                    error: Some(message),
                },
                &mut on_progress,
            )
            .await
        }
    }
}

fn missing_cargo_nextest(result: &TestCommandResult) -> bool {
    !result.success
        && result.status_code == Some(101)
        && result.command.first().is_some_and(|program| {
            matches!(
                Utf8Path::new(program).file_name(),
                Some("cargo" | "cargo.exe" | "cargo.cmd")
            )
        })
        && result
            .stderr
            .lines()
            .chain(result.stdout.lines())
            .any(|line| sanitize_plain_text(line).trim() == "error: no such command: `nextest`")
}

async fn repair_and_retry_onboarding_tests<F>(
    context: OnboardingTestRunContext,
    mut commands: Vec<Vec<String>>,
    initial_failure: OnboardingInitialTestFailure,
    on_progress: &mut F,
) -> OnboardingTestRunOutcome
where
    F: FnMut(OnboardingTestRunProgress),
{
    if context.cancellation_token.is_cancelled() {
        return onboarding_test_run_stopped_outcome(
            OnboardingTestRunPhase::InitialTests,
            commands,
            initial_failure.result.clone(),
            initial_failure.result.clone(),
        );
    }
    let missing_nextest: Vec<_> = initial_failure
        .result
        .iter()
        .flat_map(|result| result.commands.iter().enumerate())
        .filter(|(_, result)| missing_cargo_nextest(result))
        .collect();
    if !missing_nextest.is_empty() {
        // Only the plain run has an unambiguous replacement. Keep aliases and
        // custom selectors intact for the user to review.
        if missing_nextest
            .iter()
            .any(|(_, result)| result.command[1..] != ["nextest", "run"])
        {
            return OnboardingTestRunOutcome {
                phase: OnboardingTestRunPhase::InitialTests,
                commands,
                result: initial_failure.result,
                initial_result: None,
                error: Some(
                    "Install cargo-nextest or edit the test command to use cargo test.".to_owned(),
                ),
            };
        }
        for (index, _) in missing_nextest.into_iter().rev() {
            let fallback = vec![commands[index][0].clone(), "test".to_owned()];
            if commands.contains(&fallback) {
                commands.remove(index);
            } else {
                commands[index] = fallback;
            }
        }
        return retry_onboarding_tests(
            context,
            commands,
            initial_failure.result,
            OnboardingTestRunPhase::CargoTestFallback,
            on_progress,
        )
        .await;
    }
    on_progress(OnboardingTestRunProgress::RepairStarted {
        result: initial_failure.result.clone(),
        error: initial_failure.error.clone(),
    });
    let repair_result = repair_onboarding_test_commands(
        &context,
        &commands,
        initial_failure.result.as_ref(),
        initial_failure.error.as_deref(),
    )
    .await;
    let repaired_commands = match repair_result {
        Ok(commands) => commands,
        Err(error) => {
            let message = format!("{error:#}");
            if context.cancellation_token.is_cancelled()
                || crate::task_runner::is_user_abort_error(&message)
            {
                return onboarding_test_run_stopped_outcome(
                    OnboardingTestRunPhase::HarnessRepair,
                    commands,
                    initial_failure.result.clone(),
                    initial_failure.result.clone(),
                );
            }
            return OnboardingTestRunOutcome {
                phase: OnboardingTestRunPhase::HarnessRepair,
                commands,
                result: initial_failure.result.clone(),
                initial_result: initial_failure.result.clone(),
                error: Some(format!("Test command repair failed: {message}")),
            };
        }
    };
    retry_onboarding_tests(
        context,
        repaired_commands,
        initial_failure.result,
        OnboardingTestRunPhase::HarnessRepair,
        on_progress,
    )
    .await
}

async fn retry_onboarding_tests(
    context: OnboardingTestRunContext,
    commands: Vec<Vec<String>>,
    initial_result: Option<RunTestsResult>,
    phase: OnboardingTestRunPhase,
    on_progress: &mut impl FnMut(OnboardingTestRunProgress),
) -> OnboardingTestRunOutcome {
    if context.cancellation_token.is_cancelled() {
        return onboarding_test_run_stopped_outcome(
            phase,
            commands,
            initial_result.clone(),
            initial_result,
        );
    }
    on_progress(OnboardingTestRunProgress::RevisedCommandsReady {
        phase,
        commands: commands.clone(),
    });
    match run_onboarding_test_commands(
        &context.base,
        &commands,
        context.environment_setup.as_ref(),
        phase,
        &context.cancellation_token,
        on_progress,
    )
    .await
    {
        Ok(result) if context.cancellation_token.is_cancelled() => {
            onboarding_test_run_stopped_outcome(phase, commands, Some(result), initial_result)
        }
        Ok(result) => {
            let error = (!result.passed)
                .then(|| concise_test_failure("Revised tests still failed", &result));
            OnboardingTestRunOutcome {
                phase,
                commands,
                result: Some(result),
                initial_result,
                error,
            }
        }
        Err(error) => {
            let message = format!("{error:#}");
            if context.cancellation_token.is_cancelled()
                || crate::task_runner::is_user_abort_error(&message)
            {
                onboarding_test_run_stopped_outcome(
                    phase,
                    commands,
                    initial_result.clone(),
                    initial_result,
                )
            } else {
                OnboardingTestRunOutcome {
                    phase,
                    commands,
                    result: None,
                    initial_result,
                    error: Some(format!("Revised test run failed: {message}")),
                }
            }
        }
    }
}

fn onboarding_test_run_stopped_outcome(
    phase: OnboardingTestRunPhase,
    commands: Vec<Vec<String>>,
    result: Option<RunTestsResult>,
    initial_result: Option<RunTestsResult>,
) -> OnboardingTestRunOutcome {
    OnboardingTestRunOutcome {
        phase,
        commands,
        result,
        initial_result,
        error: Some(ONBOARDING_TEST_RUN_STOPPED_MESSAGE.to_owned()),
    }
}

async fn run_onboarding_test_commands(
    base: &Utf8Path,
    commands: &[Vec<String>],
    environment_setup: Option<&ProjectEnvironmentSetup>,
    phase: OnboardingTestRunPhase,
    cancellation_token: &CancellationToken,
    on_progress: &mut impl FnMut(OnboardingTestRunProgress),
) -> Result<RunTestsResult> {
    let project_environment = project_environment_for_setup(base, environment_setup);
    let mut options = TestRunOptions::workflow(DEFAULT_TEST_TIMEOUT);
    if phase == OnboardingTestRunPhase::InitialTests {
        // A later launch error must not hide earlier diagnostics used to choose the retry.
        options.failure_policy = TestFailurePolicy::RecordFailedCommand;
    }
    run_test_commands(
        base,
        commands,
        cancellation_token,
        &project_environment,
        options,
        |progress| {
            on_progress(onboarding_test_run_progress_from_runner(phase, progress));
            Ok(())
        },
    )
    .await
}

fn onboarding_test_run_progress_from_runner(
    phase: OnboardingTestRunPhase,
    progress: TestCommandProgress,
) -> OnboardingTestRunProgress {
    match progress {
        TestCommandProgress::Started { index, command } => {
            OnboardingTestRunProgress::CommandStarted {
                phase,
                index,
                command,
            }
        }
        TestCommandProgress::Finished { index, result } => {
            OnboardingTestRunProgress::CommandFinished {
                phase,
                index,
                result,
            }
        }
        TestCommandProgress::Errored {
            index,
            command,
            error,
        } => OnboardingTestRunProgress::CommandErrored {
            phase,
            index,
            command,
            error,
        },
    }
}

async fn repair_onboarding_test_commands(
    context: &OnboardingTestRunContext,
    commands: &[Vec<String>],
    failed_result: Option<&RunTestsResult>,
    failure_error: Option<&str>,
) -> Result<Vec<Vec<String>>> {
    let project_environment =
        project_environment_for_setup(&context.base, context.environment_setup.as_ref());
    let prompt = test_command_repair_prompt(&context.base, commands, failed_result, failure_error)?;
    let request = HarnessRequest {
        harness: context.primary_harness,
        harness_role: Some(HarnessRole::WorkflowPlan),
        step_id: ONBOARDING_REPAIR_STEP_ID.to_owned(),
        skill: None,
        skill_source: None,
        prompt: prompt.clone(),
        image_attachments: Vec::new(),
        cwd: context.base.clone(),
        output_schema: test_command_repair_schema(),
        output_format: StepArtifactFormat::Json,
        timeout: ONBOARDING_DETECTION_TIMEOUT,
        mode: StepMode::ReadOnly,
        permission: PermissionPosture::ReadOnly,
        options: context.harness_options.clone(),
        execution: HarnessExecution::new(
            HarnessExecutionControl::new(context.cancellation_token.clone(), 0),
            HarnessExecutionOutput::default(),
            HarnessExecutionWorkspace::new(None, None, project_environment),
        ),
    };
    Ok(
        crate::structured_output::execute_direct_v2::<TestCommandRepairResult, _>(
            &context.adapters,
            request,
            &prompt,
            |result| validate_test_command_repair_commands(&result.commands),
        )
        .await?
        .parsed
        .commands,
    )
}

fn test_command_repair_prompt(
    base: &Utf8Path,
    commands: &[Vec<String>],
    failed_result: Option<&RunTestsResult>,
    failure_error: Option<&str>,
) -> Result<String> {
    let failure_summary = match (failed_result, failure_error) {
        (Some(result), _) => test_result_prompt_summary(result),
        (None, Some(error)) => format!("Runner error: {}", truncate_for_prompt(error, 1200)),
        (None, None) => "Unknown test failure".to_owned(),
    };
    PromptCatalog::load_for_target(base)?.render(
        "tui.onboarding.test_command_repair",
        None,
        &crate::prompt_catalog::PromptValues::new()
            .with("target", base.to_string())
            .with(
                "local_commands",
                commands
                    .iter()
                    .map(|command| format!("- {}", command_line(command)))
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
            .with("failure_summary", failure_summary),
    )
}

fn test_command_repair_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "required": ["commands"],
        "properties": {
            "commands": {
                "type": "array",
                "minItems": 1,
                "items": {
                    "type": "array",
                    "minItems": 1,
                    "items": { "type": "string", "minLength": 1 }
                }
            },
            "rationale": { "type": "string" }
        },
        "additionalProperties": false
    })
}

pub(super) fn detect_project_locally(base: &Utf8Path) -> ProjectDetectionResult {
    if base.join("Cargo.toml").exists() {
        return ProjectDetectionResult {
            project_type_label: "Rust".to_owned(),
            commands: vec![
                command(["cargo", "fmt", "--check"]),
                command(["cargo", "clippy", "--all-targets", "--", "-D", "warnings"]),
                command(["cargo", "test"]),
            ],
            source: "local Cargo.toml heuristic".to_owned(),
            rationale: "Cargo manifest detected at the workspace root.".to_owned(),
            environment_setup: None,
        };
    }

    if base.join("package.json").exists() {
        let package_manager = detect_package_manager(base);
        let scripts = package_json_scripts(base);
        let mut commands = Vec::new();
        for script in ["lint", "test", "build"] {
            if scripts.contains(script) {
                commands.push(package_script_command(package_manager, script));
            }
        }
        if !commands.is_empty() {
            return ProjectDetectionResult {
                project_type_label: "Node".to_owned(),
                commands,
                source: "local package.json heuristic".to_owned(),
                rationale: format!("{package_manager} scripts detected in package.json."),
                environment_setup: None,
            };
        }
    }

    if python_project_detected(base) {
        return ProjectDetectionResult {
            project_type_label: "Python".to_owned(),
            commands: vec![python_pytest_command()],
            source: "local Python heuristic".to_owned(),
            rationale: "Python manifests or tests detected.".to_owned(),
            environment_setup: None,
        };
    }

    if base.join("go.mod").exists() {
        return ProjectDetectionResult {
            project_type_label: "Go".to_owned(),
            commands: vec![command(["go", "test", "./..."])],
            source: "local go.mod heuristic".to_owned(),
            rationale: "Go module manifest detected.".to_owned(),
            environment_setup: None,
        };
    }

    if let Some(command) = detect_visual_studio_cpp_command(base) {
        return ProjectDetectionResult {
            project_type_label: "Visual Studio C++".to_owned(),
            commands: vec![command],
            source: "local Visual Studio C++ heuristic".to_owned(),
            rationale: ".vcxproj file detected.".to_owned(),
            environment_setup: Some(ProjectEnvironmentSetup::visual_studio_dev_shell_latest_x64()),
        };
    }

    if contains_file_with_extension(base, &["sln", "csproj"], 2) {
        return ProjectDetectionResult {
            project_type_label: ".NET".to_owned(),
            commands: vec![command(["dotnet", "test"])],
            source: "local .NET heuristic".to_owned(),
            rationale: ".sln or .csproj file detected.".to_owned(),
            environment_setup: None,
        };
    }

    if base.join("pom.xml").exists() {
        return ProjectDetectionResult {
            project_type_label: "Maven".to_owned(),
            commands: vec![command(["mvn", "test"])],
            source: "local Maven heuristic".to_owned(),
            rationale: "pom.xml detected.".to_owned(),
            environment_setup: None,
        };
    }

    if gradle_project_detected(base) {
        return ProjectDetectionResult {
            project_type_label: "Gradle".to_owned(),
            commands: vec![gradle_test_command(base)],
            source: "local Gradle heuristic".to_owned(),
            rationale: "Gradle build file or wrapper detected.".to_owned(),
            environment_setup: None,
        };
    }

    ProjectDetectionResult {
        project_type_label: "Unknown".to_owned(),
        commands: vec![command(["git", "status", "--short"])],
        source: "local fallback heuristic".to_owned(),
        rationale: "No known project manifest detected.".to_owned(),
        environment_setup: None,
    }
}

fn command<const N: usize>(parts: [&str; N]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_owned()).collect()
}

fn project_environment_for_setup(
    base: &Utf8Path,
    setup: Option<&ProjectEnvironmentSetup>,
) -> ProjectCommandEnvironment {
    let config = ProjectEnvironmentConfig {
        setup: setup.cloned(),
    };
    resolve_project_environment(base, &config).environment
}

fn package_json_scripts(base: &Utf8Path) -> BTreeSet<String> {
    let Ok(text) = fs::read_to_string(base.join("package.json")) else {
        return BTreeSet::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return BTreeSet::new();
    };
    value
        .get("scripts")
        .and_then(serde_json::Value::as_object)
        .map(|scripts| scripts.keys().cloned().collect())
        .unwrap_or_default()
}

fn detect_package_manager(base: &Utf8Path) -> &'static str {
    if base.join("pnpm-lock.yaml").exists() {
        "pnpm"
    } else if base.join("yarn.lock").exists() {
        "yarn"
    } else if base.join("bun.lock").exists() || base.join("bun.lockb").exists() {
        "bun"
    } else {
        "npm"
    }
}

fn package_script_command(package_manager: &str, script: &str) -> Vec<String> {
    match package_manager {
        "npm" => {
            if script == "test" {
                command(["npm", "test"])
            } else {
                vec!["npm".to_owned(), "run".to_owned(), script.to_owned()]
            }
        }
        "pnpm" | "yarn" => vec![package_manager.to_owned(), script.to_owned()],
        "bun" => vec!["bun".to_owned(), "run".to_owned(), script.to_owned()],
        _ => vec![
            package_manager.to_owned(),
            "run".to_owned(),
            script.to_owned(),
        ],
    }
}

fn python_pytest_command() -> Vec<String> {
    python_pytest_command_for(cfg!(windows), |name| which::which(name).is_ok())
}

fn python_pytest_command_for(windows: bool, has_command: impl Fn(&str) -> bool) -> Vec<String> {
    let executable = if windows || has_command("python") || !has_command("python3") {
        "python"
    } else {
        "python3"
    };
    command([executable, "-m", "pytest"])
}

fn python_project_detected(base: &Utf8Path) -> bool {
    [
        "pyproject.toml",
        "setup.cfg",
        "setup.py",
        "requirements.txt",
    ]
    .iter()
    .any(|file| base.join(file).exists())
        || python_tests_detected(&base.join("tests"))
}

fn python_tests_detected(path: &Utf8Path) -> bool {
    let Ok(entries) = fs::read_dir(path) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with("test") && name.ends_with(".py"))
    })
}

fn detect_visual_studio_cpp_command(base: &Utf8Path) -> Option<Vec<String>> {
    let vcxprojs = find_files_with_extension(base, &["vcxproj"], 2);
    if vcxprojs.is_empty() {
        return None;
    }
    let target = first_root_file_with_extension(base, "sln")
        .or_else(|| vcxprojs.into_iter().next())
        .map(|path| path.as_str().replace('\\', "/"))?;
    Some(vec!["msbuild".to_owned(), target])
}

fn first_root_file_with_extension(base: &Utf8Path, extension: &str) -> Option<Utf8PathBuf> {
    let Ok(entries) = fs::read_dir(base) else {
        return None;
    };
    let mut files = entries
        .flatten()
        .filter_map(|entry| Utf8PathBuf::from_path_buf(entry.path()).ok())
        .filter(|path| path.is_file() && path_extension_matches(path, &[extension]))
        .filter_map(|path| path.file_name().map(Utf8PathBuf::from))
        .collect::<Vec<_>>();
    files.sort_by(|left, right| left.as_str().cmp(right.as_str()));
    files.into_iter().next()
}

fn find_files_with_extension(
    base: &Utf8Path,
    extensions: &[&str],
    max_depth: usize,
) -> Vec<Utf8PathBuf> {
    let mut files = Vec::new();
    collect_files_with_extension(base, base, extensions, max_depth, 0, &mut files);
    files.sort_by(|left, right| left.as_str().cmp(right.as_str()));
    files
}

fn collect_files_with_extension(
    base: &Utf8Path,
    dir: &Utf8Path,
    extensions: &[&str],
    max_depth: usize,
    depth: usize,
    files: &mut Vec<Utf8PathBuf>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(skip_detection_dir)
        {
            continue;
        }
        let Ok(path) = Utf8PathBuf::from_path_buf(path) else {
            continue;
        };
        if path.is_file() && path_extension_matches(&path, extensions) {
            let relative = path
                .strip_prefix(base)
                .map(Utf8Path::to_path_buf)
                .unwrap_or(path);
            files.push(relative);
        } else if depth < max_depth && path.is_dir() {
            collect_files_with_extension(base, &path, extensions, max_depth, depth + 1, files);
        }
    }
}

fn path_extension_matches(path: &Utf8Path, extensions: &[&str]) -> bool {
    path.extension().is_some_and(|extension| {
        extensions
            .iter()
            .any(|expected| extension.eq_ignore_ascii_case(expected))
    })
}

fn contains_file_with_extension(base: &Utf8Path, extensions: &[&str], max_depth: usize) -> bool {
    contains_file_with_extension_inner(base, extensions, max_depth, 0)
}

fn contains_file_with_extension_inner(
    dir: &Utf8Path,
    extensions: &[&str],
    max_depth: usize,
    depth: usize,
) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(skip_detection_dir)
        {
            continue;
        }
        let Ok(path) = Utf8PathBuf::from_path_buf(path) else {
            continue;
        };
        if path.is_file() && path_extension_matches(&path, extensions) {
            return true;
        }
        if depth < max_depth
            && path.is_dir()
            && contains_file_with_extension_inner(&path, extensions, max_depth, depth + 1)
        {
            return true;
        }
    }
    false
}

fn gradle_project_detected(base: &Utf8Path) -> bool {
    [
        "build.gradle",
        "build.gradle.kts",
        "settings.gradle",
        "settings.gradle.kts",
        "gradlew",
        "gradlew.bat",
    ]
    .iter()
    .any(|file| base.join(file).exists())
}

fn gradle_test_command(base: &Utf8Path) -> Vec<String> {
    let unix_wrapper = base.join("gradlew").exists();
    let windows_wrapper = base.join("gradlew.bat").exists();
    if cfg!(windows) && windows_wrapper {
        command([".\\gradlew.bat", "test"])
    } else if unix_wrapper {
        command(["./gradlew", "test"])
    } else if windows_wrapper {
        command([".\\gradlew.bat", "test"])
    } else {
        command(["gradle", "test"])
    }
}

fn root_file_summary(base: &Utf8Path) -> String {
    let Ok(entries) = fs::read_dir(base) else {
        return "  <unavailable>".to_owned();
    };
    let mut names = entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
        .filter(|name| !skip_detection_dir(name))
        .take(80)
        .collect::<Vec<_>>();
    names.sort();
    if names.is_empty() {
        "  <empty>".to_owned()
    } else {
        names
            .into_iter()
            .map(|name| format!("  {name}"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn skip_detection_dir(name: &str) -> bool {
    matches!(name, ".git" | ".forgra" | "target" | "node_modules")
}

fn validate_project_detection_commands(commands: &[Vec<String>]) -> Result<()> {
    validate_onboarding_commands(commands, "project detection")
}

fn validate_test_command_repair_commands(commands: &[Vec<String>]) -> Result<()> {
    validate_onboarding_commands(commands, "test command repair")
}

fn validate_onboarding_commands(commands: &[Vec<String>], source: &str) -> Result<()> {
    if commands.is_empty() {
        bail!("{source} returned no commands");
    }
    for command in commands {
        if !valid_command(command) {
            bail!("{source} returned an invalid command");
        }
    }
    Ok(())
}

fn valid_command(command: &[String]) -> bool {
    !command.is_empty() && command.iter().all(|part| !part.trim().is_empty())
}

fn concise_test_failure(prefix: &str, result: &RunTestsResult) -> String {
    let Some(failed) = result.commands.iter().find(|command| !command.success) else {
        return format!("{prefix}: {}", result.summary);
    };
    let status = failed.status_code.map_or_else(
        || "unknown status".to_owned(),
        |code| format!("status {code}"),
    );
    let detail = first_output_line(&failed.stderr)
        .or_else(|| first_output_line(&failed.stdout))
        .map(|line| format!(": {}", truncate_for_prompt(line, 160)))
        .unwrap_or_default();
    format!(
        "{prefix}: {} exited with {status}{detail}",
        command_line(&failed.command)
    )
}

fn test_result_prompt_summary(result: &RunTestsResult) -> String {
    let mut lines = vec![result.summary.clone()];
    for command in &result.commands {
        lines.push(format!(
            "- {} -> {}",
            command_line(&command.command),
            if command.success { "passed" } else { "failed" }
        ));
        if let Some(code) = command.status_code {
            lines.push(format!("  status: {code}"));
        }
        let stdout = truncate_for_prompt(command.stdout.trim(), 700);
        if !stdout.is_empty() {
            lines.push(format!("  stdout: {stdout}"));
        }
        let stderr = truncate_for_prompt(command.stderr.trim(), 700);
        if !stderr.is_empty() {
            lines.push(format!("  stderr: {stderr}"));
        }
    }
    lines.join("\n")
}

fn first_output_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|line| !line.is_empty())
}

fn truncate_for_prompt(value: &str, max_chars: usize) -> String {
    let mut chars = value.chars();
    let truncated = chars.by_ref().take(max_chars).collect::<String>();
    if chars.next().is_some() {
        format!("{truncated}...")
    } else {
        truncated
    }
}

fn normalized_detection_label(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        "unknown".to_owned()
    } else {
        value.to_owned()
    }
}

fn onboarding_completed_at() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| OffsetDateTime::now_utc().unix_timestamp().to_string())
}

fn apply_onboarding_workflow_overrides(
    overrides: &mut WorkflowOverrides,
    base_dir: &Utf8Path,
    automation: OnboardingAutomationChoice,
    commands: Option<&[Vec<String>]>,
) -> Result<()> {
    let registry = built_in_registry()?;
    let input = WorkflowInput {
        user_prompt: "onboarding".to_owned(),
        target: base_dir.to_owned(),
        input: None,
        image_attachments: Vec::new(),
    };
    for workflow_id in ONBOARDING_VISIBLE_WORKFLOWS {
        let graph = registry.require(workflow_id)?.graph(&input)?;
        for step in graph.steps() {
            update_workflow_override_node(overrides, workflow_id, &step.id, |node| {
                node.automation = automation.step_automation();
            });
        }
    }
    let Some(commands) = commands else {
        return Ok(());
    };
    update_workflow_override_node(
        overrides,
        PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID,
        TESTS_STEP_ID,
        |node| {
            node.commands = Some(commands.to_vec());
        },
    );
    Ok(())
}

fn trust_onboarding_profiles(
    config: &ForgraConfig,
    sync: impl Fn(&str) -> Result<bool>,
) -> Result<()> {
    let profile_names = HARNESS_ROLE_INFOS
        .iter()
        .map(|info| profile_name_for_role_or_default(config, info.role))
        .collect::<BTreeSet<_>>();
    for profile_name in profile_names {
        sync(&profile_name)?;
    }
    Ok(())
}

fn update_workflow_override_node(
    overrides: &mut WorkflowOverrides,
    workflow_id: &str,
    step_id: &str,
    update: impl FnOnce(&mut WorkflowNodeOverride),
) {
    let steps = overrides.entry(workflow_id.to_owned()).or_default();
    let node = steps.entry(step_id.to_owned()).or_default();
    update(node);
    if node.is_empty() {
        steps.remove(step_id);
    }
    if steps.is_empty() {
        overrides.remove(workflow_id);
    }
}

fn offset_index(current: usize, len: usize, delta: isize) -> usize {
    if len == 0 {
        return 0;
    }
    if delta >= 0 {
        (current + delta as usize) % len
    } else {
        (current + len - ((-delta) as usize % len)) % len
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::doctor::HarnessCapability;
    use crate::harness_adapters::{FakeAction, FakeHarnessAdapter};
    use crate::test_support::temp_utf8_dir;

    use super::*;

    #[test]
    fn onboarding_git_availability_precedes_repository_and_only_filters_suggestions() {
        assert_eq!(
            OnboardingGit::from_checks(false, || panic!("unexpected discovery")),
            OnboardingGit::Unavailable
        );
        assert_eq!(
            OnboardingGit::from_checks(true, || false),
            OnboardingGit::NoRepository
        );
        assert_eq!(
            OnboardingGit::from_checks(true, || true),
            OnboardingGit::Ready
        );
        let (_temp, root) = temp_utf8_dir();
        let mut wizard = OnboardingWizard::new(&root, None);
        assert_eq!(wizard.command_source, CommandSource::Omitted);
        let mut result = wizard.local.clone();
        result.source = "harness".into();
        wizard.finish_detection(result.clone());
        assert!(wizard.test_commands.is_empty());
        wizard.start_adding_command();
        wizard.editing_command = Some("git status --short".into());
        wizard.commit_command_edit().unwrap();
        wizard.finish_detection(result.clone());
        assert_eq!(wizard.test_commands, result.commands);
        wizard.delete_selected_command();
        wizard.git = OnboardingGit::Ready;
        wizard.finish_detection(result);
        assert!(wizard.test_commands.is_empty());
        assert_eq!(wizard.command_source, CommandSource::Edited);
    }

    #[test]
    fn onboarding_prompts_render_portable_json_contracts() {
        let (_temp, root) = temp_utf8_dir();
        let detection = PromptCatalog::load_for_target(&root)
            .unwrap()
            .render(
                "tui.onboarding.project_detection",
                None,
                &crate::prompt_catalog::PromptValues::new()
                    .with("target", root.to_string())
                    .with("local_project_type", "Rust")
                    .with("local_commands", "cargo test")
                    .with("root_files", "Cargo.toml"),
            )
            .unwrap();
        assert!(detection.contains("Return exactly one JSON object"));
        assert!(detection.contains("`project_type_label`"));
        assert!(detection.contains("`commands`"));
        assert!(detection.contains("`source`"));
        assert!(detection.contains("`rationale`"));
        assert!(!detection.contains("OnboardingProjectDetectionResult V2"));
        assert!(!detection.contains("transport schema"));

        let repair = test_command_repair_prompt(
            &root,
            &[command(["cargo", "test"])],
            None,
            Some("test command failed"),
        )
        .unwrap();
        assert!(repair.contains("Return exactly one JSON object"));
        assert!(repair.contains("`commands`"));
        assert!(repair.contains("`rationale`"));
        assert!(!repair.contains("TestCommandRepairResult V2"));
    }

    #[test]
    fn missing_nextest_requires_cargos_missing_command_diagnostic() {
        let mut result = TestCommandResult {
            command: command(["cargo", "nextest", "run"]),
            status_code: Some(101),
            success: false,
            stdout: String::new(),
            stderr: "error: no such command: `nextest`\n\nhelp: install cargo-nextest".to_owned(),
        };
        assert!(missing_cargo_nextest(&result));
        result.stderr = "\x1b[1m\x1b[91merror\x1b[0m: no such command: `nextest`\r\n".to_owned();
        assert!(missing_cargo_nextest(&result));
        result.command[0] = "other".to_owned();
        assert!(!missing_cargo_nextest(&result));
        result.command[0] = "cargo".to_owned();
        result.status_code = Some(100);
        assert!(!missing_cargo_nextest(&result));
        result.status_code = Some(101);
        result.stderr = "error: no such command: `other`\nhelp: try nextest".to_owned();
        assert!(!missing_cargo_nextest(&result));
        result.stderr = "error: nextest test run failed".to_owned();
        assert!(!missing_cargo_nextest(&result));
    }

    #[test]
    fn local_detection_uses_rust_fallback_rules() {
        let (_temp, root) = temp_utf8_dir();
        fs::write(root.join("Cargo.toml"), "[package]\nname='demo'\n").unwrap();

        let result = detect_project_locally(&root);

        assert_eq!(result.project_type_label, "Rust");
        assert_eq!(
            result.commands,
            vec![
                command(["cargo", "fmt", "--check"]),
                command(["cargo", "clippy", "--all-targets", "--", "-D", "warnings"]),
                command(["cargo", "test"]),
            ]
        );
    }

    #[test]
    fn local_detection_uses_node_scripts_and_package_manager() {
        let (_temp, root) = temp_utf8_dir();
        fs::write(
            root.join("package.json"),
            r#"{"scripts":{"lint":"eslint .","test":"vitest","build":"vite build"}}"#,
        )
        .unwrap();
        fs::write(root.join("pnpm-lock.yaml"), "").unwrap();

        let result = detect_project_locally(&root);

        assert_eq!(result.project_type_label, "Node");
        assert_eq!(
            result.commands,
            vec![
                command(["pnpm", "lint"]),
                command(["pnpm", "test"]),
                command(["pnpm", "build"]),
            ]
        );
    }

    #[test]
    fn local_detection_prefers_visual_studio_cpp_over_dotnet() {
        let (_temp, root) = temp_utf8_dir();
        fs::write(root.join("B.sln"), "").unwrap();
        fs::write(root.join("A.sln"), "").unwrap();
        fs::write(root.join("Library.csproj"), "").unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src").join("Native.vcxproj"), "").unwrap();

        let result = detect_project_locally(&root);

        assert_eq!(result.project_type_label, "Visual Studio C++");
        assert_eq!(
            result.commands,
            vec![vec!["msbuild".to_owned(), "A.sln".to_owned()]]
        );
        assert_eq!(
            result.environment_setup,
            Some(ProjectEnvironmentSetup::visual_studio_dev_shell_latest_x64())
        );
    }

    #[test]
    fn local_detection_matches_dotnet_extensions_case_insensitively() {
        let (_sln_temp, sln_root) = temp_utf8_dir();
        fs::write(sln_root.join("Demo.SLN"), "").unwrap();

        let sln_result = detect_project_locally(&sln_root);

        assert_eq!(sln_result.project_type_label, ".NET");
        assert_eq!(sln_result.commands, vec![command(["dotnet", "test"])]);

        let (_csproj_temp, csproj_root) = temp_utf8_dir();
        fs::create_dir_all(csproj_root.join("src")).unwrap();
        fs::write(csproj_root.join("src").join("Library.CsPrOj"), "").unwrap();

        let csproj_result = detect_project_locally(&csproj_root);

        assert_eq!(csproj_result.project_type_label, ".NET");
        assert_eq!(csproj_result.commands, vec![command(["dotnet", "test"])]);
    }

    #[test]
    fn local_detection_uses_first_discovered_vcxproj_without_root_solution() {
        let (_temp, root) = temp_utf8_dir();
        fs::create_dir_all(root.join("z")).unwrap();
        fs::create_dir_all(root.join("a")).unwrap();
        fs::write(root.join("z").join("Zed.vcxproj"), "").unwrap();
        fs::write(root.join("a").join("Alpha.vcxproj"), "").unwrap();

        let result = detect_project_locally(&root);

        assert_eq!(result.project_type_label, "Visual Studio C++");
        assert_eq!(
            result.commands,
            vec![vec!["msbuild".to_owned(), "a/Alpha.vcxproj".to_owned()]]
        );
    }

    #[test]
    fn local_detection_uses_bun_run_for_package_scripts() {
        let (_temp, root) = temp_utf8_dir();
        fs::write(
            root.join("package.json"),
            r#"{"scripts":{"lint":"biome check","test":"vitest","build":"vite build"}}"#,
        )
        .unwrap();
        fs::write(root.join("bun.lock"), "").unwrap();

        let result = detect_project_locally(&root);

        assert_eq!(result.project_type_label, "Node");
        assert_eq!(
            result.commands,
            vec![
                command(["bun", "run", "lint"]),
                command(["bun", "run", "test"]),
                command(["bun", "run", "build"]),
            ]
        );
    }

    #[test]
    fn local_detection_prefers_gradle_wrapper_for_host_os() {
        let (_temp, root) = temp_utf8_dir();
        fs::write(root.join("build.gradle"), "").unwrap();
        fs::write(root.join("gradlew"), "").unwrap();
        fs::write(root.join("gradlew.bat"), "").unwrap();

        let result = detect_project_locally(&root);
        let expected = if cfg!(windows) {
            command([".\\gradlew.bat", "test"])
        } else {
            command(["./gradlew", "test"])
        };

        assert_eq!(result.project_type_label, "Gradle");
        assert_eq!(result.commands, vec![expected]);
    }

    #[test]
    fn python_pytest_command_falls_back_to_python3_on_unix_when_python_is_missing() {
        assert_eq!(
            python_pytest_command_for(false, |name| name == "python3"),
            command(["python3", "-m", "pytest"])
        );
        assert_eq!(
            python_pytest_command_for(false, |name| matches!(name, "python" | "python3")),
            command(["python", "-m", "pytest"])
        );
        assert_eq!(
            python_pytest_command_for(true, |name| name == "python3"),
            command(["python", "-m", "pytest"])
        );
    }

    #[test]
    fn local_detection_falls_back_to_git_status() {
        let (_temp, root) = temp_utf8_dir();

        let result = detect_project_locally(&root);

        assert_eq!(result.project_type_label, "Unknown");
        assert_eq!(result.commands, vec![command(["git", "status", "--short"])]);
    }

    #[tokio::test]
    async fn valid_harness_recommendation_replaces_local_detection() {
        let (_temp, root) = temp_utf8_dir();
        fs::write(root.join("Cargo.toml"), "[package]\nname='demo'\n").unwrap();
        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            ONBOARDING_DETECTION_STEP_ID.to_owned(),
            vec![FakeAction::json(json!({
                "project_type_label": "Rust workspace",
                "commands": [["cargo", "test", "--workspace"]],
                "source": "fake harness",
                "rationale": "workspace tests"
            }))],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake);

        let result = detect_project_with_harness(
            root,
            HarnessKind::Codex,
            HarnessOptions::default(),
            adapters,
            CancellationToken::new(),
        )
        .await;

        assert_eq!(result.project_type_label, "Rust workspace");
        assert_eq!(
            result.commands,
            vec![command(["cargo", "test", "--workspace"])]
        );
        assert_eq!(result.source, "fake harness");
    }

    #[tokio::test]
    async fn harness_recommendation_preserves_local_environment_setup() {
        let (_temp, root) = temp_utf8_dir();
        fs::write(root.join("Demo.sln"), "").unwrap();
        fs::write(root.join("Demo.vcxproj"), "").unwrap();
        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            ONBOARDING_DETECTION_STEP_ID.to_owned(),
            vec![FakeAction::json(json!({
                "project_type_label": "Native",
                "commands": [["msbuild", "Demo.sln", "/m"]],
                "source": "fake harness",
                "rationale": "build the detected Visual Studio solution"
            }))],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake);

        let result = detect_project_with_harness(
            root,
            HarnessKind::Codex,
            HarnessOptions::default(),
            adapters,
            CancellationToken::new(),
        )
        .await;

        assert_eq!(
            result.environment_setup,
            Some(ProjectEnvironmentSetup::visual_studio_dev_shell_latest_x64())
        );
        assert_eq!(
            result.commands,
            vec![vec![
                "msbuild".to_owned(),
                "Demo.sln".to_owned(),
                "/m".to_owned()
            ]]
        );
    }

    #[tokio::test]
    async fn invalid_harness_recommendation_uses_local_fallback() {
        let (_temp, root) = temp_utf8_dir();
        fs::write(root.join("Cargo.toml"), "[package]\nname='demo'\n").unwrap();
        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            ONBOARDING_DETECTION_STEP_ID.to_owned(),
            vec![
                FakeAction::json(json!({
                    "project_type_label": "Bad",
                    "commands": [[" "]],
                    "source": "fake harness",
                    "rationale": "invalid recommendation"
                })),
                FakeAction::json(json!({
                    "project_type_label": "Bad",
                    "commands": [[" "]],
                    "source": "fake harness",
                    "rationale": "still invalid"
                })),
            ],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake);

        let result = detect_project_with_harness(
            root,
            HarnessKind::Codex,
            HarnessOptions::default(),
            adapters,
            CancellationToken::new(),
        )
        .await;

        assert_eq!(result.project_type_label, "Rust");
        assert!(result.source.contains("invalid command"));
    }

    #[tokio::test]
    async fn failing_harness_recommendation_uses_local_fallback() {
        let (_temp, root) = temp_utf8_dir();
        fs::write(root.join("Cargo.toml"), "[package]\nname='demo'\n").unwrap();
        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            ONBOARDING_DETECTION_STEP_ID.to_owned(),
            vec![FakeAction::fail("offline".to_owned())],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake);

        let result = detect_project_with_harness(
            root,
            HarnessKind::Codex,
            HarnessOptions::default(),
            adapters,
            CancellationToken::new(),
        )
        .await;

        assert_eq!(result.project_type_label, "Rust");
        assert!(result.source.contains("prompt failed"));
    }

    #[test]
    fn harness_choices_toggle_and_primary_follow_availability() {
        let (_temp, root) = temp_utf8_dir();
        let mut wizard = OnboardingWizard::new(&root, None);
        let mut report = DoctorReport {
            tools: Vec::new(),
            harnesses: vec![
                HarnessCapability {
                    name: "codex".to_owned(),
                    path: Some("codex".to_owned()),
                    available: true,
                    version: Some("codex 1".to_owned()),
                    auth: "ok".to_owned(),
                    adapter: "test".to_owned(),
                },
                HarnessCapability {
                    name: "antigravity".to_owned(),
                    path: None,
                    available: false,
                    version: None,
                    auth: "missing".to_owned(),
                    adapter: "test".to_owned(),
                },
            ],
            config_trust_warnings: Vec::new(),
            recent_crashes: Vec::new(),
        };

        wizard.apply_doctor_report(&report);
        assert_eq!(wizard.primary_harness, Some(HarnessKind::Codex));
        assert_eq!(wizard.enabled_harnesses(), vec![HarnessKind::Codex]);

        wizard.selected_harness = 1;
        wizard.toggle_selected_harness();

        assert_eq!(wizard.enabled_harnesses(), vec![HarnessKind::Codex]);
        report.harnesses[1].path = Some("agy".into());
        report.harnesses[1].auth = "signed in".into();
        assert_eq!(
            report.harnesses[1].readiness(),
            crate::doctor::Readiness::Unknown
        );
        report.harnesses[0].auth = "codex login".into();
        assert_eq!(
            OnboardingWizard::new(&root, Some(&report)).primary_harness,
            Some(HarnessKind::Antigravity)
        );
        report.harnesses[1].available = true;
        for (codex, agy, primary) in [
            ("unknown", "signed in", HarnessKind::Antigravity),
            (
                "sign in with codex login",
                "unknown",
                HarnessKind::Antigravity,
            ),
            ("signed in", "signed in", HarnessKind::Codex),
            ("unknown", "unknown", HarnessKind::Codex),
        ] {
            report.harnesses[0].auth = codex.into();
            report.harnesses[1].auth = agy.into();
            assert_eq!(
                OnboardingWizard::new(&root, Some(&report)).primary_harness,
                Some(primary)
            );
        }
        wizard.apply_doctor_report(&report);
        assert_eq!(
            wizard.enabled_harnesses(),
            vec![HarnessKind::Codex, HarnessKind::Antigravity]
        );
        let mut automatic = OnboardingWizard::new(&root, Some(&report));
        report.harnesses[1].auth = "signed in".into();
        automatic.apply_doctor_report(&report);
        assert_eq!(automatic.primary_harness, Some(HarnessKind::Antigravity));
        report.harnesses[1].auth = "unknown".into();
        wizard.make_selected_primary();
        wizard.apply_doctor_report(&report);
        assert_eq!(wizard.primary_harness, Some(HarnessKind::Antigravity));

        wizard.toggle_selected_harness();
        wizard.apply_doctor_report(&report);
        assert_eq!(wizard.enabled_harnesses(), vec![HarnessKind::Codex]);
        wizard.selected_harness = 0;
        wizard.toggle_selected_harness();
        wizard.apply_doctor_report(&report);
        assert!(wizard.enabled_harnesses().is_empty());
        assert_eq!(wizard.primary_harness, None);
        assert!(!wizard.apply_enabled());
    }

    #[test]
    fn automation_choice_maps_to_approval_policy() {
        assert_eq!(
            OnboardingAutomationChoice::Manual.approval_policy(),
            ApprovalPolicy::AskUser
        );
        assert_eq!(
            OnboardingAutomationChoice::SemiAuto.approval_policy(),
            ApprovalPolicy::ProviderAuto
        );
        assert_eq!(
            OnboardingAutomationChoice::Auto.approval_policy(),
            ApprovalPolicy::FullAccess
        );
    }

    #[test]
    fn onboarding_workflow_overrides_apply_visible_workflows_only() {
        let (_temp, root) = temp_utf8_dir();
        let mut overrides = WorkflowOverrides::default();
        update_workflow_override_node(
            &mut overrides,
            FOR_EACH_EXTRACTOR_WORKFLOW_ID,
            FOR_EACH_EXTRACTOR_STEP_ID,
            |node| {
                node.automation = Some(StepAutomationMode::Manual);
            },
        );

        apply_onboarding_workflow_overrides(
            &mut overrides,
            &root,
            OnboardingAutomationChoice::Auto,
            Some(&[command(["cargo", "test"])]),
        )
        .unwrap();

        assert_eq!(
            overrides[ASK_WORKFLOW_ID]["ask"].automation,
            Some(StepAutomationMode::Automatic)
        );
        assert_eq!(
            overrides[PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID][TESTS_STEP_ID].commands,
            Some(vec![command(["cargo", "test"])])
        );
        assert_eq!(
            overrides[PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID]["plan"].skill,
            None
        );
        assert_eq!(
            overrides[FOR_EACH_EXTRACTOR_WORKFLOW_ID][FOR_EACH_EXTRACTOR_STEP_ID].automation,
            Some(StepAutomationMode::Manual)
        );
        assert!(overrides.contains_key(FOR_EACH_EXTRACTOR_WORKFLOW_ID));
    }

    #[test]
    fn onboarding_workflow_overrides_preserve_existing_plan_skill_choices() {
        let (_temp, root) = temp_utf8_dir();
        for selection in [
            StepSkillOverride::Skill("grill-me".to_owned()),
            StepSkillOverride::Skill("custom-plan".to_owned()),
            StepSkillOverride::None,
        ] {
            let mut overrides = WorkflowOverrides::default();
            update_workflow_override_node(
                &mut overrides,
                PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID,
                "plan",
                |node| {
                    node.skill = Some(selection.clone());
                },
            );
            apply_onboarding_workflow_overrides(
                &mut overrides,
                &root,
                OnboardingAutomationChoice::SemiAuto,
                Some(&[]),
            )
            .unwrap();
            assert_eq!(
                overrides[PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID]["plan"].skill,
                Some(selection)
            );
        }
    }
}
