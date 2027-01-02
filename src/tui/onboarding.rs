use super::*;
use crate::github::{GitHubReadinessReport, GitHubReadinessStatus};
use crate::harness_config::{ModelPreset, default_subtasks_minimum};

use crate::harness_config::ForgraConfig;
use crate::harness_config::ReviewReworkEffort;
use crate::task_tests::{
    DEFAULT_TEST_TIMEOUT, TestCommandProgress, TestFailurePolicy, TestRunOptions, run_test_commands,
};
use crate::workflows::types::ReviewMinimum;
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
mod layout;
pub(super) use layout::OnboardingAction;
const ONBOARDING_TEST_RUN_STOPPED_MESSAGE: &str = "test run stopped";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OnboardingStep {
    Harnesses,
    Automation,
    Models,
    Tasks,
    GitHub,
    Tests,
}

impl OnboardingStep {
    const ALL: [Self; 6] = [
        Self::Harnesses,
        Self::Automation,
        Self::Models,
        Self::Tasks,
        Self::GitHub,
        Self::Tests,
    ];
    const PROJECT_SETUP: [Self; 2] = [Self::GitHub, Self::Tests];

    fn label(self) -> &'static str {
        match self {
            Self::Harnesses => "Harnesses",
            Self::Automation => "Automation",
            Self::Models => "Models",
            Self::Tasks => "Tasks & Review",
            Self::GitHub => "Git & GitHub",
            Self::Tests => "Project Tests",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum OnboardingSetupFocus {
    Automation,
    #[default]
    Harnesses,
    Preset,
    MaxActive,
    Subtasks,
    Refactor,
    Review,
    Effort,
    DeliveryDestination,
    PushCurrentBranch,
    PrUiPreview,
    GitHubEnabled,
    GitHubCreateForLocalTasks,
    GitHubClaimOnStart,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum OnboardingGitHubProbe {
    Pending,
    Checked(GitHubReadinessReport),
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
    Auto,
    #[default]
    FullAccess,
}

impl OnboardingAutomationChoice {
    fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::FullAccess => "Full Access",
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Auto => Self::FullAccess,
            Self::FullAccess => Self::Auto,
        }
    }

    fn previous(self) -> Self {
        match self {
            Self::Auto => Self::FullAccess,
            Self::FullAccess => Self::Auto,
        }
    }

    fn step_automation(self) -> Option<StepAutomationMode> {
        match self {
            // Auto inherits workflow defaults (Replan stays manual below).
            Self::Auto => None,
            Self::FullAccess => Some(StepAutomationMode::Automatic),
        }
    }

    fn approval_policy(self) -> ApprovalPolicy {
        match self {
            Self::Auto => ApprovalPolicy::Auto,
            Self::FullAccess => ApprovalPolicy::FullAccess,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OnboardingHarnessChoice {
    pub(super) harness: HarnessKind,
    pub(super) available: bool,
    pub(super) enabled: bool,
    pub(super) version: String,
    pub(super) muse_detection: Option<OnboardingMuseDetection>,
}

/// Internal Muse recheck classification: a resolved launcher plus a
/// confirmed version is `Detected` (rendered through the shared readiness
/// path as Ready), a resolved launcher without one needs a Doctor check,
/// and no launcher is `Missing`. These variants no longer define a separate
/// user-facing readiness state. `None` on the choice means Doctor has not
/// reported yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OnboardingMuseDetection {
    Missing,
    Detected,
    CheckDoctor,
}

impl OnboardingMuseDetection {
    fn from_capability(capability: &HarnessCapability) -> Self {
        match capability.path.as_deref() {
            None => Self::Missing,
            Some(_)
                if capability
                    .version
                    .as_deref()
                    .is_some_and(|version| !version.trim().is_empty()) =>
            {
                Self::Detected
            }
            Some(_) => Self::CheckDoctor,
        }
    }

    fn needs_recheck(self) -> bool {
        matches!(self, Self::Missing | Self::CheckDoctor)
    }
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
    repair_profile: Option<HarnessProfile>,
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
pub(super) struct OnboardingWizard {
    pub(super) project_setup_only: bool,
    pub(super) max_active: Option<usize>,
    pub(super) effort: ReviewReworkEffort,
    pub(super) subtasks: crate::harness_config::RefactorMinimum,
    pub(super) refactor: crate::harness_config::RefactorMinimum,
    pub(super) minimum: ReviewMinimum,
    pub(super) pr_mode: GitHubPrMode,
    pub(super) remote_push_after_task_delivery: bool,
    pub(super) pr_ui_preview: bool,
    pub(super) github_enabled: bool,
    pub(super) github_create_for_local_tasks: bool,
    pub(super) github_claim_on_start: bool,
    pub(super) github_configured_repo: Option<GitHubRepo>,
    pub(super) github_pr_base_branch: Option<String>,
    pub(super) has_saved_github_connector: bool,
    pub(super) github_enabled_touched: bool,
    pub(super) has_workflow_delivery_override: bool,
    pub(super) github_probe: OnboardingGitHubProbe,
    pub(super) github_probe_request_id: Option<u64>,
    pub(super) github_probe_cancellation_token: Option<CancellationToken>,
    cpu_limit: usize,
    git_request: Option<u64>,
    git: OnboardingGit,
    local: ProjectDetectionResult,
    local_pending: bool,
    command_source: CommandSource,
    reveal_focus: bool,
    edit_error: Option<String>,
    reveal_command: Option<usize>,
    last_area: Option<Rect>,
    failure_detail: Option<(usize, String)>,
    pub(super) step: OnboardingStep,
    pub(super) model_preset: ModelPreset,
    pub(super) setup_focus: OnboardingSetupFocus,
    pub(super) automation: OnboardingAutomationChoice,
    pub(super) harnesses: Vec<OnboardingHarnessChoice>,
    pub(super) selected_harness: usize,
    manual_primary: bool,
    pub(super) primary_harness: Option<HarnessKind>,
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

#[derive(Debug, Clone, Copy)]
struct OnboardingBodyViewport {
    viewport_height: u16,
    max_scroll: usize,
}

impl OnboardingWizard {
    pub(super) fn new(doctor_report: Option<&DoctorReport>) -> Self {
        let fallback = unknown_project();
        let git_defaults = GitConfig::default();
        let github_defaults = GitHubSettings::default();
        let mut wizard = Self {
            project_setup_only: false,
            max_active: None,
            subtasks: default_subtasks_minimum(),
            refactor: Default::default(),
            minimum: ReviewMinimum::default(),
            effort: ReviewReworkEffort::Adaptive,
            pr_mode: github_defaults.pr_mode,
            remote_push_after_task_delivery: git_defaults.remote_push_after_task_delivery,
            pr_ui_preview: git_defaults.pr_ui_preview,
            github_enabled: github_defaults.enabled,
            github_create_for_local_tasks: github_defaults.create_for_local_tasks,
            github_claim_on_start: github_defaults.claim_on_start,
            github_configured_repo: github_defaults.repo,
            github_pr_base_branch: github_defaults.pr_base_branch,
            has_saved_github_connector: false,
            github_enabled_touched: false,
            has_workflow_delivery_override: false,
            github_probe: OnboardingGitHubProbe::Pending,
            github_probe_request_id: None,
            github_probe_cancellation_token: None,
            cpu_limit: crate::runtime_config::available_cpus(),
            git_request: None,
            git: OnboardingGit::Pending,
            local: fallback.clone(),
            local_pending: false,
            command_source: CommandSource::Suggested,
            reveal_focus: false,
            edit_error: None,
            reveal_command: None,
            last_area: None,
            failure_detail: None,
            step: OnboardingStep::Harnesses,
            model_preset: ModelPreset::default(),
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
                    muse_detection: None,
                })
                .collect(),
            selected_harness: 0,
            manual_primary: false,
            primary_harness: None,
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

    fn set_local(&mut self, result: ProjectDetectionResult) {
        self.local_pending = false;
        self.local = result;
        self.set_detection_result(self.local.clone());
    }

    pub(super) fn with_git_and_github(
        mut self,
        git: GitConfig,
        github: &GitHubSettings,
        has_saved_github_connector: bool,
        has_workflow_delivery_override: bool,
    ) -> Self {
        self.remote_push_after_task_delivery = git.remote_push_after_task_delivery;
        self.pr_ui_preview = git.pr_ui_preview;
        self.pr_mode = github.pr_mode;
        self.github_enabled = github.enabled;
        self.github_create_for_local_tasks = github.create_for_local_tasks;
        self.github_claim_on_start = github.claim_on_start;
        self.github_configured_repo = github.repo.clone();
        self.github_pr_base_branch = github.pr_base_branch.clone();
        self.has_saved_github_connector = has_saved_github_connector;
        self.github_enabled_touched = false;
        self.has_workflow_delivery_override = has_workflow_delivery_override;
        self
    }

    pub(super) fn project_setup_only(
        &mut self,
        launch_dir: &Utf8Path,
        base: &Utf8Path,
        config: &crate::harness_config::ForgraConfig,
        fresh: bool,
    ) {
        self.set_local(detect_project_locally(launch_dir));
        self.project_setup_only = true;
        self.step = OnboardingStep::GitHub;
        self.setup_focus = OnboardingSetupFocus::DeliveryDestination;
        self.detection_started = !fresh;
        if crate::harness_config::has_queue_tests(base).unwrap_or(false) {
            self.detection_started = true;
            self.command_source = CommandSource::Edited;
            self.replace_test_commands(config.queue.tests.clone());
            self.detection_result.source = "Saved queue tests".into();
            self.detection_result.rationale.clear();
        }
        if let Some(setup) = &config.project_environment.setup {
            self.detection_result.environment_setup = Some(setup.clone());
            self.local.environment_setup = Some(setup.clone());
        }
    }

    pub(super) fn steps(&self) -> &'static [OnboardingStep] {
        if self.project_setup_only {
            &OnboardingStep::PROJECT_SETUP
        } else {
            &OnboardingStep::ALL
        }
    }

    pub(super) fn animation_visible(&self) -> bool {
        (self.step == OnboardingStep::Tests && (self.detection_pending || self.test_run_pending))
            || (self.step == OnboardingStep::GitHub
                && matches!(self.github_probe, OnboardingGitHubProbe::Pending))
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
                if choice.harness == HarnessKind::Muse {
                    choice.muse_detection =
                        Some(OnboardingMuseDetection::from_capability(capability));
                }
            } else {
                choice.available = false;
                choice.enabled = false;
                choice.version = "-".to_owned();
                if choice.harness == HarnessKind::Muse {
                    choice.muse_detection = Some(OnboardingMuseDetection::Missing);
                }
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

    pub(super) fn review_effort_controls_enabled(&self) -> bool {
        self.minimum != ReviewMinimum::Disabled
    }

    pub(super) fn github_issue_automation_controls_enabled(&self) -> bool {
        self.github_enabled
    }

    pub(super) fn setup_focus_enabled(&self, focus: OnboardingSetupFocus) -> bool {
        match focus {
            OnboardingSetupFocus::Effort => self.review_effort_controls_enabled(),
            OnboardingSetupFocus::GitHubCreateForLocalTasks
            | OnboardingSetupFocus::GitHubClaimOnStart => {
                self.github_issue_automation_controls_enabled()
            }
            _ => true,
        }
    }

    pub(super) fn effective_setup_focus(&self) -> OnboardingSetupFocus {
        if self.setup_focus_enabled(self.setup_focus) {
            self.setup_focus
        } else if self.setup_focus == OnboardingSetupFocus::Effort {
            OnboardingSetupFocus::Review
        } else {
            OnboardingSetupFocus::GitHubEnabled
        }
    }

    fn focus_order(&self) -> &'static [OnboardingSetupFocus] {
        use OnboardingSetupFocus::*;
        match self.step {
            OnboardingStep::Harnesses => &[Harnesses],
            OnboardingStep::Automation => &[Automation],
            OnboardingStep::Models => &[Preset],
            OnboardingStep::Tasks if self.review_effort_controls_enabled() => {
                &[MaxActive, Review, Effort, Subtasks, Refactor]
            }
            OnboardingStep::Tasks => &[MaxActive, Review, Subtasks, Refactor],
            OnboardingStep::GitHub if self.github_issue_automation_controls_enabled() => &[
                DeliveryDestination,
                PushCurrentBranch,
                PrUiPreview,
                GitHubEnabled,
                GitHubCreateForLocalTasks,
                GitHubClaimOnStart,
            ],
            OnboardingStep::GitHub => &[
                DeliveryDestination,
                PushCurrentBranch,
                PrUiPreview,
                GitHubEnabled,
            ],
            OnboardingStep::Tests => &[],
        }
    }

    pub(super) fn apply_enabled(&self) -> bool {
        (self.project_setup_only || self.enabled_primary_harness_exists())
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
        minimum: ReviewMinimum,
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
        self.setup_focus = self.effective_setup_focus();
        let order = self.focus_order();
        if order.is_empty() {
            return;
        }
        let current = order
            .iter()
            .position(|focus| *focus == self.setup_focus)
            .unwrap_or(0);
        self.setup_focus = order[offset_index(current, order.len(), delta)];
    }

    fn toggle_github_setting(&mut self) {
        if !self.setup_focus_enabled(self.setup_focus) {
            return;
        }
        match self.setup_focus {
            OnboardingSetupFocus::DeliveryDestination => {
                self.pr_mode = match self.pr_mode {
                    GitHubPrMode::DirectApply => GitHubPrMode::PullRequest,
                    GitHubPrMode::PullRequest => GitHubPrMode::DirectApply,
                };
            }
            OnboardingSetupFocus::PushCurrentBranch => {
                self.remote_push_after_task_delivery = !self.remote_push_after_task_delivery;
            }
            OnboardingSetupFocus::PrUiPreview => {
                self.pr_ui_preview = !self.pr_ui_preview;
            }
            OnboardingSetupFocus::GitHubEnabled => {
                self.github_enabled_touched = true;
                self.github_enabled = !self.github_enabled;
            }
            OnboardingSetupFocus::GitHubCreateForLocalTasks => {
                self.github_create_for_local_tasks = !self.github_create_for_local_tasks;
            }
            OnboardingSetupFocus::GitHubClaimOnStart => {
                self.github_claim_on_start = !self.github_claim_on_start;
            }
            _ => {}
        }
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
            OnboardingSetupFocus::Preset => {
                self.model_preset = if delta < 0 {
                    self.model_preset.previous()
                } else {
                    self.model_preset.next()
                };
            }
            OnboardingSetupFocus::Harnesses => self.move_selected_harness(delta),
            OnboardingSetupFocus::MaxActive => {
                self.max_active = Some(
                    self.active_count()
                        .saturating_add_signed(delta)
                        .clamp(1, self.cpu_limit),
                )
            }
            OnboardingSetupFocus::Effort => {
                if self.review_effort_controls_enabled() {
                    self.effort =
                        ReviewReworkEffort::ALL[offset_index(self.effort as usize, 3, delta)];
                }
            }
            OnboardingSetupFocus::Subtasks => self.subtasks = self.subtasks.cycle(delta),
            OnboardingSetupFocus::Refactor => self.refactor = self.refactor.cycle(delta),
            OnboardingSetupFocus::Review => {
                let values = ReviewMinimum::ALL;
                let index = values.iter().position(|v| *v == self.minimum).unwrap();
                self.minimum = values[offset_index(index, values.len(), delta)];
            }
            OnboardingSetupFocus::DeliveryDestination
            | OnboardingSetupFocus::PushCurrentBranch
            | OnboardingSetupFocus::PrUiPreview
            | OnboardingSetupFocus::GitHubEnabled
            | OnboardingSetupFocus::GitHubCreateForLocalTasks
            | OnboardingSetupFocus::GitHubClaimOnStart => self.toggle_github_setting(),
        }
    }

    fn can_select(&self, step: OnboardingStep) -> bool {
        if self.test_run_pending || self.editing_command.is_some() {
            return false;
        }
        if self.project_setup_only {
            matches!(step, OnboardingStep::GitHub | OnboardingStep::Tests)
        } else {
            step == OnboardingStep::Harnesses || self.enabled_primary_harness_exists()
        }
    }

    fn destination(&self, key: KeyCode) -> Option<OnboardingStep> {
        let steps = self.steps();
        let index = steps.iter().position(|step| *step == self.step)?;
        match key {
            KeyCode::Char(c @ '1'..='6') => steps.get(c as usize - '1' as usize).copied(),
            KeyCode::Enter | KeyCode::Char('n' | 'N') => steps.get(index + 1).copied(),
            KeyCode::Backspace
                if !self.project_setup_only && !self.enabled_primary_harness_exists() =>
            {
                Some(OnboardingStep::Harnesses)
            }
            KeyCode::Backspace => index.checked_sub(1).map(|i| steps[i]),
            _ => None,
        }
    }

    pub(super) fn set_step(&mut self, step: OnboardingStep) {
        if self.step != step {
            self.step = step;
            if let Some(first) = self.focus_order().first() {
                self.setup_focus = *first;
            }
            self.reset_body_scroll();
            self.reveal_focus = true;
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
        self.local_pending = false;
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
        // Stop the harness immediately, but keep commands locked until the local
        // fallback arrives. The scan has no provider side effects.
        if self.local_pending {
            return;
        }
        self.detection_request_id = request_id;
        self.detection_pending = false;
        self.detection_started = true;
        self.detection_warning =
            Some("Defaults detection stopped; using local commands.".to_owned());
        self.set_detection_result(self.local.clone());
        self.clear_test_run_feedback();
        if self.step == OnboardingStep::Tests {
            self.reset_body_scroll();
        }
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
        self.local_pending = !self.project_setup_only;
        self.set_detection_result(self.local.clone());
        if self.step == OnboardingStep::Tests {
            self.reset_body_scroll();
        }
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
        self.local_pending = false;
        self.detection_pending = false;
        self.detection_warning = None;
        let mut result = result;
        if self.project_setup_only && self.local.environment_setup.is_some() {
            result
                .environment_setup
                .clone_from(&self.local.environment_setup);
        }
        self.set_detection_result(result);
        self.clear_test_run_feedback();
        if self.step == OnboardingStep::Tests {
            self.reset_body_scroll();
        }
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

    fn cancel_github_probe_token(&mut self) {
        if let Some(token) = self.github_probe_cancellation_token.take() {
            token.cancel();
        }
    }

    fn cancel_pending_tokens(&mut self) {
        self.cancel_detection_token();
        self.cancel_test_run_token();
        self.cancel_github_probe_token();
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

    fn move_selected_command(&mut self, delta: isize) {
        if self.test_commands.is_empty() {
            self.selected_command = 0;
            return;
        }
        self.selected_command =
            offset_index(self.selected_command, self.test_commands.len(), delta);
    }

    fn reset_test_run_command_statuses(&mut self) {
        self.reveal_command = None;
        self.failure_detail = None;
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
        let Some(value) = self.editing_command.as_ref() else {
            return Ok(());
        };
        let command = parse_command_line(value)?;
        self.editing_command = None;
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
        self.reveal_command = None;
        self.failure_detail = None;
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

    fn handle_test_run_progress(&mut self, progress: OnboardingTestRunProgress) {
        self.step = OnboardingStep::Tests;
        match progress {
            OnboardingTestRunProgress::CommandStarted {
                phase,
                index,
                command: _command,
            } => {
                self.test_run_phase = Some(phase);
                self.set_test_run_command_status(index, OnboardingCommandStatus::Running);
                self.reveal_command = Some(index);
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
                if !result.success {
                    self.reveal_command = Some(index);
                    self.failure_detail =
                        layout::failure_detail(&result).map(|detail| (index, detail));
                }
            }
            OnboardingTestRunProgress::CommandErrored {
                phase,
                index,
                command: _command,
                error,
            } => {
                self.set_test_run_command_status(index, OnboardingCommandStatus::Failed);
                self.failure_detail = Some((index, error));
                self.reveal_command = Some(index);
                self.test_run_phase = Some(phase);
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

    fn reveal_first_failed_command(&mut self) {
        if let Some(index) = onboarding_first_failed_command_index(self) {
            self.selected_command = index;
            self.reveal_command = Some(index);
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
        if !onboarding.project_setup_only
            && onboarding.step != OnboardingStep::Tests
            && onboarding.apply_doctor_report(report)
        {
            onboarding.reveal_focus = true;
            self.reset_onboarding_detection();
        }
    }

    fn muse_detection_state(&self) -> Option<OnboardingMuseDetection> {
        let report = self.doctor_report.as_ref()?;
        Some(
            report
                .harnesses
                .iter()
                .find(|h| h.name == HarnessKind::Muse.harness_id())
                .map(OnboardingMuseDetection::from_capability)
                .unwrap_or(OnboardingMuseDetection::Missing),
        )
    }

    fn muse_needs_recheck(&self) -> bool {
        self.muse_detection_state()
            .is_some_and(OnboardingMuseDetection::needs_recheck)
    }

    /// Start a targeted Muse recheck when the Harness tab becomes active and
    /// Doctor last reported Muse as `Missing` or `Check Doctor`. An active
    /// check is reused, never duplicated; while a full Doctor run is in
    /// flight the recheck waits in the single queue slot.
    pub(super) fn request_muse_recheck(&mut self, tx: &mpsc::UnboundedSender<TuiMessage>) {
        let Some(wizard) = &self.onboarding else {
            return;
        };
        if wizard.project_setup_only || wizard.step != OnboardingStep::Harnesses {
            return;
        }
        if self.muse_recheck_pending {
            return;
        }
        if !self.muse_needs_recheck() {
            self.muse_recheck_queued = false;
            return;
        }
        if self.doctor_pending || self.doctor_queued {
            self.muse_recheck_queued = true;
            return;
        }
        self.spawn_muse_recheck(tx);
    }

    fn spawn_muse_recheck(&mut self, tx: &mpsc::UnboundedSender<TuiMessage>) {
        self.muse_recheck_queued = false;
        self.muse_recheck_pending = true;
        self.diagnostic_id = self.diagnostic_id.saturating_add(1);
        self.muse_recheck_id = self.diagnostic_id;
        let id = self.muse_recheck_id;
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let tx = tx.clone();
        let temp_context = crate::repo_temp::ProbeTempContext::for_owner(
            self.state_dir.clone(),
            self.owns_workspace(),
        );
        tokio::task::spawn_blocking(move || {
            let capability = crate::doctor::check_muse_harness_with_context(&temp_context);
            let _ = tx.send(TuiMessage::MuseRecheckFinished { id, capability });
        });
    }

    pub(super) fn finish_muse_recheck(
        &mut self,
        id: u64,
        capability: HarnessCapability,
        tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        let current = id != 0 && id == self.muse_recheck_id;
        if current {
            self.muse_recheck_pending = false;
        }
        let stale = !current || id <= self.diagnostic_applied_id;
        if !stale {
            self.diagnostic_applied_id = id;
            if let Some(report) = &mut self.doctor_report {
                if let Some(entry) = report
                    .harnesses
                    .iter_mut()
                    .find(|h| h.name == HarnessKind::Muse.harness_id())
                {
                    *entry = capability;
                } else {
                    report.harnesses.push(capability);
                }
                // Publish straight from the shared report so an in-flight
                // Antigravity quota refresh cannot delay or suppress this result.
                self.sync_onboarding_harnesses_from_doctor();
            }
        }
        if let Some(tx) = tx {
            self.start_next_diagnostic(tx);
        }
    }

    /// Queue-aware entry point for full Doctor runs: never overlaps a Muse
    /// recheck or another Doctor run.
    pub(super) fn start_full_doctor(&mut self, tx: &mpsc::UnboundedSender<TuiMessage>) {
        if self.doctor_pending || self.muse_recheck_pending || self.muse_recheck_queued {
            self.doctor_queued = true;
            return;
        }
        self.spawn_full_doctor(tx);
    }

    fn spawn_full_doctor(&mut self, tx: &mpsc::UnboundedSender<TuiMessage>) {
        self.doctor_queued = false;
        self.doctor_pending = true;
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let tx = tx.clone();
        let temp_context = crate::repo_temp::ProbeTempContext::for_owner(
            self.state_dir.clone(),
            self.owns_workspace(),
        );
        tokio::spawn(async move {
            if let Ok(report) = tokio::task::spawn_blocking(move || {
                crate::doctor::run_doctor_with_options(crate::doctor::DoctorOptions {
                    verbose_identity: false,
                    temp_context: Some(temp_context),
                })
            })
            .await
            {
                let _ = tx.send(TuiMessage::DoctorFinished(report));
            }
        });
    }

    pub(super) fn start_next_diagnostic(&mut self, tx: &mpsc::UnboundedSender<TuiMessage>) {
        if self.doctor_pending || self.muse_recheck_pending {
            return;
        }
        if self.muse_recheck_queued {
            if self.muse_needs_recheck() {
                self.spawn_muse_recheck(tx);
                return;
            }
            self.muse_recheck_queued = false;
        }
        if self.doctor_queued {
            self.spawn_full_doctor(tx);
        }
    }

    pub(super) fn start_onboarding_git_check(&mut self, tx: &mpsc::UnboundedSender<TuiMessage>) {
        if self.onboarding.is_none() {
            return;
        }
        if self
            .onboarding
            .as_ref()
            .is_some_and(|w| w.project_setup_only)
        {
            self.start_onboarding_detection_if_needed(tx);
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

    pub(super) fn start_onboarding_github_check(&mut self, tx: &mpsc::UnboundedSender<TuiMessage>) {
        self.start_onboarding_github_check_with(
            tx,
            |base, configured_repo, has_git_repo, token| {
                crate::github::probe_github_readiness(
                    &base,
                    configured_repo.as_ref(),
                    has_git_repo,
                    &token,
                )
            },
        );
    }

    pub(super) fn start_onboarding_github_check_with<F>(
        &mut self,
        tx: &mpsc::UnboundedSender<TuiMessage>,
        probe: F,
    ) where
        F: FnOnce(
                Utf8PathBuf,
                Option<GitHubRepo>,
                bool,
                CancellationToken,
            ) -> GitHubReadinessReport
            + Send
            + 'static,
    {
        if self.onboarding.is_none() {
            return;
        }
        let request_id = self.next_onboarding_request_id();
        let token = CancellationToken::new();
        let (configured_repo, has_git_repo) = {
            let Some(wizard) = &mut self.onboarding else {
                return;
            };
            wizard.cancel_github_probe_token();
            wizard.github_probe = OnboardingGitHubProbe::Pending;
            wizard.github_probe_request_id = Some(request_id);
            wizard.github_probe_cancellation_token = Some(token.clone());
            (
                wizard.github_configured_repo.clone(),
                self.git_dir.is_some() || wizard.git == OnboardingGit::Ready,
            )
        };
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let base = self.base_dir.clone();
        let tx = tx.clone();
        tokio::task::spawn_blocking(move || {
            let report = probe(base, configured_repo, has_git_repo, token.clone());
            if !token.is_cancelled() {
                let _ = tx.send(TuiMessage::Onboarding(
                    TuiOnboardingMessage::GitHubChecked { request_id, report },
                ));
            }
        });
    }

    pub(super) fn finish_onboarding_github_check(
        &mut self,
        request_id: u64,
        report: GitHubReadinessReport,
    ) {
        if let Some(wizard) = &mut self.onboarding
            && wizard.github_probe_request_id == Some(request_id)
        {
            wizard.github_probe_request_id = None;
            wizard.github_probe_cancellation_token = None;
            if !wizard.has_saved_github_connector
                && !wizard.github_enabled_touched
                && report.status == GitHubReadinessStatus::Ready
            {
                wizard.github_enabled = true;
            }
            wizard.github_probe = OnboardingGitHubProbe::Checked(report);
        }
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
            wizard.reveal_focus = wizard.step != OnboardingStep::Tests;
        }
    }

    pub(super) fn start_onboarding_from_settings(&mut self) {
        self.settings.popover = None;
        self.restore_committed_theme();
        self.command_palette = None;
        if let Some(onboarding) = &mut self.onboarding {
            onboarding.cancel_pending_tokens();
        }
        let has_saved_github_connector = crate::github::has_saved_github_connector(
            &self.connector_config_projection.snapshot().config,
        );
        let has_workflow_delivery_override = self
            .workflow_git_delivery
            .contains_key(PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID);
        let mut wizard = OnboardingWizard::new(self.doctor_report.as_ref())
            .with_effort(Some(
                self.forgra_config.review.rework_effort.unwrap_or_default(),
            ))
            .with_settings(
                self.max_active_tasks_config,
                self.forgra_config.review.minimum_impact,
            )
            .with_git_and_github(
                GitConfig {
                    remote_push_after_task_delivery: self.remote_push_after_task_delivery,
                    pr_ui_preview: self.pr_ui_preview,
                },
                &self.github_settings,
                has_saved_github_connector,
                has_workflow_delivery_override,
            );
        wizard.subtasks = self.forgra_config.subtasks.minimum_difficulty;
        wizard.refactor = self.forgra_config.refactor.minimum_difficulty;
        wizard.model_preset = self.onboarding_preset;
        self.onboarding = Some(wizard);
        if let Some(tx) = self.runtime_tx.clone()
            && tokio::runtime::Handle::try_current().is_ok()
        {
            self.start_onboarding_git_check(&tx);
            self.start_onboarding_github_check(&tx);
            self.refresh_provider_account(&tx, &CancellationToken::new());
            self.request_muse_recheck(&tx);
        }
        self.status_message = Some("onboarding opened".to_owned());
    }

    fn select_onboarding_tab(
        &mut self,
        step: OnboardingStep,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        self.layout.onboarding_actions.clear();
        let Some(w) = self.onboarding.as_mut() else {
            return;
        };
        if w.step == step || w.test_run_pending || w.editing_command.is_some() {
            return;
        }
        if !w.can_select(step) {
            self.error_message = Some("enable a primary harness before continuing".into());
            return;
        }
        let leaving_tests = w.step == OnboardingStep::Tests;
        let project_setup_only = w.project_setup_only;
        w.set_step(step);
        if step == OnboardingStep::Tests {
            self.start_onboarding_detection_if_needed(tx);
        } else if leaving_tests && !project_setup_only {
            self.sync_onboarding_harnesses_from_doctor();
        }
        if step == OnboardingStep::Harnesses {
            self.request_muse_recheck(tx);
        }
    }

    pub(super) fn handle_onboarding_key(
        &mut self,
        key: KeyEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        self.layout.onboarding_actions.clear();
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
        let mut recheck_github = false;
        if self.handle_onboarding_scroll_key(key) {
            return Ok(());
        }
        if is_onboarding_stop_key(key) && self.stop_pending_onboarding_work() {
            return Ok(());
        }
        {
            let Some(onboarding) = &mut self.onboarding else {
                return Ok(());
            };
            if let Some(value) = &mut onboarding.editing_command {
                onboarding.edit_error = None;
                onboarding.reveal_focus = true;
                match key.code {
                    KeyCode::Esc => onboarding.cancel_command_edit(),
                    KeyCode::Backspace => {
                        value.pop();
                    }
                    KeyCode::Enter => {
                        if let Err(error) = onboarding.commit_command_edit() {
                            onboarding.edit_error = Some(format!("{error:#}"));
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

            if key.code == KeyCode::Esc && key.modifiers.is_empty() {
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

            if let Some(step) = onboarding.destination(key.code) {
                self.select_onboarding_tab(step, app_tx);
                return Ok(());
            }
            let old_preset = onboarding.model_preset;
            match onboarding.step {
                OnboardingStep::Harnesses
                | OnboardingStep::Automation
                | OnboardingStep::Models
                | OnboardingStep::Tasks => match key.code {
                    KeyCode::BackTab => onboarding.move_focus(-1),
                    KeyCode::Tab => {
                        onboarding.move_focus(if key.modifiers.contains(KeyModifiers::SHIFT) {
                            -1
                        } else {
                            1
                        })
                    }
                    KeyCode::Left | KeyCode::Up => onboarding.adjust(-1),
                    KeyCode::Right | KeyCode::Down => onboarding.adjust(1),
                    KeyCode::Char(' ') => match onboarding.setup_focus {
                        OnboardingSetupFocus::Harnesses => {
                            reset_detection = onboarding.toggle_selected_harness()
                        }
                        OnboardingSetupFocus::Preset => {
                            onboarding.model_preset = ModelPreset::default()
                        }
                        OnboardingSetupFocus::MaxActive => onboarding.max_active = None,
                        OnboardingSetupFocus::Subtasks => {
                            onboarding.subtasks = default_subtasks_minimum()
                        }
                        OnboardingSetupFocus::Refactor => onboarding.refactor = Default::default(),
                        OnboardingSetupFocus::Review => {
                            onboarding.minimum = ReviewMinimum::default()
                        }
                        OnboardingSetupFocus::Effort
                            if onboarding.review_effort_controls_enabled() =>
                        {
                            onboarding.effort = ReviewReworkEffort::Adaptive
                        }
                        OnboardingSetupFocus::Effort => {}
                        OnboardingSetupFocus::Automation => {}
                        OnboardingSetupFocus::DeliveryDestination
                        | OnboardingSetupFocus::PushCurrentBranch
                        | OnboardingSetupFocus::PrUiPreview
                        | OnboardingSetupFocus::GitHubEnabled
                        | OnboardingSetupFocus::GitHubCreateForLocalTasks
                        | OnboardingSetupFocus::GitHubClaimOnStart => {}
                    },
                    KeyCode::Char('p') | KeyCode::Char('P')
                        if onboarding.setup_focus == OnboardingSetupFocus::Harnesses =>
                    {
                        reset_detection = onboarding.make_selected_primary();
                    }
                    _ => {}
                },
                OnboardingStep::GitHub => match key.code {
                    KeyCode::Up | KeyCode::BackTab => onboarding.move_focus(-1),
                    KeyCode::Down => onboarding.move_focus(1),
                    KeyCode::Tab => {
                        onboarding.move_focus(if key.modifiers.contains(KeyModifiers::SHIFT) {
                            -1
                        } else {
                            1
                        })
                    }
                    KeyCode::Left | KeyCode::Right | KeyCode::Char(' ') => {
                        onboarding.toggle_github_setting();
                    }
                    KeyCode::Char('r' | 'R')
                        if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT =>
                    {
                        recheck_github = true;
                    }
                    _ => {}
                },
                OnboardingStep::Tests => match key.code {
                    KeyCode::Up | KeyCode::BackTab => {
                        onboarding.move_selected_command(-1);
                    }
                    KeyCode::Down | KeyCode::Tab => {
                        onboarding.move_selected_command(1);
                    }
                    KeyCode::Enter if !onboarding.detection_pending => {
                        apply_onboarding = true;
                    }
                    KeyCode::Char('e') | KeyCode::Char('E') if !onboarding.detection_pending => {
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
                    _ => {}
                },
            }
            reset_detection |= old_preset != onboarding.model_preset;
        }
        if reset_detection {
            self.reset_onboarding_detection();
        }
        if recheck_github {
            self.start_onboarding_github_check(app_tx);
        }
        if let Some(wizard) = &mut self.onboarding {
            wizard.reveal_focus = true;
        }
        if apply_onboarding {
            self.apply_onboarding(app_tx);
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
        self.layout.onboarding_actions.clear();
        onboarding.edit_error = None;
        onboarding.reveal_focus = true;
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
        if (!onboarding.project_setup_only && onboarding.step != OnboardingStep::Tests)
            || onboarding.detection_started
            || onboarding.detection_pending
        {
            return;
        }
        let Some(setup_profile) = self.onboarding_setup_profile(HarnessRole::WorkflowAsk) else {
            if let Some(wizard) = &mut self.onboarding {
                wizard.use_local_detection_without_primary_harness();
            }
            return;
        };
        let setup_harness = setup_profile.harness;
        let harness_options = setup_profile.harness_options();
        let request_id = self.next_onboarding_request_id();
        let Some(onboarding) = &mut self.onboarding else {
            return;
        };
        let cancellation_token = CancellationToken::new();
        if onboarding.project_setup_only {
            onboarding.primary_harness = Some(setup_harness);
        }
        onboarding.start_detection(request_id, cancellation_token.clone());
        let tx = app_tx.clone();
        let base = self.base_dir.clone();
        let state_dir = self.state_dir.clone();
        let project_setup_only = onboarding.project_setup_only;
        tokio::spawn(async move {
            let launch_dir = base.clone();
            let local_tx = tx.clone();
            let check = tokio::task::spawn_blocking(move || {
                let local = detect_project_locally(&launch_dir);
                if !project_setup_only {
                    let _ = local_tx.send(TuiMessage::Onboarding(
                        TuiOnboardingMessage::LocalDetected {
                            request_id,
                            result: local.clone(),
                        },
                    ));
                }
                crate::runtime_config::check_launch_harness_settings(&state_dir).map(|_| local)
            })
            .await
            .map_err(anyhow::Error::from)
            .and_then(|result| result);
            let local = match check {
                Ok(local) => local,
                Err(error) => {
                    let _ = tx.send(TuiMessage::Onboarding(
                        TuiOnboardingMessage::DetectionBlocked {
                            request_id,
                            error: error.to_string(),
                        },
                    ));
                    return;
                }
            };
            if cancellation_token.is_cancelled() {
                return;
            }
            let result = detect_project_with_harness(
                local,
                base,
                setup_harness,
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

    pub(super) fn handle_onboarding_local_detection(
        &mut self,
        request_id: u64,
        result: ProjectDetectionResult,
    ) {
        if let Some(w) = &mut self.onboarding
            && w.detection_pending
            && w.detection_request_id == request_id
        {
            w.set_local(result);
            if w.detection_cancellation_token.is_none() {
                self.stop_pending_onboarding_work();
            }
        }
    }

    pub(super) fn handle_onboarding_detection_blocked(&mut self, request_id: u64, error: String) {
        if let Some(wizard) = &mut self.onboarding
            && wizard.detection_request_id == request_id
        {
            wizard.detection_cancellation_token = None;
            wizard.detection_pending = false;
            wizard.local_pending = false;
            wizard.detection_started = wizard.project_setup_only;
            wizard.detection_warning = Some(error.clone());
            self.error_message = Some(error);
        }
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
        let Some(onboarding) = &mut self.onboarding else {
            return;
        };
        if request_id != onboarding.test_run_request_id || !onboarding.test_run_pending {
            return;
        }
        onboarding.handle_test_run_progress(progress);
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
                    "enable at least one available harness and finish command edits".to_owned(),
                );
                return;
            }
            (
                onboarding.test_commands.clone(),
                onboarding.detection_result.environment_setup.clone(),
            )
        };
        if let Err(error) = crate::runtime_config::check_launch_harness_settings(&self.state_dir) {
            self.error_message = Some(error.to_string());
            return;
        }
        let repair_profile = self.onboarding_setup_profile(HarnessRole::ConflictResolution);
        let request_id = self.next_onboarding_request_id();
        let cancellation_token = CancellationToken::new();
        let Some(onboarding) = &mut self.onboarding else {
            return;
        };
        if onboarding.project_setup_only {
            onboarding.primary_harness = repair_profile.as_ref().map(|profile| profile.harness);
        }
        onboarding.start_test_run(request_id, cancellation_token.clone());

        let tx = app_tx.clone();
        let progress_tx = app_tx.clone();
        let context = OnboardingTestRunContext {
            base: self.base_dir.clone(),
            repair_profile,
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
                onboarding.reveal_first_failed_command();
            }
        }

        if passed {
            if !self.ensure_workspace_owner("apply onboarding") {
                return;
            }
            let persist_result = self.persist_onboarding_config(&outcome.commands);
            if let Err(error) = persist_result {
                if let Some(wizard) = &mut self.onboarding {
                    wizard.test_run_error = Some(error.clone());
                }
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

    fn onboarding_connectors_value(
        &self,
        onboarding: &OnboardingWizard,
    ) -> std::result::Result<Option<serde_json::Value>, String> {
        let current = crate::connectors::load_connector_config(&self.state_dir)
            .map_err(|error| format!("TUI config save failed: {error:#}"))?;
        let original = crate::github::github_settings_from_connector_config(current.clone())
            .map_err(|error| format!("TUI config save failed: {error:#}"))?;
        let mut settings = original.clone();
        settings.enabled = onboarding.github_enabled;
        settings.pr_mode = onboarding.pr_mode;
        settings.create_for_local_tasks = onboarding.github_create_for_local_tasks;
        settings.claim_on_start = onboarding.github_claim_on_start;
        if settings == original {
            return Ok(None);
        }
        let updated = crate::github::apply_github_settings_to_connector_config(current, &settings)
            .map_err(|error| format!("TUI config save failed: {error:#}"))?;
        let wire = crate::runtime_config::tui_document::ConnectorConfigWire::from(updated);
        serde_json::to_value(wire)
            .map(Some)
            .map_err(|error| format!("TUI config save failed: {error:#}"))
    }

    fn publish_applied_git_and_github(&mut self, git: GitConfig) {
        self.remote_push_after_task_delivery = git.remote_push_after_task_delivery;
        self.pr_ui_preview = git.pr_ui_preview;
        let _ = self.reload_connector_config_and_github_settings();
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
        let git = GitConfig {
            remote_push_after_task_delivery: onboarding.remote_push_after_task_delivery,
            pr_ui_preview: onboarding.pr_ui_preview,
        };
        if onboarding.project_setup_only {
            let (current, warning) = load_tui_config(&self.state_dir);
            if let Some(error) = warning {
                return Err(format!("TUI config save failed: {error}"));
            }
            let connectors = self.onboarding_connectors_value(onboarding)?;
            let mut overrides = current.workflow_overrides;
            ensure_replan_manual_automation(&mut overrides);
            set_onboarding_test_commands(&mut overrides, commands);
            self.forgra_config = crate::harness_config::save_project_tests(
                &self.state_dir,
                commands,
                onboarding.detection_result.environment_setup.as_ref(),
                || {
                    save_tui_project_setup_config(
                        &self.state_dir,
                        &onboarding_completed_at(),
                        &overrides,
                        git,
                        connectors.clone(),
                    )
                },
            )
            .map_err(|error| format!("Saving project tests failed: {error:#}"))?;
            self.invalidate_config_inputs();
            self.workflow_overrides = overrides;
            self.publish_workspace_automation();
            self.publish_applied_git_and_github(git);
            if let Some(onboarding) = &mut self.onboarding {
                onboarding.cancel_pending_tokens();
            }
            self.onboarding = None;
            self.status_message = Some("Project setup saved".into());
            return Ok(());
        }
        let enabled_harnesses = onboarding.enabled_harnesses();
        let primary_harness = onboarding
            .primary_harness
            .expect("apply_enabled checked primary harness");
        let automation = onboarding.automation;
        let approval_policy = automation.approval_policy();
        let max_active = onboarding.max_active;
        let commands = (onboarding.command_source != CommandSource::Omitted
            || !commands.is_empty())
        .then_some(commands);
        let minimum = onboarding.minimum;
        let subtasks = onboarding.subtasks;
        let refactor = onboarding.refactor;
        let effort = onboarding.effort;
        let model_preset = onboarding.model_preset;
        let config_path = crate::harness_config::config_path(&self.state_dir);
        let previous_config = snapshot_optional_file(&config_path)
            .map_err(|error| format!("Reading onboarding configuration failed: {error:#}"))?;
        let mut config_write = None;
        let persist_result =
            (|| -> std::result::Result<(ForgraConfig, WorkflowOverrides), String> {
                let written = crate::harness_config::apply_onboarding_config(
                    &self.state_dir,
                    &enabled_harnesses,
                    primary_harness,
                    model_preset,
                    approval_policy,
                    commands,
                    onboarding.detection_result.environment_setup.as_ref(),
                    Some(crate::harness_config::OnboardingThresholds {
                        review: minimum,
                        effort,
                        subtasks,
                        refactor,
                    }),
                )
                .map_err(|error| format!("Forgra config save failed: {error:#}"))?;
                config_write = Some(written);
                let config = load_validated_forgra_config(&self.state_dir)
                    .map_err(|error| format!("Forgra config reload failed: {error:#}"))?;
                let (current, warning) = load_tui_config(&self.state_dir);
                if let Some(error) = warning {
                    return Err(format!("TUI config save failed: {error}"));
                }
                let connectors = self.onboarding_connectors_value(onboarding)?;
                let mut overrides = current.workflow_overrides;
                apply_onboarding_workflow_overrides(
                    &mut overrides,
                    &self.base_dir,
                    automation,
                    commands,
                )
                .map_err(|error| format!("TUI config save failed: {error:#}"))?;
                let marker = OnboardingConfig {
                    model_preset,
                    completed_version: Some(ONBOARDING_VERSION),
                    completed_at: Some(onboarding_completed_at()),
                    skipped: false,
                };
                save_tui_onboarding_apply_config(
                    &self.state_dir,
                    marker,
                    &overrides,
                    git,
                    connectors,
                    max_active,
                    approval_policy,
                )
                .map_err(|error| format!("TUI config save failed: {error:#}"))?;
                Ok::<_, String>((config, overrides))
            })();
        let (mut config, overrides) = match persist_result {
            Ok(result) => result,
            Err(error) => {
                let mut message = error;
                if let Some(written) = config_write
                    && let Err(restore) = restore_optional_file_if_unchanged(
                        &config_path,
                        previous_config.as_deref(),
                        Some(&written.bytes),
                    )
                {
                    message.push_str(&format!(
                        ". Restoring onboarding configuration failed: {restore:#}"
                    ));
                    if let Err(restore) = crate::harness_config::restore_onboarding_review(
                        &self.state_dir,
                        (minimum, effort),
                        written.previous_review,
                    ) {
                        message
                            .push_str(&format!(". Restoring review settings failed: {restore:#}"));
                    }
                }
                return Err(message);
            }
        };
        // Persistence succeeded; publish the new runtime preference immediately.
        config.model_preset = model_preset;
        self.invalidate_config_inputs();
        self.onboarding_preset = model_preset;
        self.max_active_tasks_config = max_active;
        self.max_active_tasks = effective_max_active_tasks(max_active);
        self.forgra_config = config;
        self.workflow_overrides = overrides;
        self.publish_workspace_automation();
        self.apply_chat_default_mode_approval(approval_policy);
        self.publish_applied_git_and_github(git);
        self.config_warning = None;
        self.harness_limits_refresh_due = true;
        self.invalidate_opencode_limits();
        if let Some(onboarding) = &mut self.onboarding {
            onboarding.cancel_pending_tokens();
        }
        self.onboarding = None;
        self.status_message = Some("onboarding applied".to_owned());
        Ok(())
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

fn snapshot_optional_file(path: &Utf8Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("reading {path}")),
    }
}

fn restore_optional_file_if_unchanged(
    path: &Utf8Path,
    previous: Option<&[u8]>,
    expected: Option<&[u8]>,
) -> Result<()> {
    let current = snapshot_optional_file(path)?;
    if current.as_deref() == previous {
        return Ok(());
    }
    if current.as_deref() != expected {
        bail!("{path} changed during onboarding");
    }
    match previous {
        Some(bytes) => crate::artifacts::write_atomic_bytes(path.as_std_path(), bytes)
            .with_context(|| format!("restoring {path}")),
        None => match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error).with_context(|| format!("removing {path}")),
        },
    }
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

fn is_onboarding_stop_key(key: KeyEvent) -> bool {
    matches!(key.code, KeyCode::Char('s') | KeyCode::Char('S')) && key.modifiers.is_empty()
}

impl TuiApp {
    fn onboarding_setup_profile(&self, role: HarnessRole) -> Option<HarnessProfile> {
        let wizard = self.onboarding.as_ref()?;
        if wizard.project_setup_only {
            let mut profile =
                effective_profile_for_role(&self.forgra_config, &self.model_catalog, role);
            profile.codex_sandbox = (profile.harness.real_kind() == HarnessKind::Codex)
                .then_some(CodexSandboxMode::ReadOnly);
            profile.approval_policy = Some(ApprovalPolicy::Auto);
            let enabled = &self.forgra_config.harnesses.enabled;
            return (enabled.is_empty() || enabled.contains(&profile.harness)).then_some(profile);
        }
        let primary_harness = wizard.primary_harness?;
        let pair = crate::harness_config::preset_selection_with_catalog(
            primary_harness,
            Some(&self.model_catalog),
            wizard.model_preset,
            Some(role),
        );
        let (model, effort) = match pair {
            Some((model, effort)) => (Some(model), effort),
            None => (None, None),
        };
        Some(HarnessProfile {
            opencode_agent: None,
            harness: primary_harness,
            model,
            effort,
            codex_service_tier: None,
            codex_sandbox: None,
            approval_policy: None,
        })
    }
}

async fn detect_project_with_harness(
    local: ProjectDetectionResult,
    base: Utf8PathBuf,
    primary_harness: HarnessKind,
    harness_options: HarnessOptions,
    adapters: HarnessAdapterMap,
    cancellation_token: CancellationToken,
) -> ProjectDetectionResult {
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
        harness_role: Some(HarnessRole::WorkflowAsk),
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
    let Some(profile) = &context.repair_profile else {
        return OnboardingTestRunOutcome {
            phase: OnboardingTestRunPhase::InitialTests,
            commands,
            result: initial_failure.result,
            initial_result: None,
            error: Some(
                "Tests failed. No conflict resolution provider is enabled for repair.".into(),
            ),
        };
    };
    on_progress(OnboardingTestRunProgress::RepairStarted {
        result: initial_failure.result.clone(),
        error: initial_failure.error.clone(),
    });
    let repair_result = repair_onboarding_test_commands(
        &context,
        profile,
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
    profile: &HarnessProfile,
    commands: &[Vec<String>],
    failed_result: Option<&RunTestsResult>,
    failure_error: Option<&str>,
) -> Result<Vec<Vec<String>>> {
    let project_environment =
        project_environment_for_setup(&context.base, context.environment_setup.as_ref());
    let prompt = test_command_repair_prompt(&context.base, commands, failed_result, failure_error)?;
    let request = HarnessRequest {
        harness: profile.harness,
        harness_role: Some(HarnessRole::ConflictResolution),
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
        options: profile.harness_options(),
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
                    .map(|command| {
                        let safe = crate::log_redaction::redact_command_args(command);
                        format!("- {}", command_line(&safe))
                    })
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

    unknown_project()
}

fn unknown_project() -> ProjectDetectionResult {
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
                node.automation = if workflow_id == PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
                    && step.id == "replan"
                    && automation == OnboardingAutomationChoice::Auto
                {
                    // Auto inherits the graph default for every step
                    // except Replan, which keeps an explicit Manual choice.
                    Some(step.automation)
                } else {
                    automation.step_automation()
                };
            });
        }
    }
    let Some(commands) = commands else {
        return Ok(());
    };
    set_onboarding_test_commands(overrides, commands);
    Ok(())
}

fn set_onboarding_test_commands(overrides: &mut WorkflowOverrides, commands: &[Vec<String>]) {
    update_workflow_override_node(
        overrides,
        PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID,
        TESTS_STEP_ID,
        |node| {
            node.commands = Some(commands.to_vec());
        },
    );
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
    fn onboarding_preset_change_cancels_detection_and_keeps_manual_commands() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root).unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        let id = app.next_onboarding_request_id();
        let token = CancellationToken::new();
        let wizard = app.onboarding.as_mut().unwrap();
        wizard.set_step(OnboardingStep::Models);
        wizard.start_detection(id, token.clone());
        wizard.editing_command = Some("cargo test".into());
        wizard.commit_command_edit().unwrap();
        let commands = wizard.test_commands.clone();
        let mut stale = wizard.detection_result.clone();
        stale.source = "stale".into();
        let _guard = crate::tui::guarded_fs::forbid_io();
        app.handle_onboarding_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE), &tx)
            .unwrap();
        assert!(token.is_cancelled());
        app.handle_onboarding_detection_finished(id, stale);
        let wizard = app.onboarding.as_ref().unwrap();
        assert_eq!(wizard.model_preset, ModelPreset::Quality);
        assert_ne!(wizard.detection_result.source, "stale");
        assert!(!wizard.detection_started);
        assert_eq!(wizard.test_commands, commands);
        app.handle_onboarding_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE), &tx)
            .unwrap();
        assert_eq!(
            app.onboarding.as_ref().unwrap().model_preset,
            ModelPreset::Balance
        );
    }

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
        let mut wizard = OnboardingWizard::new(None);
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
            &[command(["cargo", "test", "--token", "private-value"])],
            None,
            Some("test command failed"),
        )
        .unwrap();
        assert!(!repair.contains("private-value"));
        assert!(repair.contains("cargo test"));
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
            detect_project_locally(&root),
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
            detect_project_locally(&root),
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
            detect_project_locally(&root),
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
            detect_project_locally(&root),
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
        let mut wizard = OnboardingWizard::new(None);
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
            OnboardingWizard::new(Some(&report)).primary_harness,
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
                OnboardingWizard::new(Some(&report)).primary_harness,
                Some(primary)
            );
        }
        wizard.apply_doctor_report(&report);
        assert_eq!(
            wizard.enabled_harnesses(),
            vec![HarnessKind::Codex, HarnessKind::Antigravity]
        );
        let mut automatic = OnboardingWizard::new(Some(&report));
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
            OnboardingAutomationChoice::Auto.approval_policy(),
            ApprovalPolicy::Auto
        );
        assert_eq!(
            OnboardingAutomationChoice::FullAccess.approval_policy(),
            ApprovalPolicy::FullAccess
        );
        assert_eq!(
            OnboardingAutomationChoice::default(),
            OnboardingAutomationChoice::FullAccess
        );
        assert_eq!(OnboardingAutomationChoice::Auto.step_automation(), None);
        assert_eq!(
            OnboardingAutomationChoice::FullAccess.step_automation(),
            Some(StepAutomationMode::Automatic)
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
            OnboardingAutomationChoice::FullAccess,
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
                OnboardingAutomationChoice::Auto,
                Some(&[]),
            )
            .unwrap();
            assert_eq!(
                overrides[PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID]["plan"].skill,
                Some(selection)
            );
        }
    }

    #[test]
    fn onboarding_workflow_overrides_set_replan_automation_per_preset() {
        let (_temp, root) = temp_utf8_dir();
        for (choice, plan, replan) in [
            (
                OnboardingAutomationChoice::Auto,
                None,
                Some(StepAutomationMode::Manual),
            ),
            (
                OnboardingAutomationChoice::FullAccess,
                Some(StepAutomationMode::Automatic),
                Some(StepAutomationMode::Automatic),
            ),
        ] {
            let mut overrides = WorkflowOverrides::default();
            // Opposing previous choices with surviving non-automation fields.
            update_workflow_override_node(
                &mut overrides,
                PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID,
                "plan",
                |node| {
                    node.automation = Some(StepAutomationMode::Automatic);
                    node.skill = Some(StepSkillOverride::Skill("grill-me".to_owned()));
                },
            );
            update_workflow_override_node(
                &mut overrides,
                PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID,
                "replan",
                |node| {
                    node.automation = Some(StepAutomationMode::Automatic);
                    node.model = Some("gpt-5.4".to_owned());
                },
            );

            apply_onboarding_workflow_overrides(&mut overrides, &root, choice, None).unwrap();

            let plan_node = &overrides[PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID]["plan"];
            assert_eq!(plan_node.automation, plan, "{choice:?}");
            assert_eq!(
                plan_node.skill,
                Some(StepSkillOverride::Skill("grill-me".to_owned())),
                "{choice:?}"
            );
            let replan_node = &overrides[PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID]["replan"];
            assert_eq!(replan_node.automation, replan, "{choice:?}");
            assert_eq!(replan_node.model.as_deref(), Some("gpt-5.4"), "{choice:?}");
        }
    }
}
