use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;

use anyhow::{Context, Result, anyhow, bail};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};

use crate::artifacts::{forgra_root, write_json};
use crate::automation::{AutomationConfig, validate_automation_config};
use crate::harness_adapters::{ApprovalPolicy, CodexSandboxMode, CodexServiceTier, HarnessOptions};
use crate::harness_catalog::{
    DEFAULT_REASONING_EFFORT, GIT_CONFLICT_REASONING_EFFORT, HarnessCatalog,
};
use crate::workflows::types::{HarnessKind, HarnessRole};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HarnessRoleInfo {
    pub role: HarnessRole,
    pub id: &'static str,
    pub default_harness: HarnessKind,
}

const DEFAULT_ROLE_HARNESS: HarnessKind = HarnessKind::Codex;
const CODEX_WORKFLOW_DEEP_REASONING_EFFORT: &str = "xhigh";
pub const DEFAULT_OPENCODE_MODEL: &str = "opencode-go/deepseek-v4.1-flash";
pub(crate) const MUSE_DEFAULT_MODEL: &str = "muse-ember-1.1";
pub(crate) const MUSE_DEFAULT_EFFORT: &str = "max";
pub const DEFAULT_QUEUE_TEST_TIMEOUT_SECONDS: u64 = 60 * 30;

pub const HARNESS_ROLE_INFOS: [HarnessRoleInfo; 18] = [
    HarnessRoleInfo {
        role: HarnessRole::Git,
        id: "git",
        default_harness: DEFAULT_ROLE_HARNESS,
    },
    HarnessRoleInfo {
        role: HarnessRole::ConflictResolution,
        id: "git_conflict_resolution",
        default_harness: DEFAULT_ROLE_HARNESS,
    },
    HarnessRoleInfo {
        role: HarnessRole::WorkflowAsk,
        id: "ask",
        default_harness: DEFAULT_ROLE_HARNESS,
    },
    HarnessRoleInfo {
        role: HarnessRole::Explain,
        id: "explain",
        default_harness: DEFAULT_ROLE_HARNESS,
    },
    HarnessRoleInfo {
        role: HarnessRole::UiPreview,
        id: "ui_preview",
        default_harness: DEFAULT_ROLE_HARNESS,
    },
    HarnessRoleInfo {
        role: HarnessRole::WorkflowPlan,
        id: "plan",
        default_harness: DEFAULT_ROLE_HARNESS,
    },
    HarnessRoleInfo {
        role: HarnessRole::Classification,
        id: "classification",
        default_harness: DEFAULT_ROLE_HARNESS,
    },
    HarnessRoleInfo {
        role: HarnessRole::Labeling,
        id: "labeling",
        default_harness: DEFAULT_ROLE_HARNESS,
    },
    HarnessRoleInfo {
        role: HarnessRole::Replan,
        id: "replan",
        default_harness: DEFAULT_ROLE_HARNESS,
    },
    HarnessRoleInfo {
        role: HarnessRole::Refactor,
        id: "refactor",
        default_harness: DEFAULT_ROLE_HARNESS,
    },
    HarnessRoleInfo {
        role: HarnessRole::ImplementXHigh,
        id: "implement_xhigh",
        default_harness: DEFAULT_ROLE_HARNESS,
    },
    HarnessRoleInfo {
        role: HarnessRole::ImplementHigh,
        id: "implement_high",
        default_harness: DEFAULT_ROLE_HARNESS,
    },
    HarnessRoleInfo {
        role: HarnessRole::ImplementMedium,
        id: "implement_medium",
        default_harness: DEFAULT_ROLE_HARNESS,
    },
    HarnessRoleInfo {
        role: HarnessRole::ImplementLow,
        id: "implement_low",
        default_harness: DEFAULT_ROLE_HARNESS,
    },
    HarnessRoleInfo {
        role: HarnessRole::ReviewXHigh,
        id: "review_xhigh",
        default_harness: DEFAULT_ROLE_HARNESS,
    },
    HarnessRoleInfo {
        role: HarnessRole::ReviewHigh,
        id: "review_high",
        default_harness: DEFAULT_ROLE_HARNESS,
    },
    HarnessRoleInfo {
        role: HarnessRole::ReviewMedium,
        id: "review_medium",
        default_harness: DEFAULT_ROLE_HARNESS,
    },
    HarnessRoleInfo {
        role: HarnessRole::ReviewLow,
        id: "review_low",
        default_harness: DEFAULT_ROLE_HARNESS,
    },
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ForgraConfig {
    pub(crate) remembered_opencode: BTreeMap<HarnessRole, OpenCodeSelection>,
    pub harnesses: HarnessesConfig,
    pub harness_profiles: BTreeMap<String, HarnessProfile>,
    pub roles: BTreeMap<HarnessRole, String>,
    // Only used to reproduce existing Codex trust fingerprints.
    pub(crate) legacy_fast_profile: Option<String>,
    pub queue: QueueConfig,
    pub automation: AutomationConfig,
    pub project_environment: ProjectEnvironmentConfig,
    pub worktrees: WorktreeConfig,
    pub replan: ReplanConfig,
    pub refactor: RefactorConfig,
    pub subtasks: SubtasksConfig,
    pub classification: ClassificationConfig,
    pub labeling: LabelingConfig,
    pub questions: QuestionsConfig,
    pub review: ReviewConfig,
    // Runtime-only: populated from the project's validated TUI preference.
    pub(crate) model_preset: ModelPreset,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HarnessProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opencode_agent: Option<String>,
    pub harness: HarnessKind,
    pub model: Option<String>,
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_service_tier: Option<CodexServiceTier>,
    pub codex_sandbox: Option<CodexSandboxMode>,
    pub approval_policy: Option<ApprovalPolicy>,
}

impl HarnessProfile {
    pub(crate) fn for_display(mut self, catalog: &HarnessCatalog) -> Self {
        if self.harness.real_kind() == HarnessKind::Antigravity {
            catalog.preview_antigravity_selection(&mut self.model, &mut self.effort);
        }
        self
    }

    pub(crate) fn picker_presets(&self) -> impl Iterator<Item = String> {
        self.model.clone().into_iter().chain(
            (self.harness.real_kind() == HarnessKind::OpenCode)
                .then(|| DEFAULT_OPENCODE_MODEL.to_owned()),
        )
    }

    pub(crate) fn select_model(&mut self, catalog: &HarnessCatalog, selection: &str) {
        if self.harness.real_kind() == HarnessKind::Antigravity {
            (self.model, self.effort) = catalog.harness(self.harness).select_antigravity_model(
                self.model.as_deref(),
                self.effort.as_deref(),
                selection,
            );
        } else {
            let model = normalized_optional_value(Some(selection));
            if matches!(
                self.harness.real_kind(),
                HarnessKind::OpenCode
                    | HarnessKind::Muse
                    | HarnessKind::Claude
                    | HarnessKind::Copilot
            ) && self.model != model
            {
                self.effort = None;
            }
            self.model = model;
        }
    }

    pub(crate) fn apply_step_model_settings(
        &mut self,
        harness: Option<HarnessKind>,
        model: &Option<String>,
        effort: &Option<String>,
    ) {
        let next = harness.unwrap_or(self.harness);
        let harness_changed = self.harness.real_kind() != next.real_kind();
        if model.is_some() || harness_changed {
            self.model.clone_from(model);
        }
        // Providers with automatic effort reset it when the model changes.
        if effort.is_some() || harness_changed || (next.uses_provider_defaults() && model.is_some())
        {
            self.effort.clone_from(effort);
        }
        if next.real_kind() != HarnessKind::Codex {
            self.codex_sandbox = None;
            self.codex_service_tier = None;
        }
        if harness_changed {
            self.opencode_agent = None;
        }
        self.harness = next;
    }

    pub fn harness_options(&self) -> HarnessOptions {
        HarnessOptions {
            opencode_agent: self.opencode_agent.clone(),
            model: normalized_optional_value(self.model.as_deref()),
            effort: normalized_optional_value(self.effort.as_deref()),
            codex_service_tier: self.codex_service_tier,
            codex_sandbox: self.codex_sandbox,
            approval_policy: self.approval_policy,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawQueueConfig")]
pub struct QueueConfig {
    pub tests: Vec<Vec<String>>,
    pub test_timeout_seconds: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawQueueConfig {
    #[serde(default, deserialize_with = "present_queue_value")]
    tests: Option<Vec<Vec<String>>>,
    #[serde(default, deserialize_with = "present_queue_value")]
    test_timeout_seconds: Option<u64>,
}

// A missing key inherits its default, but an explicit null is invalid.
fn present_queue_value<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

impl TryFrom<RawQueueConfig> for QueueConfig {
    type Error = anyhow::Error;

    fn try_from(raw: RawQueueConfig) -> Result<Self> {
        Ok(Self {
            tests: raw.tests.unwrap_or_default(),
            test_timeout_seconds: raw
                .test_timeout_seconds
                .unwrap_or_else(default_queue_test_timeout_seconds),
        })
    }
}

impl Default for QueueConfig {
    fn default() -> Self {
        Self {
            tests: Vec::new(),
            test_timeout_seconds: default_queue_test_timeout_seconds(),
        }
    }
}

fn default_queue_test_timeout_seconds() -> u64 {
    DEFAULT_QUEUE_TEST_TIMEOUT_SECONDS
}

#[derive(Debug, Clone, Default, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectEnvironmentConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<ProjectEnvironmentSetup>,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectEnvironmentSetup {
    pub kind: ProjectEnvironmentSetupKind,
    pub installation: String,
    pub host_arch: String,
    pub target_arch: String,
}

impl ProjectEnvironmentSetup {
    pub fn visual_studio_dev_shell_latest_x64() -> Self {
        Self {
            kind: ProjectEnvironmentSetupKind::VisualStudioDevShell,
            installation: "latest".to_owned(),
            host_arch: "x64".to_owned(),
            target_arch: "x64".to_owned(),
        }
    }

    pub fn display_label(&self) -> String {
        match self.kind {
            ProjectEnvironmentSetupKind::VisualStudioDevShell => format!(
                "Visual Studio Dev Shell, {}, host {}, target {}",
                self.installation, self.host_arch, self.target_arch
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum ProjectEnvironmentSetupKind {
    VisualStudioDevShell,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HarnessesConfig {
    pub enabled: Vec<HarnessKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorktreeConfig {
    #[serde(default = "default_worktree_reuse")]
    pub reuse: bool,
}

impl Default for WorktreeConfig {
    fn default() -> Self {
        Self {
            reuse: default_worktree_reuse(),
        }
    }
}

fn default_worktree_reuse() -> bool {
    true
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawForgraConfig {
    #[serde(default)]
    remembered_opencode: BTreeMap<HarnessRole, OpenCodeSelection>,
    #[serde(default, rename = "implement_eta")]
    _legacy_eta: Option<serde::de::IgnoredAny>,
    #[serde(default)]
    harnesses: RawHarnessesConfig,
    #[serde(default)]
    harness_profiles: BTreeMap<String, RawHarnessProfile>,
    #[serde(default)]
    roles: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    queue: QueueConfig,
    #[serde(default)]
    automation: AutomationConfig,
    #[serde(default)]
    project_environment: ProjectEnvironmentConfig,
    #[serde(default)]
    worktrees: WorktreeConfig,
    #[serde(default)]
    replan: ReplanConfig,
    #[serde(default)]
    refactor: RefactorConfig,
    #[serde(default, deserialize_with = "crate::json_object::deserialize_object")]
    subtasks: SubtasksConfig,
    #[serde(default, deserialize_with = "crate::json_object::deserialize_object")]
    classification: ClassificationConfig,
    #[serde(default, deserialize_with = "crate::json_object::deserialize_object")]
    labeling: LabelingConfig,
    #[serde(default, deserialize_with = "crate::json_object::deserialize_object")]
    questions: QuestionsConfig,
    #[serde(default)]
    review: ReviewConfig,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHarnessesConfig {
    #[serde(default)]
    enabled: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHarnessProfile {
    opencode_agent: Option<String>,
    harness: String,
    model: Option<String>,
    effort: Option<String>,
    #[serde(default)]
    codex_service_tier: Option<CodexServiceTier>,
    codex_sandbox: Option<CodexSandboxMode>,
    approval_policy: Option<ApprovalPolicy>,
}

pub fn load_forgra_config(base: &Utf8Path) -> (ForgraConfig, Option<String>) {
    let path = config_path(base);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return (ForgraConfig::default(), None);
        }
        Err(error) => {
            return (
                ForgraConfig::default(),
                Some(format!("Forgra config ignored at {path}: {error}")),
            );
        }
    };

    match parse_forgra_config(&text) {
        Ok(config) => (config, None),
        Err(error) => (
            ForgraConfig::default(),
            Some(format!("Forgra config ignored at {path}: {error:#}")),
        ),
    }
}

fn expand_copied_role(
    roles: &mut BTreeMap<HarnessRole, String>,
    harness_profiles: &mut BTreeMap<String, HarnessProfile>,
    legacy_fast_profile: Option<&str>,
    role: HarnessRole,
    source_role: HarnessRole,
) {
    let explicit = roles.remove(&role);
    let mut copy = explicit
        .as_ref()
        .and_then(|name| harness_profiles.get(name).cloned())
        .or_else(|| {
            roles
                .get(&source_role)
                .and_then(|name| harness_profiles.get(name).cloned())
        })
        .unwrap_or_else(|| default_profile_for_role(source_role));
    if role.read_only_role() {
        clear_read_only_permissions(&mut copy);
    }
    let name = explicit
        .filter(|name| {
            !roles.values().any(|other| other == name) && legacy_fast_profile != Some(name.as_str())
        })
        .unwrap_or_else(|| unused_profile_name(harness_profiles, role));
    harness_profiles.insert(name.clone(), copy);
    roles.insert(role, name);
}

pub fn parse_forgra_config(text: &str) -> Result<ForgraConfig> {
    let raw: RawForgraConfig = serde_json::from_str(text)?;
    let harnesses = parse_harnesses_config(raw.harnesses)?;
    let mut harness_profiles = BTreeMap::new();
    for (name, profile) in raw.harness_profiles {
        let profile = parse_harness_profile(&name, profile)?;
        harness_profiles.insert(name, profile);
    }

    let mut roles = BTreeMap::new();
    let mut legacy_fast_profile = None;
    for (role, profile_name) in raw.roles {
        if role == "fast" {
            legacy_fast_profile = profile_name.as_str().map(str::to_owned);
            continue;
        }
        let profile_name: String = serde_json::from_value(profile_name)?;
        let role = match role.as_str() {
            "implement" => HarnessRole::WorkflowImplement,
            "review" => HarnessRole::WorkflowReview,
            _ => parse_harness_role(&role)?,
        };
        if !harness_profiles.contains_key(&profile_name) {
            return Err(anyhow!(
                "role '{}' references missing harness profile '{}'",
                role_id(role),
                profile_name
            ));
        }
        roles.insert(role, profile_name);
    }
    // Split before difficulty expansion so a shared mapping cannot displace a trusted role.
    expand_copied_role(
        &mut roles,
        &mut harness_profiles,
        legacy_fast_profile.as_deref(),
        HarnessRole::Classification,
        HarnessRole::WorkflowPlan,
    );

    // Expand in memory before trust evaluation. Each difficulty owns a distinct
    // profile, including when explicit mappings share a profile with another role.
    for (legacy, family) in DIFFICULTY_ROLES {
        let inherited = roles.remove(&legacy);
        let [xhigh, high, medium, low] = family;
        for role in [high, medium, low, xhigh] {
            let explicit = roles.get(&role);
            let source = if role == xhigh {
                roles.get(&high)
            } else {
                inherited.as_ref()
            };
            if explicit.is_some_and(|source| {
                !roles
                    .iter()
                    .any(|(other, name)| *other != role && name == source)
            }) {
                continue;
            }
            let profile = match explicit.or(source) {
                Some(name) => harness_profiles[name].clone(),
                None if role == xhigh => default_profile_for_role(high),
                None => continue,
            };
            let name = unused_profile_name(&harness_profiles, role);
            harness_profiles.insert(name.clone(), profile);
            roles.insert(role, name);
        }
    }
    // Run after difficulty expansion so legacy `roles.implement` populates
    // `implement_medium` before `ui_preview` copies it, and after
    // `Classification` so `labeling` copies the materialized profile.
    for (role, source_role) in [
        (HarnessRole::Explain, HarnessRole::WorkflowAsk),
        (HarnessRole::UiPreview, HarnessRole::ImplementMedium),
        (HarnessRole::Labeling, HarnessRole::Classification),
    ] {
        expand_copied_role(
            &mut roles,
            &mut harness_profiles,
            legacy_fast_profile.as_deref(),
            role,
            source_role,
        );
    }
    validate_automation_config(&raw.automation)?;
    validate_queue_config(&raw.queue)?;

    Ok(ForgraConfig {
        remembered_opencode: raw.remembered_opencode,
        harnesses,
        harness_profiles,
        roles,
        legacy_fast_profile,
        queue: raw.queue,
        automation: raw.automation,
        project_environment: raw.project_environment,
        worktrees: raw.worktrees,
        review: raw.review,
        replan: raw.replan,
        refactor: raw.refactor,
        subtasks: raw.subtasks,
        classification: raw.classification,
        labeling: raw.labeling,
        questions: raw.questions,
        model_preset: ModelPreset::default(),
    })
}

fn validate_queue_config(config: &QueueConfig) -> Result<()> {
    if config.test_timeout_seconds == 0 {
        bail!("queue.test_timeout_seconds must be positive");
    }
    Ok(())
}

fn parse_harnesses_config(raw: RawHarnessesConfig) -> Result<HarnessesConfig> {
    let mut enabled = Vec::new();
    for (index, harness) in raw.enabled.into_iter().enumerate() {
        let harness = HarnessKind::from_harness_id(harness.trim()).ok_or_else(|| {
            anyhow!(
                "unknown enabled harness '{}' in harnesses.enabled[{index}]",
                harness
            )
        })?;
        if !enabled.contains(&harness) {
            enabled.push(harness);
        }
    }
    Ok(HarnessesConfig { enabled })
}

fn parse_harness_profile(name: &str, profile: RawHarnessProfile) -> Result<HarnessProfile> {
    let harness = HarnessKind::from_harness_id(&profile.harness).ok_or_else(|| {
        anyhow!(
            "unknown harness '{}' in harness_profiles.{name}.harness",
            profile.harness
        )
    })?;
    for (field, value) in [("model", &profile.model), ("effort", &profile.effort)] {
        if value
            .as_deref()
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("default"))
        {
            bail!(
                "harness profile '{}' sets {field} to the removed 'default' sentinel; omit {field} to inherit",
                name
            );
        }
    }
    if profile.codex_sandbox.is_some() && harness != HarnessKind::Codex {
        bail!(
            "harness profile '{}' sets codex_sandbox, but codex_sandbox is only valid for codex profiles",
            name
        );
    }
    if profile.codex_service_tier.is_some() && harness != HarnessKind::Codex {
        bail!(
            "harness profile '{}' sets codex_service_tier, but codex_service_tier is only valid for codex profiles",
            name
        );
    }
    let opencode_agent = normalized_optional_value(profile.opencode_agent.as_deref());
    if let Some(agent) = &opencode_agent
        && (harness != HarnessKind::OpenCode
            || agent == "forgra-readonly"
            || agent.chars().any(char::is_control))
    {
        bail!("invalid opencode_agent for profile '{name}'");
    }
    Ok(HarnessProfile {
        opencode_agent,
        harness,
        model: normalized_optional_value(profile.model.as_deref()),
        effort: normalized_optional_value(profile.effort.as_deref()),
        codex_service_tier: profile.codex_service_tier,
        codex_sandbox: profile.codex_sandbox,
        approval_policy: profile.approval_policy,
    })
}

pub fn config_path(base: &Utf8Path) -> Utf8PathBuf {
    forgra_root(base).join("config.json")
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewReworkEffort {
    #[default]
    Same,
    Adaptive,
    AlwaysHigher,
}
impl ReviewReworkEffort {
    pub const ALL: [Self; 3] = [Self::Same, Self::Adaptive, Self::AlwaysHigher];
    pub fn label(self) -> &'static str {
        match self {
            Self::Same => "Same",
            Self::Adaptive => "Adaptive",
            Self::AlwaysHigher => "Always higher",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u8")]
pub struct AutoReviewReworks(u8);

impl AutoReviewReworks {
    pub const ALL: [Self; 4] = [Self(0), Self(1), Self(2), Self(3)];

    pub fn count(self) -> usize {
        usize::from(self.0)
    }
}

impl Default for AutoReviewReworks {
    fn default() -> Self {
        Self(1)
    }
}

impl TryFrom<u8> for AutoReviewReworks {
    type Error = &'static str;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::ALL
            .get(usize::from(value))
            .copied()
            .ok_or("review.max_auto_reworks must be an integer from 0 through 3")
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ReviewConfig {
    pub max_auto_reworks: AutoReviewReworks,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rework_effort: Option<ReviewReworkEffort>,
    pub minimum_impact: crate::workflows::types::ReviewMinimum,
}

impl<'de> Deserialize<'de> for ReviewConfig {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::{Error, IntoDeserializer, MapAccess, Visitor};

        // Derived struct and enum deserializers also accept arrays and tagged objects.
        struct ReviewVisitor;
        impl<'de> Visitor<'de> for ReviewVisitor {
            type Value = ReviewConfig;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a review settings object")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut minimum = None;
                let mut rework_effort = None;
                let mut max_auto_reworks = None;
                while let Some(key) = map.next_key::<String>()? {
                    if key == "max_auto_reworks" {
                        if max_auto_reworks.is_some() {
                            return Err(Error::duplicate_field("max_auto_reworks"));
                        }
                        max_auto_reworks = Some(map.next_value()?);
                        continue;
                    }
                    if key == "rework_effort" {
                        if rework_effort.is_some() {
                            return Err(Error::duplicate_field("rework_effort"));
                        }
                        rework_effort = Some(Deserialize::deserialize(
                            map.next_value::<String>()?.into_deserializer(),
                        )?);
                        continue;
                    }
                    if key != "minimum_impact" {
                        return Err(Error::unknown_field(
                            &key,
                            &["minimum_impact", "rework_effort", "max_auto_reworks"],
                        ));
                    }
                    if minimum.is_some() {
                        return Err(Error::duplicate_field("minimum_impact"));
                    }
                    let value = map.next_value::<String>()?;
                    minimum = Some(Deserialize::deserialize(value.into_deserializer())?);
                }
                Ok(ReviewConfig {
                    max_auto_reworks: max_auto_reworks.unwrap_or_default(),
                    rework_effort,
                    minimum_impact: minimum.unwrap_or_default(),
                })
            }
        }

        deserializer.deserialize_map(ReviewVisitor)
    }
}

pub(crate) fn update_auto_review_reworks(base: &Utf8Path, limit: AutoReviewReworks) -> Result<()> {
    let path = config_path(base);
    let (mut root, _) = read_mutable_config_root(&path)?;
    root["review"]["max_auto_reworks"] = serde_json::json!(limit);
    write_config_root(&path, &root)
}

pub(crate) fn update_review_effort(base: &Utf8Path, effort: ReviewReworkEffort) -> Result<()> {
    let path = config_path(base);
    let (mut root, _) = read_mutable_config_root(&path)?;
    root["review"]["rework_effort"] = serde_json::json!(effort);
    write_config_root(&path, &root)
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RefactorMinimum {
    Low,
    Medium,
    #[default]
    High,
    XHigh,
    Disabled,
}

impl RefactorMinimum {
    pub fn cycle(self, delta: isize) -> Self {
        let values = [
            Self::Low,
            Self::Medium,
            Self::High,
            Self::XHigh,
            Self::Disabled,
        ];
        values[(self as isize + delta).rem_euclid(5) as usize]
    }
    pub fn threshold(self) -> &'static str {
        match self {
            Self::Low => "1+",
            Self::Medium => "4+",
            Self::High => "7+",
            Self::XHigh => "9+",
            Self::Disabled => "Disabled",
        }
    }
    pub fn allows(self, tier: crate::artifacts::Difficulty) -> bool {
        use crate::artifacts::Difficulty::*;
        match self {
            Self::Low => true,
            Self::Medium => tier != Low,
            Self::High => matches!(tier, High | XHigh),
            Self::XHigh => tier == XHigh,
            Self::Disabled => false,
        }
    }
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RefactorConfig {
    pub minimum_difficulty: RefactorMinimum,
}

pub(crate) fn default_replan_minimum() -> RefactorMinimum {
    RefactorMinimum::Disabled
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplanConfig {
    #[serde(default = "default_replan_minimum")]
    pub minimum_difficulty: RefactorMinimum,
}

impl Default for ReplanConfig {
    fn default() -> Self {
        Self {
            minimum_difficulty: default_replan_minimum(),
        }
    }
}

pub(crate) fn default_subtasks_minimum() -> RefactorMinimum {
    RefactorMinimum::Disabled
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubtasksConfig {
    #[serde(default = "default_subtasks_minimum")]
    pub minimum_difficulty: RefactorMinimum,
}

impl Default for SubtasksConfig {
    fn default() -> Self {
        Self {
            minimum_difficulty: default_subtasks_minimum(),
        }
    }
}

pub(crate) fn default_classification_enabled() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClassificationConfig {
    #[serde(default = "default_classification_enabled")]
    pub enabled: bool,
}

impl Default for ClassificationConfig {
    fn default() -> Self {
        Self {
            enabled: default_classification_enabled(),
        }
    }
}

pub(crate) fn update_classification_enabled(base: &Utf8Path, enabled: bool) -> Result<()> {
    let path = config_path(base);
    let (mut root, _) = read_mutable_config_root(&path)?;
    required_config_object(&mut root, "classification")?
        .insert("enabled".into(), serde_json::json!(enabled));
    write_config_root(&path, &root)
}

pub(crate) fn default_labeling_enabled() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabelingConfig {
    #[serde(default = "default_labeling_enabled")]
    pub enabled: bool,
}

impl Default for LabelingConfig {
    fn default() -> Self {
        Self {
            enabled: default_labeling_enabled(),
        }
    }
}

pub(crate) fn update_labeling_enabled(base: &Utf8Path, enabled: bool) -> Result<()> {
    let path = config_path(base);
    let (mut root, _) = read_mutable_config_root(&path)?;
    required_config_object(&mut root, "labeling")?
        .insert("enabled".into(), serde_json::json!(enabled));
    write_config_root(&path, &root)
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelQuestionMode {
    #[default]
    WaitForUser,
    Recommended,
}

impl ModelQuestionMode {
    pub const ALL: [Self; 2] = [Self::WaitForUser, Self::Recommended];

    /// Takes a reference so serde's `skip_serializing_if` can call it.
    pub fn is_wait_for_user(&self) -> bool {
        *self == Self::WaitForUser
    }

    pub fn auto_answers_recommended(self) -> bool {
        self == Self::Recommended
    }

    pub fn display_label(self) -> &'static str {
        match self {
            Self::WaitForUser => "Wait for user",
            Self::Recommended => "Use recommended",
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionsConfig {
    #[serde(default)]
    pub auto_answer: ModelQuestionMode,
}

pub(crate) fn update_question_auto_answer(base: &Utf8Path, mode: ModelQuestionMode) -> Result<()> {
    let path = config_path(base);
    let (mut root, _) = read_mutable_config_root(&path)?;
    required_config_object(&mut root, "questions")?
        .insert("auto_answer".into(), serde_json::json!(mode));
    write_config_root(&path, &root)
}

pub(crate) fn update_replan_minimum(base: &Utf8Path, minimum: RefactorMinimum) -> Result<()> {
    update_minimum_difficulty(base, "replan", minimum)
}

pub(crate) fn update_refactor_minimum(base: &Utf8Path, minimum: RefactorMinimum) -> Result<()> {
    update_minimum_difficulty(base, "refactor", minimum)
}

pub(crate) fn update_subtasks_minimum(base: &Utf8Path, minimum: RefactorMinimum) -> Result<()> {
    update_minimum_difficulty(base, "subtasks", minimum)
}

fn update_minimum_difficulty(
    base: &Utf8Path,
    section: &str,
    minimum: RefactorMinimum,
) -> Result<()> {
    let path = config_path(base);
    let (mut root, _) = read_mutable_config_root(&path)?;
    required_config_object(&mut root, section)?
        .insert("minimum_difficulty".into(), serde_json::json!(minimum));
    write_config_root(&path, &root)
}
pub(crate) fn update_review_minimum(
    base: &Utf8Path,
    minimum: crate::workflows::types::ReviewMinimum,
) -> Result<()> {
    let path = config_path(base);
    let (mut root, _) = read_mutable_config_root(&path)?;
    root["review"]["minimum_impact"] = serde_json::json!(minimum);
    write_config_root(&path, &root)
}

pub(crate) const DIFFICULTY_ROLES: [(HarnessRole, [HarnessRole; 4]); 2] = {
    use HarnessRole::*;
    [
        (
            WorkflowImplement,
            [ImplementXHigh, ImplementHigh, ImplementMedium, ImplementLow],
        ),
        (
            WorkflowReview,
            [ReviewXHigh, ReviewHigh, ReviewMedium, ReviewLow],
        ),
    ]
};

pub(crate) fn role_difficulty(role: HarnessRole) -> Option<crate::artifacts::Difficulty> {
    DIFFICULTY_ROLES.into_iter().find_map(|(_, family)| {
        family
            .into_iter()
            .zip(crate::artifacts::Difficulty::DESCENDING)
            .find_map(|(candidate, d)| (candidate == role).then_some(d))
    })
}

fn unused_profile_name(profiles: &BTreeMap<String, HarnessProfile>, role: HarnessRole) -> String {
    let mut name = role_id(role).to_owned();
    let mut suffix = 1;
    while profiles.contains_key(&name) {
        name = format!("{}_{suffix}", role_id(role));
        suffix += 1;
    }
    name
}

const COPIED_ROLES: [HarnessRole; 4] = [
    HarnessRole::Classification,
    HarnessRole::Explain,
    HarnessRole::UiPreview,
    HarnessRole::Labeling,
];

pub(crate) fn persist_expanded_roles(
    root: &mut serde_json::Value,
    config: &ForgraConfig,
) -> Result<()> {
    for role in COPIED_ROLES {
        let Some(name) = config.roles.get(&role) else {
            continue;
        };
        let Some(profile) = config.harness_profiles.get(name) else {
            continue;
        };
        if role.read_only_role() || root["roles"][role_id(role)].as_str() != Some(name.as_str()) {
            write_role_profile_to_root(root, role, name, profile)?;
        }
    }
    for (legacy, family) in DIFFICULTY_ROLES {
        required_config_object(root, "roles")?.remove(role_id(legacy));
        for role in family {
            if let Some(name) = config.roles.get(&role)
                && root["roles"][role_id(role)].as_str() != Some(name)
            {
                write_role_profile_to_root(root, role, name, &config.harness_profiles[name])?;
            }
        }
    }
    Ok(())
}

pub fn update_role_profile(
    base: &Utf8Path,
    role: HarnessRole,
    update: impl FnOnce(&mut HarnessProfile),
) -> Result<HarnessProfile> {
    update_role_profile_with_split(base, role, update, |_, _| Ok(()))
}

pub(crate) fn update_role_profile_with_split(
    base: &Utf8Path,
    role: HarnessRole,
    update: impl FnOnce(&mut HarnessProfile),
    before_split: impl FnOnce(&str, &HarnessProfile) -> Result<()>,
) -> Result<HarnessProfile> {
    if role == HarnessRole::Fast {
        return Err(anyhow!("cannot configure the retired fast role"));
    }
    let path = config_path(base);
    let (mut root, mut config) = read_mutable_config_root(&path)?;
    config.model_preset = crate::runtime_config::project_model_preset(base)?;
    persist_expanded_roles(&mut root, &config)?;
    let role = role.manual_profile();
    let profile_name = profile_name_for_role_or_default(&config, role);
    let mut profile = profile_for_role_or_default(&config, role);
    let previous = profile.clone();
    update(&mut profile);
    if role.read_only_role() {
        clear_read_only_permissions(&mut profile);
    }
    // Validate the retired "default" sentinel for every provider before any
    // atomic write. The OpenCode effort sentinel is the intentional exception:
    // it maps to None (Automatic) rather than being stored.
    if profile
        .model
        .as_deref()
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("default"))
    {
        bail!("model must not be the retired 'default' sentinel; use Automatic instead");
    }
    if profile.harness.real_kind() == HarnessKind::OpenCode
        && profile
            .effort
            .as_deref()
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("default"))
    {
        profile.effort = None;
    } else if profile
        .effort
        .as_deref()
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("default"))
    {
        bail!("effort must not be the retired 'default' sentinel; use Automatic instead");
    }
    let profile_name = if config
        .roles
        .iter()
        .any(|(other, name)| *other != role && name == &profile_name)
    {
        let name = unused_profile_name(&config.harness_profiles, role);
        before_split(&name, &profile)?;
        name
    } else {
        profile_name
    };
    if profile.harness.real_kind() == HarnessKind::OpenCode
        || previous.harness.real_kind() == HarnessKind::OpenCode
    {
        let source = if profile.harness.real_kind() == HarnessKind::OpenCode {
            &profile
        } else {
            &previous
        };
        let selection = config.opencode_selection(role, source);
        required_config_object(&mut root, "remembered_opencode")?
            .insert(role_id(role).into(), serde_json::to_value(selection)?);
    }
    normalize_harness_profile_fields(&mut profile);
    write_role_profile_to_root(&mut root, role, &profile_name, &profile)?;
    write_config_root(&path, &root)?;
    Ok(profile)
}

pub fn update_onboarding_forgra_config(
    base: &Utf8Path,
    enabled_harnesses: &[HarnessKind],
    primary_harness: HarnessKind,
    approval_policy: ApprovalPolicy,
    queue_tests: &[Vec<String>],
    project_environment_setup: Option<&ProjectEnvironmentSetup>,
) -> Result<()> {
    apply_onboarding_config(
        base,
        enabled_harnesses,
        primary_harness,
        ModelPreset::default(),
        approval_policy,
        Some(queue_tests),
        project_environment_setup,
        None,
    )
    .map(|_| ())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OpenCodeSelection {
    pub model: String,
    pub effort: Option<String>,
}

impl OpenCodeSelection {
    pub fn defaults(role: HarnessRole, preset: ModelPreset) -> Self {
        match preset_selection(HarnessKind::OpenCode, preset, Some(role)) {
            Some((model, effort)) => Self {
                model: model.to_owned(),
                effort: Some(effort.to_owned()),
            },
            // Retired or unmanaged roles stay outside the managed matrix.
            None => Self {
                model: DEFAULT_OPENCODE_MODEL.to_owned(),
                effort: None,
            },
        }
    }

    pub fn apply(self, profile: &mut HarnessProfile) {
        profile.model = Some(self.model);
        profile.effort = self.effort;
    }
}

impl ForgraConfig {
    pub(crate) fn opencode_selection(
        &self,
        role: HarnessRole,
        profile: &HarnessProfile,
    ) -> OpenCodeSelection {
        let role = role.manual_profile();
        if profile.harness.real_kind() == HarnessKind::OpenCode {
            if profile.model.is_none() {
                if profile.effort.is_none() {
                    return OpenCodeSelection::defaults(role, self.model_preset);
                }
                // An effort-only selection keeps the preset model and the
                // explicit effort (an empty effort requests the provider default).
                let model = preset_selection(HarnessKind::OpenCode, self.model_preset, Some(role))
                    .map_or(DEFAULT_OPENCODE_MODEL, |(model, _)| model)
                    .to_owned();
                return OpenCodeSelection {
                    model,
                    effort: normalized_optional_value(profile.effort.as_deref()),
                };
            }
            if let Some(model) = normalized_optional_value(profile.model.as_deref()) {
                return OpenCodeSelection {
                    model,
                    effort: normalized_optional_value(profile.effort.as_deref()),
                };
            }
            // An explicit ACP Automatic selection clears the inherited model.
            OpenCodeSelection {
                model: String::new(),
                effort: normalized_optional_value(profile.effort.as_deref()),
            }
        } else {
            self.remembered_opencode
                .get(&role)
                .cloned()
                .unwrap_or_else(|| OpenCodeSelection::defaults(role, self.model_preset))
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ModelPreset {
    Quality,
    #[default]
    Balance,
    Cheap,
}

impl ModelPreset {
    pub(crate) const ALL: [Self; 3] = [Self::Quality, Self::Balance, Self::Cheap];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Quality => "Quality",
            Self::Balance => "Balance",
            Self::Cheap => "Cheap",
        }
    }

    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::Quality => {
                "Prioritize correctness with more reasoning for difficult work. Uses more quota."
            }
            Self::Balance => {
                "Save time and quota. Keep top models for planning, conflicts and 9–10 work."
            }
            Self::Cheap => "Minimize routine quota use. Scale capability up from 7+ difficulty.",
        }
    }

    pub(crate) fn next(self) -> Self {
        let index = Self::ALL.iter().position(|v| *v == self).unwrap_or(1);
        Self::ALL[(index + 1) % Self::ALL.len()]
    }

    pub(crate) fn previous(self) -> Self {
        let index = Self::ALL.iter().position(|v| *v == self).unwrap_or(1);
        Self::ALL[(index + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

fn normalized_preset_role(role: HarnessRole) -> Option<HarnessRole> {
    use HarnessRole::*;
    match role.manual_profile() {
        Fast => None,
        Explain => Some(WorkflowAsk),
        UiPreview => Some(ImplementMedium),
        role => Some(role),
    }
}

fn preset_category(role: HarnessRole) -> usize {
    use HarnessRole::*;
    match role {
        Git | ImplementLow | ReviewLow | Labeling => 0,
        WorkflowAsk | ImplementMedium | ReviewMedium | UiPreview => 1,
        ImplementHigh | ReviewHigh => 2,
        ConflictResolution | WorkflowPlan | Classification | Replan | Refactor | ImplementXHigh
        | ReviewXHigh => 3,
        Explain | WorkflowImplement | WorkflowReview | Fast => unreachable!("normalized role"),
    }
}

pub(crate) fn copilot_selection(
    catalog: &HarnessCatalog,
    preset: ModelPreset,
    role: HarnessRole,
) -> Option<(&'static str, &'static str)> {
    use crate::harness_catalog::{CODEX_FALLBACK_MODEL, CODEX_LUNA_FALLBACK_MODEL};
    let category = preset_category(normalized_preset_role(role)?);
    let (efficient, effort) = match preset {
        ModelPreset::Quality => (false, ["medium", "medium", "high", "high"][category]),
        ModelPreset::Balance => (category == 0, ["low", "low", "medium", "high"][category]),
        ModelPreset::Cheap => (category < 3, ["low", "low", "high", "low"][category]),
    };
    let models = catalog.models_for_harness(HarnessKind::Copilot);
    for (flagship, small) in [
        (CODEX_FALLBACK_MODEL, CODEX_LUNA_FALLBACK_MODEL),
        ("gpt-5.4", "gpt-5.4-mini"),
    ] {
        if [flagship, small]
            .iter()
            .all(|id| models.iter().any(|m| m.value == *id))
        {
            let selected = if efficient { small } else { flagship };
            if models
                .iter()
                .any(|m| m.value == selected && m.efforts.iter().any(|e| e == effort))
            {
                return Some((selected, effort));
            }
        }
    }
    None
}

/// Shared preset lookup for all managed role and standalone chat defaults.
/// Retired or absent roles remain outside the matrix.
pub(crate) fn preset_selection(
    harness: HarnessKind,
    preset: ModelPreset,
    role: Option<HarnessRole>,
) -> Option<(&'static str, &'static str)> {
    use crate::harness_catalog::{
        ANTIGRAVITY_DEFAULT_MODEL as NEON, CODEX_FALLBACK_MODEL as ASTRA,
        CODEX_LUNA_FALLBACK_MODEL as LUNA,
    };
    use ModelPreset::*;
    const HYDROGEN: &str = "Gemini Hydrogen";
    const HELIUM: &str = "Gemini Helium";

    let role = normalized_preset_role(role?)?;
    if harness.real_kind() == HarnessKind::Muse {
        return Some((MUSE_DEFAULT_MODEL, MUSE_DEFAULT_EFFORT));
    }
    let category = preset_category(role);
    let choices = match (harness.real_kind(), preset) {
        (HarnessKind::Claude | HarnessKind::Copilot, _) => return None,
        (HarnessKind::Codex, Quality) => [
            (ASTRA, "medium"),
            (ASTRA, "medium"),
            (ASTRA, "high"),
            (ASTRA, "high"),
        ],
        (HarnessKind::Codex, Balance) => [
            (ASTRA, "low"),
            (ASTRA, "low"),
            (ASTRA, "medium"),
            (ASTRA, "high"),
        ],
        (HarnessKind::Codex, Cheap) => [
            (LUNA, "high"),
            (LUNA, "high"),
            (ASTRA, "low"),
            (ASTRA, "low"),
        ],
        (HarnessKind::Antigravity, Quality) => [
            (HELIUM, "High"),
            (HYDROGEN, "High"),
            (NEON, "XHigh"),
            (NEON, "XHigh"),
        ],
        (HarnessKind::Antigravity, Balance) => [
            (HELIUM, "Medium"),
            (HELIUM, "High"),
            (HYDROGEN, "High"),
            (NEON, "XHigh"),
        ],
        (HarnessKind::Antigravity, Cheap) => [
            (HELIUM, "Low"),
            (HELIUM, "Medium"),
            (HELIUM, "High"),
            (HYDROGEN, "High"),
        ],
        (HarnessKind::OpenCode, Quality) => [
            (DEFAULT_OPENCODE_MODEL, "max"),
            (DEFAULT_OPENCODE_MODEL, "max"),
            (DEFAULT_OPENCODE_MODEL, "max"),
            (DEFAULT_OPENCODE_MODEL, "max"),
        ],
        (HarnessKind::OpenCode, Balance) => [
            (DEFAULT_OPENCODE_MODEL, "high"),
            (DEFAULT_OPENCODE_MODEL, "high"),
            (DEFAULT_OPENCODE_MODEL, "high"),
            (DEFAULT_OPENCODE_MODEL, "max"),
        ],
        (HarnessKind::OpenCode, Cheap) => [
            (DEFAULT_OPENCODE_MODEL, "low"),
            (DEFAULT_OPENCODE_MODEL, "low"),
            (DEFAULT_OPENCODE_MODEL, "high"),
            (DEFAULT_OPENCODE_MODEL, "high"),
        ],
        _ => unreachable!("primary harness must be real"),
    };
    Some(choices[category])
}

/// Role-scaled Claude tiers backed by the advertised catalog. Quality uses
/// Sonnet for routine tiers and Opus for high/planning tiers; Balance uses
/// Sonnet except planning-tier roles, which match Quality with Opus; Cheap
/// uses Haiku for routine tiers and Sonnet from the high tier upward. A
/// missing required advertised model falls back cleanly to Automatic (None).
pub(crate) fn claude_preset_selection(
    catalog: &HarnessCatalog,
    preset: ModelPreset,
    role: HarnessRole,
) -> Option<(String, Option<String>)> {
    use ModelPreset::*;
    let category = preset_category(normalized_preset_role(role)?);
    let family = match preset {
        Quality => {
            if category >= 2 {
                "opus"
            } else {
                "sonnet"
            }
        }
        Balance => {
            if category >= 3 {
                "opus"
            } else {
                "sonnet"
            }
        }
        Cheap => {
            if category >= 2 {
                "sonnet"
            } else {
                "haiku"
            }
        }
    };
    let models = catalog.models_for_harness(HarnessKind::Claude);
    let model = models
        .iter()
        .filter(|model| model.value.to_ascii_lowercase().contains(family))
        .max_by_key(|model| (model.is_default, model.value.clone()))?;
    let preferred = ["low", "medium", "high", "high"][category];
    let effort_less = model.efforts.is_empty()
        && (family == "haiku"
            || catalog
                .harness(HarnessKind::Claude)
                .discovered_effort_models
                .contains(&model.value));
    let effort = if effort_less {
        None
    } else if model.efforts.is_empty() {
        Some(preferred.to_owned())
    } else if model
        .efforts
        .iter()
        .any(|known| known.eq_ignore_ascii_case(preferred))
    {
        Some(
            model
                .efforts
                .iter()
                .find(|known| known.eq_ignore_ascii_case(preferred))
                .expect("preferred effort is offered")
                .clone(),
        )
    } else {
        Some(
            model
                .default_effort
                .clone()
                .or_else(|| model.efforts.first().cloned())
                .unwrap_or_else(|| preferred.to_owned()),
        )
    };
    Some((model.value.clone(), effort))
}

/// One catalog-backed preset lookup used by Settings, Onboarding, workflows,
/// and Composer. Copilot and Claude resolve against the advertised catalog;
/// other providers use the static preset matrix.
pub(crate) fn preset_selection_with_catalog(
    harness: HarnessKind,
    catalog: Option<&HarnessCatalog>,
    preset: ModelPreset,
    role: Option<HarnessRole>,
) -> Option<(String, Option<String>)> {
    let role = role?;
    match harness.real_kind() {
        HarnessKind::Copilot => catalog
            .and_then(|catalog| copilot_selection(catalog, preset, role))
            .map(|(model, effort)| (model.to_owned(), Some(effort.to_owned()))),
        HarnessKind::Claude => {
            catalog.and_then(|catalog| claude_preset_selection(catalog, preset, role))
        }
        _ => preset_selection(harness, preset, Some(role))
            .map(|(model, effort)| (model.to_owned(), Some(effort.to_owned()))),
    }
}

pub(crate) fn onboarding_selection(
    harness: HarnessKind,
    preset: ModelPreset,
    role: HarnessRole,
) -> Option<(&'static str, &'static str)> {
    preset_selection(harness, preset, Some(role))
}

fn allocated_onboarding_profile_name(
    profiles: &BTreeMap<String, HarnessProfile>,
    assigned: &BTreeSet<String>,
    role: HarnessRole,
) -> String {
    let mut name = role_id(role).to_owned();
    let mut suffix = 1;
    while profiles.contains_key(&name) || assigned.contains(&name) {
        name = format!("{}_{suffix}", role_id(role));
        suffix += 1;
    }
    name
}

pub(crate) fn has_queue_tests(base: &Utf8Path) -> Result<bool> {
    let (root, _) = read_mutable_config_root(&config_path(base))?;
    Ok(root.pointer("/queue/tests").is_some())
}

pub(crate) fn save_project_tests(
    base: &Utf8Path,
    commands: &[Vec<String>],
    setup: Option<&ProjectEnvironmentSetup>,
    finish: impl FnOnce() -> Result<()>,
) -> Result<ForgraConfig> {
    let path = config_path(base);
    let (previous, _) = read_mutable_config_root(&path)?;
    let mut root = previous.clone();
    validate_queue_test_commands(commands)?;
    write_queue_tests_to_root(&mut root, commands)?;
    write_project_environment_setup_to_root(&mut root, setup)?;
    write_config_root(&path, &root)?;
    let result = crate::runtime_config::load_validated_forgra_config(base).and_then(|config| {
        finish()?;
        Ok(config)
    });
    if let Err(error) = &result {
        // Never overwrite a newer edit while undoing a failed onboarding save.
        let rollback = read_mutable_config_root(&path).and_then(|(current, _)| {
            if current != root {
                bail!("config changed during onboarding");
            }
            write_config_root(&path, &previous)
        });
        if let Err(rollback) = rollback {
            bail!("{error:#}. Restoring previous project tests failed: {rollback:#}");
        }
    }
    result
}

pub(crate) fn onboarding_roles() -> impl Iterator<Item = HarnessRoleInfo> {
    HARNESS_ROLE_INFOS.into_iter()
}

pub(crate) struct OnboardingThresholds {
    pub review: crate::workflows::types::ReviewMinimum,
    pub effort: ReviewReworkEffort,
    pub subtasks: RefactorMinimum,
    pub refactor: RefactorMinimum,
}

pub(crate) struct OnboardingWrite {
    pub previous_review: Option<serde_json::Value>,
    pub bytes: Vec<u8>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_onboarding_config(
    base: &Utf8Path,
    enabled_harnesses: &[HarnessKind],
    primary_harness: HarnessKind,
    preset: ModelPreset,
    approval_policy: ApprovalPolicy,
    queue_tests: Option<&[Vec<String>]>,
    project_environment_setup: Option<&ProjectEnvironmentSetup>,
    thresholds: Option<OnboardingThresholds>,
) -> Result<OnboardingWrite> {
    if !HarnessKind::REAL_HARNESSES.contains(&primary_harness) {
        bail!(
            "primary onboarding harness must be real, got {}",
            primary_harness.display_name()
        );
    }
    for harness in enabled_harnesses {
        if !HarnessKind::REAL_HARNESSES.contains(harness) {
            bail!(
                "enabled onboarding harness must be real, got {}",
                harness.display_name()
            );
        }
    }
    let path = config_path(base);
    let (mut root, config) = read_mutable_config_root(&path)?;
    write_enabled_harnesses_to_root(&mut root, enabled_harnesses)?;
    if let Some(commands) = queue_tests {
        validate_queue_test_commands(commands)?;
        write_queue_tests_to_root(&mut root, commands)?;
    }
    let previous_review = root.get("review").cloned();
    if let Some(settings) = thresholds {
        root["review"]["minimum_impact"] = serde_json::json!(settings.review);
        root["review"]["rework_effort"] = serde_json::json!(settings.effort);
        for (step, minimum) in [
            ("subtasks", settings.subtasks),
            ("refactor", settings.refactor),
        ] {
            required_config_object(&mut root, step)?
                .insert("minimum_difficulty".into(), serde_json::json!(minimum));
        }
    }
    write_project_environment_setup_to_root(&mut root, project_environment_setup)?;
    persist_expanded_roles(&mut root, &config)?;
    let mut assigned_profile_names = BTreeSet::new();
    let mut plan_profile = None;
    let catalog = matches!(
        primary_harness.real_kind(),
        HarnessKind::Copilot | HarnessKind::Claude
    )
    .then(|| crate::harness_catalog::load_tui_model_catalog(base).0);
    let mut role_writes = Vec::with_capacity(HARNESS_ROLE_INFOS.len());
    for info in onboarding_roles() {
        let source_profile_name = profile_name_for_role_or_default(&config, info.role);
        let profile_name = if assigned_profile_names.contains(&source_profile_name) {
            allocated_onboarding_profile_name(
                &config.harness_profiles,
                &assigned_profile_names,
                info.role,
            )
        } else {
            source_profile_name.clone()
        };
        let mut profile = profile_for_role_or_default(&config, info.role);
        let pair = preset_selection_with_catalog(
            primary_harness,
            catalog.as_ref(),
            preset,
            Some(info.role),
        );
        profile.harness = primary_harness;
        profile.model = pair.as_ref().map(|(m, _)| m.clone());
        profile.effort = pair.as_ref().and_then(|(_, e)| e.clone());
        profile.approval_policy = Some(approval_policy);
        normalize_harness_profile_fields(&mut profile);
        if info.role == HarnessRole::Explain {
            profile.codex_service_tier = None;
        } else if info.role == HarnessRole::WorkflowPlan {
            plan_profile = Some(profile.clone());
        } else if info.role == HarnessRole::Classification {
            profile = plan_profile.take().expect("Plan precedes Classification");
            clear_read_only_permissions(&mut profile);
        } else if info.role == HarnessRole::Labeling {
            clear_read_only_permissions(&mut profile);
        }
        assigned_profile_names.insert(profile_name.clone());
        role_writes.push((info.role, profile_name, profile));
    }
    for info in onboarding_roles() {
        remove_config_object_field(&mut root, "remembered_opencode", role_id(info.role))?;
    }
    for (role, profile_name, profile) in role_writes {
        write_role_profile_to_root(&mut root, role, &profile_name, &profile)?;
    }
    // Keep the exact rollback guard even if another writer edits the file immediately.
    let bytes = serde_json::to_vec_pretty(&root)?;
    crate::artifacts::write_atomic_bytes(path.as_std_path(), &bytes)
        .with_context(|| format!("writing JSON file {path}"))?;
    Ok(OnboardingWrite {
        previous_review,
        bytes,
    })
}

pub(crate) fn restore_onboarding_review(
    base: &Utf8Path,
    applied: (crate::workflows::types::ReviewMinimum, ReviewReworkEffort),
    previous: Option<serde_json::Value>,
) -> Result<()> {
    let path = config_path(base);
    let (mut root, _) = read_mutable_config_root(&path)?;
    let Some(review) = root
        .get_mut("review")
        .and_then(serde_json::Value::as_object_mut)
    else {
        return Ok(());
    };
    // Only undo fields still carrying onboarding's values.
    for (key, value) in [
        ("minimum_impact", serde_json::json!(applied.0)),
        ("rework_effort", serde_json::json!(applied.1)),
    ] {
        if review.get(key) == Some(&value) {
            if let Some(old) = previous.as_ref().and_then(|v| v.get(key)) {
                review.insert(key.into(), old.clone());
            } else {
                review.remove(key);
            }
        }
    }
    if review.is_empty() && previous.is_none() {
        root.as_object_mut().unwrap().remove("review");
    }
    write_config_root(&path, &root)
}

fn write_project_environment_setup_to_root(
    root: &mut serde_json::Value,
    setup: Option<&ProjectEnvironmentSetup>,
) -> Result<()> {
    match setup {
        Some(setup) => {
            let project_environment = writable_config_object(root, "project_environment")?;
            project_environment.insert("setup".to_owned(), serde_json::to_value(setup)?);
        }
        None => {
            remove_config_object_field(root, "project_environment", "setup")?;
        }
    }
    Ok(())
}

pub(crate) fn enable_harness(base: &Utf8Path, harness: HarnessKind) -> Result<Vec<HarnessKind>> {
    let harness = harness.real_kind();
    let path = config_path(base);
    let (mut root, config) = read_mutable_config_root(&path)?;
    let mut enabled = config.harnesses.enabled;
    if !enabled.is_empty() && !enabled.contains(&harness) {
        enabled.push(harness);
        write_enabled_harnesses_to_root(&mut root, &enabled)?;
        write_config_root(&path, &root)?;
    }
    Ok(enabled)
}

fn write_enabled_harnesses_to_root(
    root: &mut serde_json::Value,
    enabled_harnesses: &[HarnessKind],
) -> Result<()> {
    let harnesses = writable_config_object(root, "harnesses")?;
    harnesses.insert(
        "enabled".to_owned(),
        serde_json::Value::Array(
            enabled_harnesses
                .iter()
                .map(|harness| serde_json::Value::String(harness.harness_id().to_owned()))
                .collect(),
        ),
    );
    Ok(())
}

fn write_queue_tests_to_root(
    root: &mut serde_json::Value,
    queue_tests: &[Vec<String>],
) -> Result<()> {
    let queue = writable_config_object(root, "queue")?;
    queue.insert("tests".to_owned(), serde_json::json!(queue_tests));
    Ok(())
}

fn write_config_root(path: &Utf8Path, root: &serde_json::Value) -> Result<()> {
    write_json(path, root)
}

fn read_mutable_config_root(path: &Utf8Path) -> Result<(serde_json::Value, ForgraConfig)> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok((serde_json::json!({}), parse_forgra_config("{}")?));
        }
        Err(error) => return Err(error).with_context(|| format!("reading {path}")),
    };
    let config = parse_forgra_config(&text)
        .with_context(|| format!("reading existing Forgra config at {path}"))?;
    let root: serde_json::Value = serde_json::from_str(&text)
        .with_context(|| format!("reading existing Forgra config at {path}"))?;
    if !root.is_object() {
        bail!("Forgra config root must be a JSON object at {path}");
    }
    Ok((root, config))
}

fn write_role_profile_to_root(
    root: &mut serde_json::Value,
    role: HarnessRole,
    profile_name: &str,
    profile: &HarnessProfile,
) -> Result<()> {
    let roles = required_config_object(root, "roles")?;
    roles.insert(
        role_id(role).to_owned(),
        serde_json::Value::String(profile_name.to_owned()),
    );

    let profiles = required_config_object(root, "harness_profiles")?;
    let profile_value = profiles
        .entry(profile_name.to_owned())
        .or_insert_with(|| serde_json::json!({}));
    let profile_object = normalized_config_object(profile_value);
    profile_object.insert(
        "harness".to_owned(),
        serde_json::Value::String(profile.harness.harness_id().to_owned()),
    );
    set_optional_profile_field(
        profile_object,
        "opencode_agent",
        profile
            .opencode_agent
            .as_deref()
            .filter(|_| profile.harness.real_kind() == HarnessKind::OpenCode),
    );
    set_optional_profile_field(profile_object, "model", profile.model.as_deref());
    set_optional_profile_field(profile_object, "effort", profile.effort.as_deref());
    let codex_service_tier = (profile.harness.real_kind() == HarnessKind::Codex)
        .then(|| {
            profile
                .codex_service_tier
                .map(serde_json::to_value)
                .transpose()
        })
        .transpose()?
        .flatten();
    set_optional_json_field(profile_object, "codex_service_tier", codex_service_tier);
    let codex_sandbox = (profile.harness.real_kind() == HarnessKind::Codex)
        .then(|| profile.codex_sandbox.map(serde_json::to_value).transpose())
        .transpose()?
        .flatten();
    set_optional_json_field(profile_object, "codex_sandbox", codex_sandbox);
    let approval_policy = profile.approval_policy.map(|approval_policy| {
        serde_json::Value::String(approval_policy.config_value().to_owned())
    });
    set_optional_json_field(profile_object, "approval_policy", approval_policy);
    Ok(())
}

fn writable_config_object<'a>(
    root: &'a mut serde_json::Value,
    key: &str,
) -> Result<&'a mut serde_json::Map<String, serde_json::Value>> {
    let root = root
        .as_object_mut()
        .ok_or_else(|| anyhow!("Forgra config root must be a JSON object"))?;
    let value = root
        .entry(key.to_owned())
        .or_insert_with(|| serde_json::json!({}));
    Ok(normalized_config_object(value))
}

fn required_config_object<'a>(
    root: &'a mut serde_json::Value,
    key: &str,
) -> Result<&'a mut serde_json::Map<String, serde_json::Value>> {
    let root = root
        .as_object_mut()
        .ok_or_else(|| anyhow!("Forgra config root must be a JSON object"))?;
    root.entry(key.to_owned())
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .ok_or_else(|| anyhow!("Forgra config {key} must be a JSON object"))
}

fn normalized_config_object(
    value: &mut serde_json::Value,
) -> &mut serde_json::Map<String, serde_json::Value> {
    if !value.is_object() {
        *value = serde_json::json!({});
    }
    value
        .as_object_mut()
        .expect("config value was normalized to an object")
}

fn remove_config_object_field(root: &mut serde_json::Value, key: &str, field: &str) -> Result<()> {
    let root = root
        .as_object_mut()
        .ok_or_else(|| anyhow!("Forgra config root must be a JSON object"))?;
    let remove_object = match root.get_mut(key) {
        Some(value) => match value.as_object_mut() {
            Some(object) => {
                object.remove(field);
                object.is_empty()
            }
            None => true,
        },
        None => false,
    };
    if remove_object {
        root.remove(key);
    }
    Ok(())
}

fn set_optional_profile_field(
    object: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: Option<&str>,
) {
    if let Some(value) = normalized_optional_value(value) {
        object.insert(key.to_owned(), serde_json::Value::String(value));
    } else {
        object.remove(key);
    }
}

fn set_optional_json_field(
    object: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: Option<serde_json::Value>,
) {
    match value {
        Some(value) => {
            object.insert(key.to_owned(), value);
        }
        None => {
            object.remove(key);
        }
    }
}

pub fn profile_for_role(config: &ForgraConfig, role: HarnessRole) -> Option<&HarnessProfile> {
    let profile_name = config.roles.get(&role.manual_profile())?;
    config.harness_profiles.get(profile_name)
}

pub fn profile_name_for_role_or_default(config: &ForgraConfig, role: HarnessRole) -> String {
    let role = role.manual_profile();
    config
        .roles
        .get(&role)
        .cloned()
        .unwrap_or_else(|| unused_profile_name(&config.harness_profiles, role))
}

pub fn profile_for_role_or_default(config: &ForgraConfig, role: HarnessRole) -> HarnessProfile {
    // Parsed configs already hold independent copies of every copied role, so
    // the fallback arms below apply only to direct in-memory
    // `ForgraConfig::default()` builders that never went through parsing.
    let source = match role {
        HarnessRole::Explain if !config.roles.contains_key(&role) => HarnessRole::WorkflowAsk,
        HarnessRole::UiPreview if !config.roles.contains_key(&role) => HarnessRole::ImplementMedium,
        HarnessRole::Classification if !config.roles.contains_key(&role) => {
            HarnessRole::WorkflowPlan
        }
        HarnessRole::Labeling if !config.roles.contains_key(&role) => {
            if config.roles.contains_key(&HarnessRole::Classification) {
                HarnessRole::Classification
            } else {
                HarnessRole::WorkflowPlan
            }
        }
        _ => role,
    };
    let mut profile = profile_for_role(config, source)
        .cloned()
        .unwrap_or_else(|| default_profile_for_role(source));
    if role.read_only_role() {
        clear_read_only_permissions(&mut profile);
    }
    profile
}

fn clear_read_only_permissions(profile: &mut HarnessProfile) {
    profile.approval_policy = None;
    profile.codex_sandbox = None;
    profile.opencode_agent = None;
}

pub fn effective_profile_for_role(
    config: &ForgraConfig,
    catalog: &HarnessCatalog,
    role: HarnessRole,
) -> HarnessProfile {
    let profile = profile_for_role_or_default(config, role);
    effective_profile_from_base_with_preset(catalog, Some(role), profile, config.model_preset)
}

pub fn effective_profile_from_base(
    catalog: &HarnessCatalog,
    role: Option<HarnessRole>,
    profile: HarnessProfile,
) -> HarnessProfile {
    effective_profile_from_base_with_preset(catalog, role, profile, ModelPreset::default())
}

pub(crate) fn effective_profile_from_base_with_preset(
    catalog: &HarnessCatalog,
    role: Option<HarnessRole>,
    mut profile: HarnessProfile,
    preset: ModelPreset,
) -> HarnessProfile {
    if role.is_some_and(HarnessRole::read_only_role) {
        clear_read_only_permissions(&mut profile);
    }
    if profile.harness.real_kind() != HarnessKind::Codex {
        profile.codex_service_tier = None;
    }
    let harness_kind = profile.harness.real_kind();
    let pair = preset_selection_with_catalog(harness_kind, Some(catalog), preset, role);
    let model_absent = profile.model.is_none();
    let effort_absent = profile.effort.is_none();
    let explicit_model = normalized_optional_value(profile.model.as_deref());
    let explicit_effort = normalized_optional_value(profile.effort.as_deref());
    if harness_kind != HarnessKind::Codex {
        // Empty approval overrides explicitly request Automatic or Default.
        // A model-only choice also leaves effort negotiation to the provider.
        let model =
            explicit_model.or_else(|| pair.clone().filter(|_| model_absent).map(|(m, _)| m));
        let effort = explicit_effort.or_else(|| {
            pair.filter(|_| model_absent && effort_absent)
                .and_then(|(_, e)| e)
        });
        profile.codex_sandbox = None;
        if harness_kind == HarnessKind::Antigravity {
            (profile.model, profile.effort) = catalog
                .harness(profile.harness)
                .antigravity_selection(model.as_deref(), effort.as_deref());
        } else {
            profile.codex_sandbox = None;
            profile.model = model;
            profile.effort = effort;
        }
        return profile;
    }
    let preferred_effort = pair
        .clone()
        .and_then(|(_, effort)| effort)
        .unwrap_or_else(|| {
            role.map(|role| default_effort_for_harness_role(profile.harness, role).to_owned())
                .unwrap_or_else(|| DEFAULT_REASONING_EFFORT.to_owned())
        });
    match (explicit_model, explicit_effort) {
        (Some(model), Some(effort)) => {
            profile.model = Some(model);
            profile.effort = Some(effort);
        }
        (Some(model), None) => {
            profile.model = Some(model);
            profile.effort = Some(
                catalog.codex_default_effort_for_model(profile.model.as_deref(), &preferred_effort),
            );
        }
        (None, Some(effort)) => {
            profile.model = pair
                .map(|(model, _)| model.to_owned())
                .or_else(|| catalog.default_model_for_harness(profile.harness, role));
            profile.effort = Some(effort);
        }
        (None, None) => {
            if let Some((model, effort)) = pair {
                profile.model = Some(model.to_owned());
                profile.effort = Some(effort.unwrap_or(preferred_effort.clone()));
            } else {
                profile.model = catalog.default_model_for_harness(profile.harness, role);
                profile.effort =
                    Some(catalog.codex_default_effort_for_model(
                        profile.model.as_deref(),
                        &preferred_effort,
                    ));
            }
        }
    }
    if role.is_some_and(HarnessRole::read_only_role) {
        profile.codex_sandbox = Some(crate::harness_adapters::CodexSandboxMode::ReadOnly);
    }
    if role.is_some_and(|role| role.read_only_role() || role == HarnessRole::Explain)
        && let Some(speed) = profile.codex_service_tier
        && let Some(supported) = catalog.speed_downgrade(profile.model.as_deref(), speed)
    {
        profile.codex_service_tier = Some(supported);
    }
    profile
}

pub fn default_effort_for_role(role: HarnessRole) -> &'static str {
    match role {
        HarnessRole::ConflictResolution => GIT_CONFLICT_REASONING_EFFORT,
        _ => DEFAULT_REASONING_EFFORT,
    }
}

pub fn codex_default_effort_for_role(role: HarnessRole) -> &'static str {
    match role {
        HarnessRole::WorkflowAsk
        | HarnessRole::Explain
        | HarnessRole::WorkflowPlan
        | HarnessRole::Classification
        | HarnessRole::Replan => CODEX_WORKFLOW_DEEP_REASONING_EFFORT,
        HarnessRole::Labeling => "low",
        HarnessRole::WorkflowImplement | HarnessRole::ImplementMedium | HarnessRole::UiPreview => {
            "medium"
        }
        HarnessRole::ConflictResolution => GIT_CONFLICT_REASONING_EFFORT,
        _ => "high",
    }
}

pub fn default_effort_for_harness_role(harness: HarnessKind, role: HarnessRole) -> &'static str {
    if harness.real_kind() == HarnessKind::Codex {
        codex_default_effort_for_role(role)
    } else {
        default_effort_for_role(role)
    }
}

pub fn default_profile_for_role(role: HarnessRole) -> HarnessProfile {
    HarnessProfile {
        opencode_agent: None,
        harness: DEFAULT_ROLE_HARNESS,
        model: None,
        effort: None,
        codex_service_tier: None,
        codex_sandbox: None,
        approval_policy: (role == HarnessRole::WorkflowAsk).then_some(ApprovalPolicy::Auto),
    }
}

pub fn parse_harness_role(value: &str) -> Result<HarnessRole> {
    HARNESS_ROLE_INFOS
        .iter()
        .find_map(|info| (info.id == value).then_some(info.role))
        .ok_or_else(|| anyhow!("unknown harness role '{value}'"))
}

pub fn role_id(role: HarnessRole) -> &'static str {
    match role {
        HarnessRole::Fast => return "fast",
        HarnessRole::WorkflowImplement => return "implement",
        HarnessRole::WorkflowReview => return "review",
        _ => {}
    }
    harness_role_info(role).id
}

fn harness_role_info(role: HarnessRole) -> &'static HarnessRoleInfo {
    HARNESS_ROLE_INFOS
        .iter()
        .find(|info| info.role == role)
        .expect("all harness roles have metadata")
}

pub fn validate_queue_tests(config: &ForgraConfig) -> Result<()> {
    validate_queue_test_commands(&config.queue.tests)
}

fn validate_queue_test_commands(commands: &[Vec<String>]) -> Result<()> {
    for command in commands {
        if command.is_empty() {
            bail!("queue tests cannot contain an empty command");
        }
        if command.iter().any(|part| part.trim().is_empty()) {
            bail!("queue tests cannot contain empty arguments");
        }
    }
    Ok(())
}

pub(crate) fn normalized_optional_value(value: Option<&str>) -> Option<String> {
    let value = value?.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_owned())
    }
}

fn normalize_harness_profile_fields(profile: &mut HarnessProfile) {
    if profile.harness.real_kind() != HarnessKind::Codex {
        profile.codex_sandbox = None;
        profile.codex_service_tier = None;
    }
    if profile.harness.real_kind() != HarnessKind::OpenCode {
        profile.opencode_agent = None;
    }
    // Auto remains Auto for every harness; execution-time resolution
    // decides whether the provider implements it natively or locally.
}

pub fn load_validated_forgra_config(base: &Utf8Path) -> Result<ForgraConfig> {
    let (config, warning) = load_forgra_config(base);
    if let Some(warning) = warning {
        return Err(anyhow!(warning));
    }
    validate_queue_tests(&config).with_context(|| "validating queue tests")?;
    validate_automation_config(&config.automation)
        .with_context(|| "validating automation rules")?;
    Ok(config)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::harness_catalog::{HarnessCatalogEntry, HarnessModel};
    use crate::test_support::temp_utf8_dir;

    use super::*;

    #[test]
    fn claude_presets_are_role_scaled_and_fall_back_to_automatic() {
        use ModelPreset::*;
        let model = |id: &str| crate::harness_catalog::HarnessModel {
            efforts: vec!["low".into(), "medium".into(), "high".into()],
            ..crate::harness_catalog::HarnessModel::plain(id)
        };
        let mut catalog = HarnessCatalog::default();
        catalog
            .harnesses
            .entry(HarnessKind::Claude)
            .or_default()
            .models = vec![model("claude-haiku-4-5"), model("claude-sonnet-4-6")];
        // Quality high tier needs Opus, which is not advertised: Automatic.
        assert_eq!(
            claude_preset_selection(&catalog, Quality, HarnessRole::ImplementHigh),
            None
        );
        assert_eq!(
            claude_preset_selection(&catalog, Quality, HarnessRole::ImplementMedium),
            Some(("claude-sonnet-4-6".into(), Some("medium".into())))
        );
        assert_eq!(
            claude_preset_selection(&catalog, Cheap, HarnessRole::ImplementLow),
            Some(("claude-haiku-4-5".into(), Some("low".into())))
        );
        // An effort-less Haiku omits effort instead of fabricating one.
        {
            let entry = catalog.harnesses.get_mut(&HarnessKind::Claude).unwrap();
            for model in &mut entry.models {
                if model.value == "claude-haiku-4-5" {
                    model.efforts.clear();
                }
            }
            entry
                .discovered_effort_models
                .insert("claude-haiku-4-5".to_owned());
        }
        assert_eq!(
            claude_preset_selection(&catalog, Cheap, HarnessRole::ImplementLow),
            Some(("claude-haiku-4-5".into(), None))
        );
        catalog
            .harnesses
            .entry(HarnessKind::Claude)
            .or_default()
            .models
            .push(model("claude-opus-4-6"));
        assert_eq!(
            claude_preset_selection(&catalog, Quality, HarnessRole::ImplementHigh),
            Some(("claude-opus-4-6".into(), Some("high".into())))
        );
        assert_eq!(
            claude_preset_selection(&catalog, Balance, HarnessRole::WorkflowPlan),
            Some(("claude-opus-4-6".into(), Some("high".into())))
        );
        assert_eq!(
            claude_preset_selection(&catalog, Cheap, HarnessRole::ReviewHigh),
            Some(("claude-sonnet-4-6".into(), Some("high".into())))
        );
        // Unified catalog-backed entry point resolves Claude and Copilot.
        assert_eq!(
            preset_selection_with_catalog(
                HarnessKind::Claude,
                Some(&catalog),
                Quality,
                Some(HarnessRole::ImplementMedium)
            ),
            Some(("claude-sonnet-4-6".to_owned(), Some("medium".to_owned())))
        );
    }

    #[test]
    fn muse_presets_resolve_ember_max_and_keep_explicit_selections() {
        let catalog = HarnessCatalog::with_static_fallbacks();
        let muse_profile = |model: Option<&str>, effort: Option<&str>| HarnessProfile {
            opencode_agent: None,
            harness: HarnessKind::Muse,
            model: model.map(str::to_owned),
            effort: effort.map(str::to_owned),
            codex_service_tier: None,
            codex_sandbox: None,
            approval_policy: None,
        };
        for preset in [
            ModelPreset::Cheap,
            ModelPreset::Balance,
            ModelPreset::Quality,
        ] {
            assert!(preset_selection(HarnessKind::Muse, preset, None).is_none());
            assert!(preset_selection(HarnessKind::Muse, preset, Some(HarnessRole::Fast)).is_none());
            for info in onboarding_roles() {
                assert_eq!(
                    onboarding_selection(HarnessKind::Muse, preset, info.role),
                    Some(("muse-ember-1.1", "max"))
                );
                let mut profile = profile_for_role_or_default(&ForgraConfig::default(), info.role);
                profile.apply_step_model_settings(Some(HarnessKind::Muse), &None, &None);
                let effective = effective_profile_from_base_with_preset(
                    &catalog,
                    Some(info.role),
                    profile,
                    preset,
                );
                assert_eq!(effective.model.as_deref(), Some("muse-ember-1.1"));
                assert_eq!(effective.effort.as_deref(), Some("max"));

                let effort_only = effective_profile_from_base_with_preset(
                    &catalog,
                    Some(info.role),
                    muse_profile(None, Some("high")),
                    preset,
                );
                assert_eq!(effort_only.model.as_deref(), Some("muse-ember-1.1"));
                assert_eq!(effort_only.effort.as_deref(), Some("high"));

                let model_only = effective_profile_from_base_with_preset(
                    &catalog,
                    Some(info.role),
                    muse_profile(Some("muse-wonder-1.0"), None),
                    preset,
                );
                assert_eq!(model_only.model.as_deref(), Some("muse-wonder-1.0"));
                assert_eq!(model_only.effort, None);

                let fully_explicit = effective_profile_from_base_with_preset(
                    &catalog,
                    Some(info.role),
                    muse_profile(Some("muse-wonder-1.0"), Some("low")),
                    preset,
                );
                assert_eq!(fully_explicit.model.as_deref(), Some("muse-wonder-1.0"));
                assert_eq!(fully_explicit.effort.as_deref(), Some("low"));

                let mut effective = effective;
                effective.effort = Some("high".into());
                effective.apply_step_model_settings(None, &Some("muse-ember-1.1".into()), &None);
                assert!(effective.effort.is_none());
                assert_eq!(effective.model.as_deref(), Some("muse-ember-1.1"));
            }
        }
        // Other harnesses keep their existing matrices.
        assert_eq!(
            preset_selection(
                HarnessKind::Claude,
                ModelPreset::Balance,
                Some(HarnessRole::Git)
            ),
            None
        );
        assert_eq!(
            preset_selection(
                HarnessKind::Copilot,
                ModelPreset::Balance,
                Some(HarnessRole::Git)
            ),
            None
        );
        assert!(
            preset_selection(
                HarnessKind::Codex,
                ModelPreset::Balance,
                Some(HarnessRole::Git)
            )
            .is_some()
        );
        assert!(
            preset_selection(
                HarnessKind::Antigravity,
                ModelPreset::Balance,
                Some(HarnessRole::Git)
            )
            .is_some()
        );
        assert!(
            preset_selection(
                HarnessKind::OpenCode,
                ModelPreset::Balance,
                Some(HarnessRole::Git)
            )
            .is_some()
        );
    }

    #[test]
    fn muse_onboarding_apply_writes_ember_max_for_all_roles() {
        for preset in [
            ModelPreset::Quality,
            ModelPreset::Balance,
            ModelPreset::Cheap,
        ] {
            let (_temp, root) = temp_utf8_dir();
            apply_onboarding_config(
                &root,
                &[HarnessKind::Muse],
                HarnessKind::Muse,
                preset,
                ApprovalPolicy::Auto,
                None,
                None,
                None,
            )
            .unwrap();
            let config = load_validated_forgra_config(&root).unwrap();
            let saved: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(config_path(&root)).unwrap()).unwrap();
            for info in onboarding_roles() {
                let profile = profile_for_role(&config, info.role).unwrap();
                assert_eq!(
                    profile.harness,
                    HarnessKind::Muse,
                    "{preset:?} {:?}",
                    info.role
                );
                assert_eq!(
                    profile.model.as_deref(),
                    Some("muse-ember-1.1"),
                    "{preset:?} {:?}",
                    info.role
                );
                assert_eq!(
                    profile.effort.as_deref(),
                    Some("max"),
                    "{preset:?} {:?}",
                    info.role
                );
                let name = &config.roles[&info.role];
                let stored = &saved["harness_profiles"][name];
                assert_eq!(
                    stored["model"], "muse-ember-1.1",
                    "{preset:?} {:?}",
                    info.role
                );
                assert_eq!(stored["effort"], "max", "{preset:?} {:?}", info.role);
            }
        }
    }

    #[test]
    fn parses_profiles_roles_and_queue_tests() {
        let text = serde_json::to_string(&json!({
            "harnesses": {
                "enabled": ["codex", "agy", "codex"]
            },
            "harness_profiles": {
                "quick": {
                    "harness": "codex",
                    "model": "gpt-test",
                    "effort": "low",
                    "approval_policy": "auto"
                },
                "antigravity": {
                    "harness": "agy",
                    "approval_policy": "full_access"
                }
            },
            "roles": {
                "git": "quick",
                "review": "antigravity"
            },
            "queue": {
                "tests": [["cargo", "test"]]
            },
            "project_environment": {
                "setup": {
                    "kind": "visual_studio_dev_shell",
                    "installation": "latest",
                    "host_arch": "x64",
                    "target_arch": "x64"
                }
            },
            "worktrees": {
                "reuse": false
            }
        }))
        .unwrap();

        let config = parse_forgra_config(&text).unwrap();
        assert_eq!(
            config.harnesses.enabled,
            vec![HarnessKind::Codex, HarnessKind::Antigravity]
        );
        let commit = profile_for_role(&config, HarnessRole::Git).unwrap();
        assert_eq!(commit.harness, HarnessKind::Codex);
        assert_eq!(commit.model.as_deref(), Some("gpt-test"));
        assert_eq!(commit.effort.as_deref(), Some("low"));
        assert_eq!(commit.approval_policy, Some(ApprovalPolicy::Auto));
        assert_eq!(
            config.harness_profiles["antigravity"].harness,
            HarnessKind::Antigravity
        );
        assert_eq!(
            config.harness_profiles["antigravity"].approval_policy,
            Some(ApprovalPolicy::FullAccess)
        );
        assert_eq!(config.queue.tests, vec![vec!["cargo", "test"]]);
        assert_eq!(
            config.queue.test_timeout_seconds,
            DEFAULT_QUEUE_TEST_TIMEOUT_SECONDS
        );
        assert_eq!(
            config.project_environment.setup,
            Some(ProjectEnvironmentSetup {
                kind: ProjectEnvironmentSetupKind::VisualStudioDevShell,
                installation: "latest".to_owned(),
                host_arch: "x64".to_owned(),
                target_arch: "x64".to_owned(),
            })
        );
        assert_eq!(config.worktrees, WorktreeConfig { reuse: false });
    }

    #[test]
    fn config_parses_project_environment_setup() {
        let config = parse_forgra_config(
            r#"{
                "project_environment": {
                    "setup": {
                        "kind": "visual_studio_dev_shell",
                        "installation": "latest",
                        "host_arch": "x64",
                        "target_arch": "x64"
                    }
                }
            }"#,
        )
        .unwrap();

        assert_eq!(
            config.project_environment.setup,
            Some(ProjectEnvironmentSetup::visual_studio_dev_shell_latest_x64())
        );
    }

    #[test]
    fn unrelated_config_update_preserves_obsolete_auto_learn_value() {
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        let obsolete = json!({
            "interval": "future-value",
            "nested": [null, true, {"unknown": 7}]
        });
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            serde_json::to_vec_pretty(&json!({
                "automation": {"auto_learn": obsolete.clone()}
            }))
            .unwrap(),
        )
        .unwrap();

        assert!(update_role_profile(&root, HarnessRole::WorkflowPlan, |_| {}).is_err());

        let saved: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(saved["automation"]["auto_learn"], obsolete);
    }

    #[test]
    fn queue_test_keys_reject_obsolete_aliases() {
        assert!(parse_forgra_config(r#"{"queue":{"tests":[],"checks":[]}}"#).is_err());
        assert!(parse_forgra_config(r#"{"queue":{"check_timeout_seconds":0}}"#).is_err());
        assert!(parse_forgra_config(r#"{"queue":{"tests":null}}"#).is_err());
    }

    #[test]
    fn config_parses_and_validates_queue_test_timeout() {
        let config = parse_forgra_config(
            r#"{
                "queue": {
                    "tests": [["cargo", "test"]],
                    "test_timeout_seconds": 42
                }
            }"#,
        )
        .unwrap();
        assert_eq!(config.queue.test_timeout_seconds, 42);

        let error = parse_forgra_config(r#"{"queue":{"test_timeout_seconds":0}}"#).unwrap_err();
        assert!(format!("{error:#}").contains("queue.test_timeout_seconds must be positive"));
    }

    #[test]
    fn parses_and_validates_automation_rules() {
        let config = parse_forgra_config(
            r##"{
                "automation": {
                    "enabled": true,
                    "poll_interval_seconds": 30,
                    "max_active_tasks": 2,
                    "rules": [
                        {
                            "id": "nightly",
                            "trigger": {
                                "type": "schedule",
                                "daily_at": "03:30"
                            },
                            "action": {
                                "workflow_id": "ask",
                                "prompt_template": "Task at {{schedule.due_at}}",
                                "labels": ["automation"],
                                "serial": true,
                                "automation": "auto",
                                "jobs": 2
                            }
                        },
                        {
                            "id": "issues",
                            "enabled": false,
                            "trigger": {
                                "type": "tracker_issue",
                                "connector_id": "github",
                                "labels_all": ["ready"],
                                "labels_none": ["blocked"]
                            },
                            "action": {
                                "workflow_id": "plan_implement_review",
                                "prompt_template": "{{tracker.provider}} {{issue.key}} {{issue.title}}"
                            }
                        }
                    ]
                }
            }"##,
        )
        .unwrap();

        assert!(config.automation.enabled);
        assert_eq!(config.automation.poll_interval_seconds, 30);
        assert_eq!(config.automation.max_active_tasks, 2);
        assert_eq!(config.automation.rules.len(), 2);
        assert!(config.automation.rules[0].action.serial);
        assert!(!config.automation.rules[1].enabled);
    }

    #[test]
    fn rejects_bad_automation_placeholders_and_duplicate_rule_ids() {
        let bad_placeholder = parse_forgra_config(
            r#"{
                "automation": {
                    "rules": [
                        {
                            "id": "nightly",
                            "trigger": { "type": "schedule", "every": "1h" },
                            "action": {
                                "workflow_id": "ask",
                                "prompt_template": "{issue.number}"
                            }
                        }
                    ]
                }
            }"#,
        )
        .unwrap_err();
        let bad_placeholder = format!("{bad_placeholder:#}");
        assert!(bad_placeholder.contains("must use double braces"));

        let duplicate = parse_forgra_config(
            r#"{
                "automation": {
                    "rules": [
                        {
                            "id": "same",
                            "trigger": { "type": "schedule", "every": "1h" },
                            "action": {
                                "workflow_id": "ask",
                                "prompt_template": "{{schedule.due_at}}"
                            }
                        },
                        {
                            "id": "same",
                            "trigger": { "type": "schedule", "every": "2h" },
                            "action": {
                                "workflow_id": "ask",
                                "prompt_template": "{{schedule.due_at}}"
                            }
                        }
                    ]
                }
            }"#,
        )
        .unwrap_err()
        .to_string();
        assert!(duplicate.contains("duplicate automation rule id"));
    }

    #[test]
    fn rejects_removed_github_issue_automation_trigger() {
        let error = parse_forgra_config(
            r#"{
                "automation": {
                    "rules": [
                        {
                            "id": "issues",
                            "trigger": {
                                "type": "github_issue",
                                "repo": "owner/repo"
                            },
                            "action": {
                                "workflow_id": "ask",
                                "prompt_template": "{issue.title}"
                            }
                        }
                    ]
                }
            }"#,
        )
        .unwrap_err();
        let error = format!("{error:#}");
        assert!(error.contains("unknown variant `github_issue`"), "{error}");
    }

    #[test]
    fn onboarding_config_update_rejects_unknown_existing_keys() {
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            serde_json::to_string_pretty(&json!({
                "unknown_root": true,
                "harnesses": {
                    "unknown_harness_key": 7
                },
                "harness_profiles": {
                    "plan": {
                        "harness": "codex",
                        "model": "old-model",
                        "unknown_profile_key": "keep"
                    }
                },
                "roles": {
                    "plan": "plan"
                },
                "queue": {
                    "unknown_queue_key": "keep"
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let before = fs::read_to_string(&path).unwrap();
        let error = update_onboarding_forgra_config(
            &root,
            &[HarnessKind::Antigravity, HarnessKind::Codex],
            HarnessKind::Antigravity,
            ApprovalPolicy::Auto,
            &[vec!["cargo".to_owned(), "test".to_owned()]],
            None,
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("unknown field"));
        assert_eq!(fs::read_to_string(path).unwrap(), before);
    }

    #[test]
    fn onboarding_config_update_writes_and_clears_project_environment_setup() {
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        let setup = ProjectEnvironmentSetup::visual_studio_dev_shell_latest_x64();

        update_onboarding_forgra_config(
            &root,
            &[HarnessKind::Codex],
            HarnessKind::Codex,
            ApprovalPolicy::Auto,
            &[vec!["msbuild".to_owned(), "demo.sln".to_owned()]],
            Some(&setup),
        )
        .unwrap();

        let value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            value["project_environment"]["setup"]["kind"],
            "visual_studio_dev_shell"
        );
        assert_eq!(
            load_validated_forgra_config(&root)
                .unwrap()
                .project_environment
                .setup,
            Some(setup)
        );

        update_onboarding_forgra_config(
            &root,
            &[HarnessKind::Codex],
            HarnessKind::Codex,
            ApprovalPolicy::Auto,
            &[vec!["cargo".to_owned(), "test".to_owned()]],
            None,
        )
        .unwrap();

        let value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert!(value.get("project_environment").is_none());
        assert_eq!(
            load_validated_forgra_config(&root)
                .unwrap()
                .project_environment
                .setup,
            None
        );
    }

    #[test]
    fn onboarding_config_update_writes_approval_policy_for_supported_harnesses() {
        for primary_harness in [HarnessKind::Codex, HarnessKind::Antigravity] {
            for (automation, approval_policy, expected) in [
                ("auto", ApprovalPolicy::Auto, "auto"),
                ("full", ApprovalPolicy::FullAccess, "full_access"),
            ] {
                let (_temp, root) = temp_utf8_dir();
                let path = config_path(&root);

                update_onboarding_forgra_config(
                    &root,
                    &[primary_harness],
                    primary_harness,
                    approval_policy,
                    &[vec!["cargo".to_owned(), "test".to_owned()]],
                    None,
                )
                .unwrap();

                let value: serde_json::Value =
                    serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
                for info in onboarding_roles() {
                    let profile = &value["harness_profiles"][info.id];
                    assert_eq!(profile["harness"], primary_harness.harness_id());
                    assert_eq!(
                        profile["approval_policy"],
                        if info.role.read_only_role() {
                            serde_json::Value::Null
                        } else {
                            serde_json::json!(expected)
                        },
                        "{automation} should write {expected} for {}",
                        info.id
                    );
                }

                let config = load_validated_forgra_config(&root).unwrap();
                for info in onboarding_roles() {
                    assert_eq!(
                        profile_for_role(&config, info.role)
                            .unwrap()
                            .approval_policy,
                        (!info.role.read_only_role()).then_some(approval_policy),
                        "{automation} should load {approval_policy:?} for {}",
                        info.id
                    );
                }
            }
        }
    }

    #[test]
    fn replan_and_refactor_defaults_and_thresholds() {
        use crate::artifacts::Difficulty;
        use RefactorMinimum::*;
        for (threshold, eligible) in [(Low, 4), (Medium, 3), (High, 2), (XHigh, 1), (Disabled, 0)] {
            for (index, tier) in Difficulty::DESCENDING.into_iter().enumerate() {
                assert_eq!(threshold.allows(tier), index < eligible);
            }
        }
        for &provider in HarnessKind::REAL_HARNESSES {
            for preset in ModelPreset::ALL {
                assert_eq!(
                    onboarding_selection(provider, preset, HarnessRole::Classification),
                    onboarding_selection(provider, preset, HarnessRole::WorkflowPlan)
                );
                assert_eq!(
                    onboarding_selection(provider, preset, HarnessRole::Replan),
                    onboarding_selection(provider, preset, HarnessRole::WorkflowPlan)
                );
                assert_eq!(
                    onboarding_selection(provider, preset, HarnessRole::Refactor),
                    onboarding_selection(provider, preset, HarnessRole::ImplementXHigh)
                );
            }
        }
        let (_temp, root) = temp_utf8_dir();
        assert_eq!(
            load_validated_forgra_config(&root)
                .unwrap()
                .replan
                .minimum_difficulty,
            Disabled
        );
        assert_eq!(
            load_validated_forgra_config(&root)
                .unwrap()
                .refactor
                .minimum_difficulty,
            High
        );
        update_replan_minimum(&root, Medium).unwrap();
        update_refactor_minimum(&root, XHigh).unwrap();
        assert_eq!(
            load_validated_forgra_config(&root)
                .unwrap()
                .replan
                .minimum_difficulty,
            Medium
        );
        assert_eq!(
            load_validated_forgra_config(&root)
                .unwrap()
                .refactor
                .minimum_difficulty,
            XHigh
        );
        assert_eq!(
            load_validated_forgra_config(&root)
                .unwrap()
                .subtasks
                .minimum_difficulty,
            Disabled
        );
        // Missing sections and fields default Replan to Disabled while
        // Refactor keeps its 7+ default; explicit values are preserved.
        for raw in ["{}", r#"{"replan":{}}"#, r#"{"refactor":{}}"#] {
            fs::write(config_path(&root), raw).unwrap();
            let config = load_validated_forgra_config(&root).unwrap();
            assert_eq!(config.replan.minimum_difficulty, Disabled, "{raw}");
            assert_eq!(config.refactor.minimum_difficulty, High, "{raw}");
        }
        fs::write(
            config_path(&root),
            r#"{"replan":{"minimum_difficulty":"high"}}"#,
        )
        .unwrap();
        let config = load_validated_forgra_config(&root).unwrap();
        assert_eq!(config.replan.minimum_difficulty, High);
        assert_eq!(config.refactor.minimum_difficulty, High);
    }

    #[test]
    fn subtasks_minimum_defaults_without_writing_and_round_trips_all_thresholds() {
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        assert!(!path.exists());
        assert_eq!(
            load_validated_forgra_config(&root)
                .unwrap()
                .subtasks
                .minimum_difficulty,
            RefactorMinimum::Disabled
        );
        assert!(!path.exists(), "reads must not create configuration");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for raw in ["{}", r#"{"subtasks":{}}"#] {
            fs::write(&path, raw).unwrap();
            assert_eq!(
                load_validated_forgra_config(&root)
                    .unwrap()
                    .subtasks
                    .minimum_difficulty,
                RefactorMinimum::Disabled
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        }
        for (minimum, serialized) in [
            (RefactorMinimum::Low, "low"),
            (RefactorMinimum::Medium, "medium"),
            (RefactorMinimum::High, "high"),
            (RefactorMinimum::XHigh, "xhigh"),
            (RefactorMinimum::Disabled, "disabled"),
        ] {
            update_subtasks_minimum(&root, minimum).unwrap();
            let saved: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
            assert_eq!(saved["subtasks"]["minimum_difficulty"], serialized);
            assert_eq!(
                load_validated_forgra_config(&root)
                    .unwrap()
                    .subtasks
                    .minimum_difficulty,
                minimum
            );
        }
    }

    #[test]
    fn subtasks_minimum_is_independent_and_rejects_invalid_without_rewriting() {
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"replan":{"minimum_difficulty":"low"},"refactor":{"minimum_difficulty":"xhigh"},"subtasks":{"minimum_difficulty":"medium"},"queue":{"tests":[["cargo","test"]]}}"#,
        )
        .unwrap();
        update_subtasks_minimum(&root, RefactorMinimum::Disabled).unwrap();
        let mut config = load_validated_forgra_config(&root).unwrap();
        assert_eq!(config.replan.minimum_difficulty, RefactorMinimum::Low);
        assert_eq!(config.refactor.minimum_difficulty, RefactorMinimum::XHigh);
        assert_eq!(
            config.subtasks.minimum_difficulty,
            RefactorMinimum::Disabled
        );
        assert_eq!(config.queue.tests, vec![vec!["cargo", "test"]]);
        update_replan_minimum(&root, RefactorMinimum::Medium).unwrap();
        config = load_validated_forgra_config(&root).unwrap();
        assert_eq!(config.replan.minimum_difficulty, RefactorMinimum::Medium);
        assert_eq!(
            config.subtasks.minimum_difficulty,
            RefactorMinimum::Disabled
        );
        update_refactor_minimum(&root, RefactorMinimum::Low).unwrap();
        config = load_validated_forgra_config(&root).unwrap();
        assert_eq!(config.refactor.minimum_difficulty, RefactorMinimum::Low);
        assert_eq!(config.replan.minimum_difficulty, RefactorMinimum::Medium);
        assert_eq!(
            config.subtasks.minimum_difficulty,
            RefactorMinimum::Disabled
        );
        assert_eq!(config.queue.tests, vec![vec!["cargo", "test"]]);
        for invalid in [
            "{",
            r#"{"subtasks":null}"#,
            r#"{"subtasks":[]}"#,
            r#"{"subtasks":["low"]}"#,
            r#"{"subtasks":"low"}"#,
            r#"{"subtasks":{"minimum_difficulty":"bogus"}}"#,
            r#"{"subtasks":{"minimum_difficulty":3}}"#,
            r#"{"subtasks":{"minimum_difficulty":null}}"#,
            r#"{"subtasks":{"unknown":1}}"#,
            r#"{"subtasks":{"minimum_difficulty":"low","extra":true}}"#,
        ] {
            fs::write(&path, invalid).unwrap();
            assert!(load_validated_forgra_config(&root).is_err(), "{invalid}");
            assert!(
                update_subtasks_minimum(&root, RefactorMinimum::Low).is_err(),
                "{invalid}"
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
        }
    }

    #[test]
    fn subtasks_minimum_update_is_atomic_under_fault_hook() {
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let raw = r#"{"replan":{"minimum_difficulty":"low"},"subtasks":{"minimum_difficulty":"medium"},"queue":{"tests":[["cargo","test"]]}}"#;
        fs::write(&path, raw).unwrap();
        {
            let _fault = crate::artifacts::set_before_persist_fault_hook(|_| {
                bail!("injected write failure")
            });
            assert!(update_subtasks_minimum(&root, RefactorMinimum::Disabled).is_err());
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        update_subtasks_minimum(&root, RefactorMinimum::Disabled).unwrap();
        let config = load_validated_forgra_config(&root).unwrap();
        assert_eq!(
            config.subtasks.minimum_difficulty,
            RefactorMinimum::Disabled
        );
        assert_eq!(config.replan.minimum_difficulty, RefactorMinimum::Low);
        assert_eq!(config.queue.tests, vec![vec!["cargo", "test"]]);
    }

    #[test]
    fn labeling_defaults_to_enabled_inherits_classification_and_persists_independently() {
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        assert!(
            load_validated_forgra_config(&root)
                .unwrap()
                .labeling
                .enabled
        );
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{"labeling":{"enabled":false}}"#).unwrap();
        assert!(
            !load_validated_forgra_config(&root)
                .unwrap()
                .labeling
                .enabled
        );
        for invalid in [
            r#"{"labeling":null}"#,
            r#"{"labeling":{"enabled":1}}"#,
            r#"{"labeling":{"enabled":true,"extra":1}}"#,
        ] {
            fs::write(&path, invalid).unwrap();
            assert!(load_validated_forgra_config(&root).is_err(), "{invalid}");
            assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
        }
        // Unconfigured labeling copies Classification once in memory on load
        // (parsing never writes to disk) with write permissions cleared.
        let config = parse_forgra_config(
            r#"{"harness_profiles":{"p":{"harness":"codex","model":"m1","approval_policy":"full_access","codex_sandbox":"danger_full_access"}},
                "roles":{"plan":"p"}}"#,
        )
        .unwrap();
        assert!(config.roles.contains_key(&HarnessRole::Labeling));
        assert!(config.roles.contains_key(&HarnessRole::Classification));
        let labeling = profile_for_role_or_default(&config, HarnessRole::Labeling);
        let classification = profile_for_role_or_default(&config, HarnessRole::Classification);
        assert_eq!(labeling.harness, classification.harness);
        assert_eq!(labeling.model, classification.model);
        assert_eq!(labeling.approval_policy, None);
        assert_eq!(labeling.codex_sandbox, None);
        assert_eq!(codex_default_effort_for_role(HarnessRole::Labeling), "low");
        assert_eq!(
            preset_selection(
                HarnessKind::Codex,
                ModelPreset::Balance,
                Some(HarnessRole::Labeling)
            )
            .map(|(_, effort)| effort),
            Some("low")
        );
        // First edit persists labeling independently.
        fs::write(&path, "{}").unwrap();
        update_role_profile(&root, HarnessRole::Labeling, |profile| {
            profile.model = Some("m2".to_owned());
        })
        .unwrap();
        let saved = load_validated_forgra_config(&root).unwrap();
        assert!(saved.roles.contains_key(&HarnessRole::Labeling));
        assert_eq!(
            profile_for_role_or_default(&saved, HarnessRole::Labeling)
                .model
                .as_deref(),
            Some("m2")
        );
        update_role_profile(&root, HarnessRole::Classification, |profile| {
            profile.model = Some("class-model".to_owned());
        })
        .unwrap();
        update_role_profile(&root, HarnessRole::WorkflowPlan, |profile| {
            profile.model = Some("plan-model".to_owned());
        })
        .unwrap();
        let after = load_validated_forgra_config(&root).unwrap();
        assert_eq!(
            profile_for_role_or_default(&after, HarnessRole::Labeling)
                .model
                .as_deref(),
            Some("m2")
        );
        update_labeling_enabled(&root, false).unwrap();
        assert!(
            !load_validated_forgra_config(&root)
                .unwrap()
                .labeling
                .enabled
        );
    }

    #[test]
    fn classification_defaults_to_enabled_and_rejects_invalid_without_rewriting() {
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        assert!(!path.exists());
        assert!(
            load_validated_forgra_config(&root)
                .unwrap()
                .classification
                .enabled
        );
        assert!(!path.exists(), "reads must not create configuration");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for raw in [
            "{}",
            r#"{"classification":{}}"#,
            r#"{"classification":{"enabled":true}}"#,
        ] {
            fs::write(&path, raw).unwrap();
            assert!(
                load_validated_forgra_config(&root)
                    .unwrap()
                    .classification
                    .enabled
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        }
        fs::write(&path, r#"{"classification":{"enabled":false}}"#).unwrap();
        assert!(
            !load_validated_forgra_config(&root)
                .unwrap()
                .classification
                .enabled
        );
        for invalid in [
            "{",
            r#"{"classification":null}"#,
            r#"{"classification":[]}"#,
            r#"{"classification":"true"}"#,
            r#"{"classification":1}"#,
            r#"{"classification":{"enabled":"true"}}"#,
            r#"{"classification":{"enabled":1}}"#,
            r#"{"classification":{"enabled":null}}"#,
            r#"{"classification":{"unknown":true}}"#,
            r#"{"classification":{"enabled":true,"extra":1}}"#,
        ] {
            fs::write(&path, invalid).unwrap();
            assert!(load_validated_forgra_config(&root).is_err(), "{invalid}");
            assert!(
                update_classification_enabled(&root, false).is_err(),
                "{invalid}"
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
        }
    }

    #[test]
    fn classification_update_round_trips_independently_and_is_atomic() {
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let raw = r#"{"replan":{"minimum_difficulty":"low"},"refactor":{"minimum_difficulty":"high"},"subtasks":{"minimum_difficulty":"medium"},"classification":{"enabled":true},"queue":{"tests":[["cargo","test"]]}}"#;
        fs::write(&path, raw).unwrap();
        {
            let _fault = crate::artifacts::set_before_persist_fault_hook(|_| {
                bail!("injected write failure")
            });
            assert!(update_classification_enabled(&root, false).is_err());
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        update_classification_enabled(&root, false).unwrap();
        let config = load_validated_forgra_config(&root).unwrap();
        assert!(!config.classification.enabled);
        assert_eq!(config.replan.minimum_difficulty, RefactorMinimum::Low);
        assert_eq!(config.refactor.minimum_difficulty, RefactorMinimum::High);
        assert_eq!(config.subtasks.minimum_difficulty, RefactorMinimum::Medium);
        assert_eq!(config.queue.tests, vec![vec!["cargo", "test"]]);
        update_classification_enabled(&root, true).unwrap();
        assert!(
            load_validated_forgra_config(&root)
                .unwrap()
                .classification
                .enabled
        );
    }

    #[test]
    fn onboarding_preserves_saved_classification_setting() {
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{"classification":{"enabled":false}}"#).unwrap();
        apply_onboarding_config(
            &root,
            &[HarnessKind::Codex],
            HarnessKind::Codex,
            ModelPreset::Balance,
            ApprovalPolicy::Auto,
            None,
            None,
            None,
        )
        .unwrap();
        let saved: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            saved["classification"],
            serde_json::json!({"enabled": false})
        );
        assert!(
            !load_validated_forgra_config(&root)
                .unwrap()
                .classification
                .enabled
        );
    }

    #[test]
    fn onboarding_presets_save_every_managed_role_for_each_harness_and_preset() {
        use HarnessRole::*;
        use ModelPreset::*;
        let astra = ("gpt-6.3-astra", "medium");
        let astra_low = ("gpt-6.3-astra", "low");
        let astra_medium = ("gpt-6.3-astra", "medium");
        let astra_high = ("gpt-6.3-astra", "high");
        let luna_high = ("gpt-6-luna", "high");
        let helium_low = ("Gemini Helium", "Low");
        let helium_medium = ("Gemini Helium", "Medium");
        let helium_high = ("Gemini Helium", "High");
        let hydrogen_high = ("Gemini Hydrogen", "High");
        let neon_xhigh = ("Gemini Neon", "XHigh");
        let flash_low = ("opencode-go/deepseek-v4.1-flash", "low");
        let flash_high = ("opencode-go/deepseek-v4.1-flash", "high");
        let flash_max = ("opencode-go/deepseek-v4.1-flash", "max");
        let roles: Vec<HarnessRole> = onboarding_roles().map(|info| info.role).collect();
        assert_eq!(roles.len(), 18);
        let roles: Vec<_> = roles.into_iter().filter(|r| *r != Classification).collect();
        assert!(
            roles.contains(&Explain)
                && roles.contains(&UiPreview)
                && roles.contains(&Replan)
                && roles.contains(&Refactor)
        );
        let cases = [
            (
                HarnessKind::Codex,
                Quality,
                [
                    astra, astra_high, astra, astra, astra, astra_high, astra, astra_high,
                    astra_high, astra_high, astra_high, astra, astra, astra_high, astra_high,
                    astra, astra,
                ],
            ),
            (
                HarnessKind::Codex,
                Balance,
                [
                    astra_low,
                    astra_high,
                    astra_low,
                    astra_low,
                    astra_low,
                    astra_high,
                    astra_low,
                    astra_high,
                    astra_high,
                    astra_high,
                    astra_medium,
                    astra_low,
                    astra_low,
                    astra_high,
                    astra_medium,
                    astra_low,
                    astra_low,
                ],
            ),
            (
                HarnessKind::Codex,
                Cheap,
                [
                    luna_high, astra_low, luna_high, luna_high, luna_high, astra_low, luna_high,
                    astra_low, astra_low, astra_low, astra_low, luna_high, luna_high, astra_low,
                    astra_low, luna_high, luna_high,
                ],
            ),
            (
                HarnessKind::Antigravity,
                Quality,
                [
                    helium_high,
                    neon_xhigh,
                    hydrogen_high,
                    hydrogen_high,
                    hydrogen_high,
                    neon_xhigh,
                    helium_high,
                    neon_xhigh,
                    neon_xhigh,
                    neon_xhigh,
                    neon_xhigh,
                    hydrogen_high,
                    helium_high,
                    neon_xhigh,
                    neon_xhigh,
                    hydrogen_high,
                    helium_high,
                ],
            ),
            (
                HarnessKind::Antigravity,
                Balance,
                [
                    helium_medium,
                    neon_xhigh,
                    helium_high,
                    helium_high,
                    helium_high,
                    neon_xhigh,
                    helium_medium,
                    neon_xhigh,
                    neon_xhigh,
                    neon_xhigh,
                    hydrogen_high,
                    helium_high,
                    helium_medium,
                    neon_xhigh,
                    hydrogen_high,
                    helium_high,
                    helium_medium,
                ],
            ),
            (
                HarnessKind::Antigravity,
                Cheap,
                [
                    helium_low,
                    hydrogen_high,
                    helium_medium,
                    helium_medium,
                    helium_medium,
                    hydrogen_high,
                    helium_low,
                    hydrogen_high,
                    hydrogen_high,
                    hydrogen_high,
                    helium_high,
                    helium_medium,
                    helium_low,
                    hydrogen_high,
                    helium_high,
                    helium_medium,
                    helium_low,
                ],
            ),
            (HarnessKind::OpenCode, Quality, [flash_max; 17]),
            (
                HarnessKind::OpenCode,
                Balance,
                [
                    flash_high, flash_max, flash_high, flash_high, flash_high, flash_max,
                    flash_high, flash_max, flash_max, flash_max, flash_high, flash_high,
                    flash_high, flash_max, flash_high, flash_high, flash_high,
                ],
            ),
            (
                HarnessKind::OpenCode,
                Cheap,
                [
                    flash_low, flash_high, flash_low, flash_low, flash_low, flash_high, flash_low,
                    flash_high, flash_high, flash_high, flash_high, flash_low, flash_low,
                    flash_high, flash_high, flash_low, flash_low,
                ],
            ),
        ];
        // Every combination uses distinct managed profiles and stores exact identifiers/efforts.
        assert_eq!(
            cases
                .iter()
                .map(|(_, _, expected)| expected.len())
                .sum::<usize>(),
            153
        );
        let (_temp, root) = temp_utf8_dir();
        for (harness, preset, expected) in cases {
            apply_onboarding_config(
                &root,
                &[harness],
                harness,
                preset,
                ApprovalPolicy::Auto,
                None,
                None,
                None,
            )
            .unwrap();
            let saved: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(config_path(&root)).unwrap()).unwrap();
            let mut config = load_validated_forgra_config(&root).unwrap();
            config.model_preset = preset;
            let catalog = HarnessCatalog::with_static_fallbacks();
            let mut names = BTreeSet::new();
            let mut expected_plan = profile_for_role(&config, WorkflowPlan).unwrap().clone();
            clear_read_only_permissions(&mut expected_plan);
            assert_eq!(
                profile_for_role(&config, Classification),
                Some(&expected_plan)
            );
            names.insert(config.roles[&Classification].clone());
            for (&role, &(model, effort)) in roles.iter().zip(expected.iter()) {
                let name = config.roles[&role].clone();
                assert!(
                    names.insert(name.clone()),
                    "{harness:?} {preset:?} {role:?}"
                );
                assert_eq!(
                    saved["roles"][role_id(role)],
                    serde_json::Value::String(name),
                    "{harness:?} {preset:?} {role:?}"
                );
                let profile = profile_for_role(&config, role).unwrap();
                assert_eq!(profile.harness, harness, "{harness:?} {preset:?} {role:?}");
                assert_eq!(
                    profile.model.as_deref(),
                    Some(model),
                    "{harness:?} {preset:?} {role:?}"
                );
                assert_eq!(
                    profile.effort.as_deref(),
                    Some(effort),
                    "{harness:?} {preset:?} {role:?}"
                );
                let effective = effective_profile_for_role(&config, &catalog, role);
                assert_eq!(
                    effective.model.as_deref(),
                    Some(model),
                    "{harness:?} {preset:?} {role:?}"
                );
                assert_eq!(
                    effective.effort.as_deref(),
                    Some(effort),
                    "{harness:?} {preset:?} {role:?}"
                );
            }
        }
    }

    #[test]
    fn copilot_presets_require_a_discovered_ranked_pair_and_preserve_explicit_choices() {
        use HarnessRole::*;
        use ModelPreset::*;
        let mut catalog = HarnessCatalog::default();
        let kind = HarnessKind::Copilot;
        let model = |id: &str| crate::harness_catalog::HarnessModel {
            efforts: vec!["low".into(), "medium".into(), "high".into()],
            ..crate::harness_catalog::HarnessModel::plain(id)
        };
        catalog.harnesses.entry(kind).or_default().models = vec![model("custom")];
        assert!(copilot_selection(&catalog, Cheap, Git).is_none());
        catalog
            .harnesses
            .entry(kind)
            .or_default()
            .models
            .extend([model("gpt-5.4"), model("gpt-5.4-mini")]);
        for (preset, expected) in [
            (
                Quality,
                [
                    ("gpt-5.4", "medium"),
                    ("gpt-5.4", "medium"),
                    ("gpt-5.4", "high"),
                    ("gpt-5.4", "high"),
                ],
            ),
            (
                Balance,
                [
                    ("gpt-5.4-mini", "low"),
                    ("gpt-5.4", "low"),
                    ("gpt-5.4", "medium"),
                    ("gpt-5.4", "high"),
                ],
            ),
            (
                Cheap,
                [
                    ("gpt-5.4-mini", "low"),
                    ("gpt-5.4-mini", "low"),
                    ("gpt-5.4-mini", "high"),
                    ("gpt-5.4", "low"),
                ],
            ),
        ] {
            assert_eq!(
                [Git, WorkflowAsk, ImplementHigh, WorkflowPlan]
                    .map(|r| copilot_selection(&catalog, preset, r).unwrap()),
                expected
            );
        }
        let mut p = default_profile_for_role(Git);
        p.harness = kind;
        p.model = Some("unlisted".into());
        p.effort = Some("exact".into());
        let saved = effective_profile_from_base(&catalog, Some(Git), p);
        assert_eq!(saved.model.as_deref(), Some("unlisted"));
        assert_eq!(saved.effort.as_deref(), Some("exact"));
    }

    #[test]
    fn onboarding_config_update_defaults_opencode_model_and_role_efforts() {
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{
                "harnesses": { "enabled": ["codex"] },
                "harness_profiles": {
                    "custom": { "harness": "opencode", "model": "old/model", "effort": "low" }
                },
                "roles": { "plan": "custom" }
            }"#,
        )
        .unwrap();

        update_onboarding_forgra_config(
            &root,
            &[HarnessKind::OpenCode],
            HarnessKind::OpenCode,
            ApprovalPolicy::Auto,
            &[vec!["cargo".to_owned(), "test".to_owned()]],
            None,
        )
        .unwrap();

        let config = load_validated_forgra_config(&root).unwrap();
        for info in onboarding_roles() {
            let profile = profile_for_role(&config, info.role).unwrap();
            assert_eq!(profile.harness, HarnessKind::OpenCode, "{}", info.id);
            let (model, effort) =
                onboarding_selection(HarnessKind::OpenCode, ModelPreset::default(), info.role)
                    .unwrap();
            assert_eq!(profile.model.as_deref(), Some(model));
            assert_eq!(profile.effort.as_deref(), Some(effort));
            assert_eq!(
                profile.approval_policy,
                (!info.role.read_only_role()).then_some(ApprovalPolicy::Auto),
                "{}",
                info.id
            );
            if info.role.read_only_role() {
                assert!(profile.opencode_agent.is_none(), "{}", info.id);
            }
        }
        assert_eq!(
            preset_selection(
                HarnessKind::OpenCode,
                ModelPreset::Quality,
                Some(HarnessRole::Fast)
            ),
            None
        );
        assert_eq!(
            preset_selection(
                HarnessKind::OpenCode,
                ModelPreset::Cheap,
                Some(HarnessRole::Fast)
            ),
            None
        );
    }

    #[test]
    fn onboarding_opencode_primary_splits_shared_role_profiles() {
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let unrelated = json!({
            "harness": "opencode",
            "model": "keep/model",
            "effort": "high",
            "opencode_agent": "custom"
        });
        fs::write(
            &path,
            serde_json::to_string_pretty(&json!({
                "harness_profiles": {
                    "shared": {
                        "harness": "opencode",
                        "model": "old/model",
                        "effort": "low",
                        "opencode_agent": "planner",
                        "approval_policy": "auto"
                    },
                    "unrelated": unrelated.clone()
                },
                "roles": {
                    "git": "shared",
                    "git_conflict_resolution": "shared",
                    "ask": "shared",
                    "plan": "shared"
                }
            }))
            .unwrap(),
        )
        .unwrap();

        update_onboarding_forgra_config(
            &root,
            &[HarnessKind::OpenCode],
            HarnessKind::OpenCode,
            ApprovalPolicy::Auto,
            &[vec!["cargo".to_owned(), "test".to_owned()]],
            None,
        )
        .unwrap();

        let saved: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["roles"]["git"], "shared");
        assert_eq!(saved["harness_profiles"]["unrelated"], unrelated);
        let shared_roles = [
            HarnessRole::Git,
            HarnessRole::ConflictResolution,
            HarnessRole::WorkflowAsk,
            HarnessRole::WorkflowPlan,
        ];
        let mut shared_profile_names = BTreeSet::new();
        for role in shared_roles {
            let name = saved["roles"][role_id(role)].as_str().unwrap();
            assert!(shared_profile_names.insert(name.to_owned()), "{name}");
            assert_eq!(
                saved["harness_profiles"][name]["opencode_agent"], "planner",
                "{name}"
            );
        }
        assert!(shared_profile_names.contains("shared"));
        let config = load_validated_forgra_config(&root).unwrap();
        assert_eq!(
            config.harness_profiles["unrelated"],
            HarnessProfile {
                opencode_agent: Some("custom".to_owned()),
                harness: HarnessKind::OpenCode,
                model: Some("keep/model".to_owned()),
                effort: Some("high".to_owned()),
                codex_service_tier: None,
                codex_sandbox: None,
                approval_policy: None,
            }
        );
        let mut all_profile_names = BTreeSet::new();
        for info in onboarding_roles() {
            assert!(
                all_profile_names.insert(config.roles[&info.role].clone()),
                "{}",
                info.id
            );
            let profile = profile_for_role(&config, info.role).unwrap();
            assert_eq!(profile.harness, HarnessKind::OpenCode, "{}", info.id);
            let (model, effort) =
                onboarding_selection(HarnessKind::OpenCode, ModelPreset::default(), info.role)
                    .unwrap();
            assert_eq!(profile.model.as_deref(), Some(model));
            assert_eq!(profile.effort.as_deref(), Some(effort));
            assert_eq!(
                profile.approval_policy,
                (!info.role.read_only_role()).then_some(ApprovalPolicy::Auto),
                "{}",
                info.id
            );
            if info.role.read_only_role() {
                assert!(profile.opencode_agent.is_none(), "{}", info.id);
            }
        }
        assert_eq!(all_profile_names.len(), 18);
    }

    #[test]
    fn onboarding_antigravity_splits_legacy_profiles_and_resets_in_place() {
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let unrelated = json!({"harness":"codex","model":"keep"});
        let mut saved = json!({
            "harness_profiles":{"shared":{"harness":"codex"},"ask":unrelated},
            "roles":{"git":"shared","ask":"shared","implement":"shared","review":"shared"}
        });
        let mut previous = None;
        for _ in 0..2 {
            fs::write(&path, saved.to_string()).unwrap();
            update_onboarding_forgra_config(
                &root,
                &[HarnessKind::Antigravity],
                HarnessKind::Antigravity,
                ApprovalPolicy::Auto,
                &[],
                None,
            )
            .unwrap();
            saved = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
            assert_eq!(saved["harness_profiles"]["ask"], unrelated);
            assert_eq!(saved["roles"]["git"], "shared");
            let mut names = BTreeSet::new();
            for info in onboarding_roles() {
                let name = saved["roles"][info.id].as_str().unwrap().to_owned();
                saved["harness_profiles"][&name]["model"] = json!("edited");
                saved["harness_profiles"][&name]["effort"] = json!("Low");
                assert!(names.insert(name));
            }
            if let Some(before) = previous.replace(saved.clone()) {
                assert_eq!(before, saved);
            }
            let config = load_validated_forgra_config(&root).unwrap();
            for info in onboarding_roles() {
                let profile = profile_for_role(&config, info.role).unwrap();
                let (model, effort) = onboarding_selection(
                    HarnessKind::Antigravity,
                    ModelPreset::default(),
                    info.role,
                )
                .unwrap();
                assert_eq!(profile.model.as_deref(), Some(model));
                assert_eq!(profile.effort.as_deref(), Some(effort));
            }
        }
    }

    #[test]
    fn onboarding_codex_primary_with_secondary_antigravity_splits_shared_role_profiles() {
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{
                "harness_profiles": {
                    "shared": { "harness": "opencode", "model": "old/model", "effort": "low" }
                },
                "roles": {
                    "git": "shared",
                    "git_conflict_resolution": "shared",
                    "ask": "shared",
                    "plan": "shared"
                }
            }"#,
        )
        .unwrap();

        update_onboarding_forgra_config(
            &root,
            &[HarnessKind::Codex, HarnessKind::Antigravity],
            HarnessKind::Codex,
            ApprovalPolicy::Auto,
            &[vec!["cargo".to_owned(), "test".to_owned()]],
            None,
        )
        .unwrap();

        let config = load_validated_forgra_config(&root).unwrap();
        let mut names = BTreeSet::new();
        for info in onboarding_roles() {
            assert!(names.insert(&config.roles[&info.role]));
            let profile = profile_for_role(&config, info.role).unwrap();
            assert_eq!(profile.harness, HarnessKind::Codex, "{}", info.id);
            let (model, effort) =
                onboarding_selection(HarnessKind::Codex, ModelPreset::default(), info.role)
                    .unwrap();
            assert_eq!(profile.model.as_deref(), Some(model));
            assert_eq!(profile.effort.as_deref(), Some(effort));
        }
    }

    #[test]
    fn onboarding_opencode_rerun_resets_edited_role_efforts() {
        let (_temp, root) = temp_utf8_dir();
        update_onboarding_forgra_config(
            &root,
            &[HarnessKind::OpenCode],
            HarnessKind::OpenCode,
            ApprovalPolicy::Auto,
            &[vec!["cargo".to_owned(), "test".to_owned()]],
            None,
        )
        .unwrap();

        update_role_profile(&root, HarnessRole::WorkflowAsk, |profile| {
            profile.model = Some("edited/model".to_owned());
            profile.effort = Some("low".to_owned());
        })
        .unwrap();
        {
            let config = load_validated_forgra_config(&root).unwrap();
            let ask = profile_for_role(&config, HarnessRole::WorkflowAsk).unwrap();
            assert_eq!(ask.model.as_deref(), Some("edited/model"));
            assert_eq!(ask.effort.as_deref(), Some("low"));
        }

        update_onboarding_forgra_config(
            &root,
            &[HarnessKind::OpenCode],
            HarnessKind::OpenCode,
            ApprovalPolicy::Auto,
            &[vec!["cargo".to_owned(), "test".to_owned()]],
            None,
        )
        .unwrap();

        let config = load_validated_forgra_config(&root).unwrap();
        let ask = profile_for_role(&config, HarnessRole::WorkflowAsk).unwrap();
        let (expected_model, expected_effort) = onboarding_selection(
            HarnessKind::OpenCode,
            ModelPreset::default(),
            HarnessRole::WorkflowAsk,
        )
        .unwrap();
        assert_eq!(ask.model.as_deref(), Some(DEFAULT_OPENCODE_MODEL));
        assert_eq!(ask.model.as_deref(), Some(expected_model));
        assert_eq!(ask.effort.as_deref(), Some(expected_effort));
    }

    #[test]
    fn unknown_forgra_config_keys_are_rejected_at_each_nesting_level() {
        let base = json!({
            "harnesses": {"enabled": ["codex"]},
            "harness_profiles": {"plan": {"harness": "codex"}},
            "roles": {"plan": "plan"},
            "queue": {"tests": [], "test_timeout_seconds": 60},
            "automation": {
                "rules": [{
                    "id": "hourly",
                    "trigger": {"type": "schedule", "every": "1h"},
                    "action": {"workflow_id": "ask", "prompt_template": "At {{schedule.due_at}}"}
                }]
            },
            "project_environment": {"setup": {
                "kind": "visual_studio_dev_shell",
                "installation": "latest",
                "host_arch": "x64",
                "target_arch": "x64"
            }},
            "worktrees": {"reuse": true}
        });
        parse_forgra_config(&serde_json::to_string(&base).unwrap()).unwrap();

        for pointer in [
            "",
            "/harnesses",
            "/harness_profiles/plan",
            "/queue",
            "/automation",
            "/automation/rules/0",
            "/automation/rules/0/trigger",
            "/automation/rules/0/action",
            "/project_environment",
            "/project_environment/setup",
            "/worktrees",
        ] {
            let mut value = base.clone();
            let object = if pointer.is_empty() {
                value.as_object_mut().unwrap()
            } else {
                value.pointer_mut(pointer).unwrap().as_object_mut().unwrap()
            };
            object.insert("unknown_key".to_owned(), serde_json::Value::Bool(true));
            assert!(
                parse_forgra_config(&serde_json::to_string(&value).unwrap()).is_err(),
                "unknown field at {pointer} was accepted"
            );
        }
    }

    #[test]
    fn removed_legacy_config_keys_are_rejected() {
        let max_idle =
            parse_forgra_config(r#"{"worktrees":{"reuse":false,"max_idle":2}}"#).unwrap_err();
        assert!(max_idle.to_string().contains("unknown field `max_idle`"));

        let github = parse_forgra_config(r#"{"github":{"repo":"owner/repo"}}"#).unwrap_err();
        assert!(github.to_string().contains("unknown field `github`"));

        let agent = parse_forgra_config(
            r#"{"harness_profiles":{"reviewer":{"agent":"opencode","harness":"antigravity"}}}"#,
        )
        .unwrap_err();
        assert!(agent.to_string().contains("unknown field `agent`"));
    }

    #[test]
    fn config_defaults_enable_worktree_pooling() {
        let config = parse_forgra_config("{}").unwrap();

        assert_eq!(config.worktrees, WorktreeConfig { reuse: true });
    }

    #[test]
    fn rejects_missing_role_profile() {
        let error = parse_forgra_config(r#"{"harness_profiles":{},"roles":{"git":"missing"}}"#)
            .unwrap_err()
            .to_string();
        assert!(error.contains("missing harness profile"));
    }

    #[test]
    fn legacy_triage_role_is_rejected_without_rewrite() {
        let error = parse_forgra_config(
            r#"{
                "harness_profiles": {
                    "triage": { "harness": "antigravity", "model": "Gemini 4 Neon" }
                },
                "roles": { "triage": "missing-profile-is-ignored" }
            }"#,
        )
        .unwrap_err();
        assert!(error.to_string().contains("unknown harness role 'triage'"));

        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{
                "harness_profiles": { "triage": { "harness": "antigravity" } },
                "roles": { "triage": "triage" }
            }"#,
        )
        .unwrap();
        let before = fs::read_to_string(&path).unwrap();
        assert!(load_validated_forgra_config(&root).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), before);
    }

    #[test]
    fn rejects_legacy_commit_message_role_key() {
        let error = parse_forgra_config(
            r#"{
                "harness_profiles": {
                    "quick": { "harness": "codex" }
                },
                "roles": { "commit_message": "quick" }
            }"#,
        )
        .unwrap_err()
        .to_string();

        assert!(error.contains("unknown harness role 'commit_message'"));
    }

    #[test]
    fn rejects_old_harness_role_ids() {
        for old_role in [
            "fast_planning",
            "conflict_resolution",
            "workflow_plan",
            "workflow_implement",
            "workflow_review",
        ] {
            let error = parse_harness_role(old_role).unwrap_err().to_string();
            assert!(error.contains(&format!("unknown harness role '{old_role}'")));
        }
    }

    #[test]
    fn explain_copies_ask_once_and_stays_independent() {
        let (_temp, root) = temp_utf8_dir();
        let catalog = HarnessCatalog::with_static_fallbacks();
        let resolve = || {
            let config = load_validated_forgra_config(&root).unwrap();
            effective_profile_for_role(&config, &catalog, HarnessRole::Explain)
        };
        let defaults = resolve();
        assert_eq!(defaults.model.as_deref(), Some("gpt-6.3-astra"));
        assert_eq!(defaults.effort.as_deref(), Some("low"));
        assert!(!config_path(&root).exists());

        // A customized Ask with no Explain mapping copies once on load while
        // preserving approval policy and OpenCode custom agent, and editing Ask
        // never changes Explain.
        let path = config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let raw = r#"{"roles":{"ask":"a"},"harness_profiles":{"a":{"harness":"opencode","model":"example/model","opencode_agent":"custom","approval_policy":"full_access"}}}"#;
        fs::write(&path, raw).unwrap();
        let copied = resolve();
        assert_eq!(copied.model.as_deref(), Some("example/model"));
        assert_eq!(copied.opencode_agent.as_deref(), Some("custom"));
        assert_eq!(copied.approval_policy, Some(ApprovalPolicy::FullAccess));
        assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        let config = load_validated_forgra_config(&root).unwrap();
        assert!(config.roles.contains_key(&HarnessRole::Explain));
        let explain_raw_before = profile_for_role_or_default(&config, HarnessRole::Explain);
        update_role_profile(&root, HarnessRole::WorkflowAsk, |p| {
            p.model = Some("changed/model".into());
        })
        .unwrap();
        let config = load_validated_forgra_config(&root).unwrap();
        assert!(config.roles.contains_key(&HarnessRole::Explain));
        assert_eq!(
            profile_for_role_or_default(&config, HarnessRole::Explain),
            explain_raw_before
        );
        assert_eq!(
            profile_for_role_or_default(&config, HarnessRole::WorkflowAsk)
                .model
                .as_deref(),
            Some("changed/model")
        );
        update_role_profile(&root, HarnessRole::Explain, |p| {
            p.effort = Some("low".into())
        })
        .unwrap();
        assert_eq!(resolve().effort.as_deref(), Some("low"));
        assert_eq!(resolve().model.as_deref(), Some("example/model"));
    }

    #[test]
    fn onboarding_explain_resets_customized_profile_and_splits_shared_profiles() {
        use HarnessRole::*;
        let catalog = HarnessCatalog::with_static_fallbacks();
        for &harness in HarnessKind::REAL_HARNESSES {
            for preset in ModelPreset::ALL {
                assert_eq!(
                    onboarding_selection(harness, preset, Explain),
                    onboarding_selection(harness, preset, WorkflowAsk),
                    "{harness:?} {preset:?}"
                );
                assert_eq!(
                    copilot_selection(&catalog, preset, Explain),
                    copilot_selection(&catalog, preset, WorkflowAsk),
                    "{harness:?} {preset:?}"
                );
            }
        }
        for primary in [
            HarnessKind::Codex,
            HarnessKind::Antigravity,
            HarnessKind::OpenCode,
        ] {
            let (_temp, root) = temp_utf8_dir();
            let path = config_path(&root);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let (explain_profile, plan_profile) = if primary == HarnessKind::OpenCode {
                (
                    json!({"harness":"opencode","model":"custom/explain","effort":"low","opencode_agent":"custom-explain-agent","approval_policy":"full_access"}),
                    json!({"harness":"opencode","model":"custom/plan","effort":"low","opencode_agent":"planner","approval_policy":"auto"}),
                )
            } else {
                (
                    json!({"harness":"codex","model":"custom/explain","effort":"low","codex_service_tier":"fast","codex_sandbox":"workspace_write","approval_policy":"full_access"}),
                    json!({"harness":"codex","model":"custom/plan","effort":"low","codex_service_tier":"fast","codex_sandbox":"workspace_write","approval_policy":"auto"}),
                )
            };
            fs::write(
                &path,
                serde_json::to_string_pretty(&json!({
                    "harness_profiles": {"explain_custom": explain_profile, "plan_custom": plan_profile},
                    "roles": {"explain": "explain_custom", "plan": "plan_custom"}
                }))
                .unwrap(),
            )
            .unwrap();
            apply_onboarding_config(
                &root,
                &[primary],
                primary,
                ModelPreset::Balance,
                ApprovalPolicy::FullAccess,
                None,
                None,
                None,
            )
            .unwrap();
            let config = load_validated_forgra_config(&root).unwrap();
            assert_eq!(
                config.roles.get(&Explain),
                Some(&"explain_custom".to_owned()),
                "{primary:?}"
            );
            let explain = profile_for_role(&config, Explain).unwrap();
            let (model, effort) =
                onboarding_selection(primary, ModelPreset::Balance, Explain).unwrap();
            let (ask_model, ask_effort) =
                onboarding_selection(primary, ModelPreset::Balance, WorkflowAsk).unwrap();
            assert_eq!(explain.harness, primary, "{primary:?}");
            assert_eq!(explain.model.as_deref(), Some(model));
            assert_eq!(explain.effort.as_deref(), Some(effort));
            assert_eq!(model, ask_model);
            assert_eq!(effort, ask_effort);
            assert!(explain.codex_service_tier.is_none(), "{primary:?}");
            assert_eq!(
                explain.approval_policy,
                Some(ApprovalPolicy::FullAccess),
                "{primary:?}"
            );
            if primary == HarnessKind::Codex {
                assert_eq!(
                    explain.codex_sandbox,
                    Some(CodexSandboxMode::WorkspaceWrite),
                    "{primary:?}"
                );
                assert!(explain.opencode_agent.is_none(), "{primary:?}");
            } else if primary == HarnessKind::OpenCode {
                assert!(explain.codex_sandbox.is_none(), "{primary:?}");
                assert_eq!(
                    explain.opencode_agent.as_deref(),
                    Some("custom-explain-agent"),
                    "{primary:?}"
                );
            } else {
                assert!(explain.codex_sandbox.is_none(), "{primary:?}");
                assert!(explain.opencode_agent.is_none(), "{primary:?}");
            }
            assert!(!Explain.read_only_role());
            let saved: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
            let explain_json = &saved["harness_profiles"][&config.roles[&Explain]];
            assert!(
                explain_json
                    .get("codex_service_tier")
                    .is_none_or(|value| value.is_null()),
                "codex_service_tier {primary:?}: {explain_json}"
            );
            assert_eq!(
                explain_json["approval_policy"],
                json!("full_access"),
                "{primary:?}: {explain_json}"
            );
            let plan = profile_for_role(&config, WorkflowPlan).unwrap();
            let classification = profile_for_role(&config, Classification).unwrap();
            assert_eq!(classification.harness, plan.harness, "{primary:?}");
            assert_eq!(classification.model, plan.model, "{primary:?}");
            assert_eq!(classification.effort, plan.effort, "{primary:?}");
            assert!(classification.approval_policy.is_none());
            assert!(classification.opencode_agent.is_none());
            assert!(classification.codex_sandbox.is_none());
            let names: BTreeSet<_> = onboarding_roles()
                .map(|info| config.roles[&info.role].clone())
                .collect();
            assert_eq!(names.len(), 18, "{primary:?}");
            assert!(config.roles.contains_key(&Explain), "{primary:?}");
        }
        // Shared with a role processed before Explain (Ask) and with a role
        // processed after Explain (Plan): each role is reset under its own
        // profile name and neither write overwrites the other profile.
        for (other, other_id) in [(WorkflowAsk, "ask"), (WorkflowPlan, "plan")] {
            let (_temp, root) = temp_utf8_dir();
            let path = config_path(&root);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(
                &path,
                serde_json::to_string_pretty(&json!({
                    "harness_profiles": {
                        "shared": {"harness":"codex","model":"custom/shared","effort":"low","codex_service_tier":"fast","codex_sandbox":"workspace_write","approval_policy":"full_access"}
                    },
                    "roles": {"explain": "shared", other_id: "shared"}
                }))
                .unwrap(),
            )
            .unwrap();
            apply_onboarding_config(
                &root,
                &[HarnessKind::Codex],
                HarnessKind::Codex,
                ModelPreset::Balance,
                ApprovalPolicy::FullAccess,
                None,
                None,
                None,
            )
            .unwrap();
            let config = load_validated_forgra_config(&root).unwrap();
            let explain_name = config.roles[&Explain].clone();
            let other_name = config.roles[&other].clone();
            assert_ne!(explain_name, other_name, "{other:?}");
            let explain = profile_for_role(&config, Explain).unwrap();
            let (model, effort) =
                onboarding_selection(HarnessKind::Codex, ModelPreset::Balance, Explain).unwrap();
            assert_eq!(explain.harness, HarnessKind::Codex);
            assert_eq!(explain.model.as_deref(), Some(model), "{other:?}");
            assert_eq!(explain.effort.as_deref(), Some(effort), "{other:?}");
            assert!(explain.codex_service_tier.is_none(), "{other:?}");
            assert_eq!(
                explain.codex_sandbox,
                Some(CodexSandboxMode::WorkspaceWrite),
                "{other:?}"
            );
            assert_eq!(
                explain.approval_policy,
                Some(ApprovalPolicy::FullAccess),
                "{other:?}"
            );
            assert!(explain.opencode_agent.is_none(), "{other:?}");
            let other_profile = profile_for_role(&config, other).unwrap();
            let (other_model, other_effort) =
                onboarding_selection(HarnessKind::Codex, ModelPreset::Balance, other).unwrap();
            assert_eq!(
                other_profile.model.as_deref(),
                Some(other_model),
                "{other:?}"
            );
            assert_eq!(
                other_profile.effort.as_deref(),
                Some(other_effort),
                "{other:?}"
            );
            assert_eq!(
                other_profile.approval_policy,
                Some(ApprovalPolicy::FullAccess),
                "{other:?}"
            );
            // The other writable role keeps Speed from the shared profile;
            // Explain alone had it cleared, and its profile was not overwritten.
            assert!(other_profile.codex_service_tier.is_some(), "{other:?}");
            let saved: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
            assert_eq!(
                saved["harness_profiles"][&explain_name]["codex_service_tier"],
                serde_json::Value::Null,
                "{other:?} {saved}"
            );
            assert_eq!(
                saved["harness_profiles"][&other_name]["approval_policy"],
                json!("full_access"),
                "{other:?} {saved}"
            );
            let names: BTreeSet<_> = onboarding_roles()
                .map(|info| config.roles[&info.role].clone())
                .collect();
            assert_eq!(names.len(), 18, "{other:?}");
            let classification = profile_for_role(&config, Classification).unwrap();
            let plan = profile_for_role(&config, WorkflowPlan).unwrap();
            assert_eq!(classification.model, plan.model, "{other:?}");
            assert!(classification.approval_policy.is_none(), "{other:?}");
        }
        // Unmapped Explain allocates a fresh name past unrelated collisions
        // and is written explicitly by Apply.
        {
            let (_temp, root) = temp_utf8_dir();
            let path = config_path(&root);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let unrelated = json!({"harness":"codex","model":"keep/model","effort":"high"});
            fs::write(
                &path,
                serde_json::to_string_pretty(&json!({
                    "harness_profiles": {
                        "explain": unrelated.clone(),
                        "explain_1": unrelated.clone(),
                        "ask_custom": {"harness":"codex","model":"custom/ask","effort":"low","codex_service_tier":"fast"}
                    },
                    "roles": {"ask": "ask_custom"}
                }))
                .unwrap(),
            )
            .unwrap();
            apply_onboarding_config(
                &root,
                &[HarnessKind::Codex],
                HarnessKind::Codex,
                ModelPreset::Balance,
                ApprovalPolicy::Auto,
                None,
                None,
                None,
            )
            .unwrap();
            let config = load_validated_forgra_config(&root).unwrap();
            assert_eq!(config.roles[&Explain], "explain_2");
            let saved: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
            assert_eq!(saved["roles"]["explain"], "explain_2");
            assert_eq!(saved["harness_profiles"]["explain"], unrelated);
            assert_eq!(saved["harness_profiles"]["explain_1"], unrelated);
            let explain = profile_for_role(&config, Explain).unwrap();
            let (model, effort) =
                onboarding_selection(HarnessKind::Codex, ModelPreset::Balance, Explain).unwrap();
            assert_eq!(explain.model.as_deref(), Some(model));
            assert_eq!(explain.effort.as_deref(), Some(effort));
            assert!(explain.codex_service_tier.is_none());
            assert_eq!(explain.approval_policy, Some(ApprovalPolicy::Auto));
            let names: BTreeSet<_> = onboarding_roles()
                .map(|info| config.roles[&info.role].clone())
                .collect();
            assert_eq!(names.len(), 18);
        }
    }

    #[test]
    fn onboarding_clears_remembered_opencode_for_all_onboarding_roles() {
        for primary in [
            HarnessKind::Codex,
            HarnessKind::Antigravity,
            HarnessKind::OpenCode,
        ] {
            for legacy in [false, true] {
                let (_temp, root) = temp_utf8_dir();
                let path = config_path(&root);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                let mut remembered = serde_json::Map::new();
                for info in onboarding_roles() {
                    remembered.insert(
                        info.id.to_owned(),
                        json!({"model": format!("old/{}", info.id), "effort": "low"}),
                    );
                }
                if legacy {
                    remembered.insert(
                        "implement".to_owned(),
                        json!({"model": "legacy/implement", "effort": "high"}),
                    );
                }
                fs::write(
                    &path,
                    serde_json::to_string_pretty(&json!({"remembered_opencode": remembered}))
                        .unwrap(),
                )
                .unwrap();
                apply_onboarding_config(
                    &root,
                    &[primary],
                    primary,
                    ModelPreset::Balance,
                    ApprovalPolicy::Auto,
                    None,
                    None,
                    None,
                )
                .unwrap();
                let saved: serde_json::Value =
                    serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
                if legacy {
                    let remaining = saved["remembered_opencode"].as_object().unwrap();
                    assert_eq!(remaining.len(), 1, "{primary:?} {saved}");
                    assert_eq!(
                        remaining["implement"],
                        json!({"model": "legacy/implement", "effort": "high"}),
                        "{primary:?} {saved}"
                    );
                } else {
                    assert!(
                        saved.get("remembered_opencode").is_none(),
                        "{primary:?} {saved}"
                    );
                }
                let config = load_validated_forgra_config(&root).unwrap();
                for info in onboarding_roles() {
                    assert!(
                        !config.remembered_opencode.contains_key(&info.role),
                        "{} {primary:?}",
                        info.id
                    );
                }
            }
        }
    }

    #[test]
    fn classification_resolves_unexpanded_plan_without_permissions() {
        use HarnessRole::*;
        let mut config = ForgraConfig::default();
        let mut plan = default_profile_for_role(WorkflowPlan);
        plan.harness = HarnessKind::OpenCode;
        plan.model = Some("provider/model".into());
        plan.opencode_agent = Some("custom".into());
        plan.approval_policy = Some(ApprovalPolicy::FullAccess);
        config.roles.insert(WorkflowPlan, "custom".into());
        config
            .harness_profiles
            .insert("custom".into(), plan.clone());
        clear_read_only_permissions(&mut plan);
        assert_eq!(profile_for_role_or_default(&config, Classification), plan);
    }

    #[test]
    fn classification_first_write_is_atomic_and_preserves_shared_permissions() {
        use HarnessRole::*;
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let raw = r#"{"roles":{"plan":"shared","classification":"shared"},"harness_profiles":{"shared":{"harness":"opencode","opencode_agent":"custom","approval_policy":"full_access"}}}"#;
        fs::write(&path, raw).unwrap();
        let before = load_validated_forgra_config(&root).unwrap();
        assert_ne!(before.roles[&WorkflowPlan], before.roles[&Classification]);
        let copy = profile_for_role(&before, Classification).unwrap();
        assert!(copy.opencode_agent.is_none() && copy.approval_policy.is_none());
        {
            let _fault = crate::artifacts::set_before_persist_fault_hook(|_| {
                bail!("injected write failure")
            });
            assert!(
                update_role_profile(&root, WorkflowPlan, |p| p.model = Some("new".into())).is_err()
            );
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        update_role_profile(&root, Classification, |p| {
            p.approval_policy = Some(ApprovalPolicy::FullAccess);
            p.opencode_agent = Some("injected".into());
        })
        .unwrap();
        let after = load_validated_forgra_config(&root).unwrap();
        assert_eq!(
            after.harness_profiles["shared"],
            before.harness_profiles["shared"]
        );
        assert_eq!(profile_for_role(&after, Classification), Some(copy));
    }

    #[test]
    fn classification_copies_raw_plan_before_first_role_write() {
        use HarnessRole::*;
        for first in [WorkflowPlan, Classification, Git, Explain] {
            let (_temp, root) = temp_utf8_dir();
            let path = config_path(&root);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let raw = r#"{"roles":{"plan":"a"},"harness_profiles":{"a":{"harness":"codex","model":"before","approval_policy":"full_access","codex_service_tier":"fast"},"classification":{"harness":"agy"}}}"#;
            fs::write(&path, raw).unwrap();
            let config = load_validated_forgra_config(&root).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), raw);
            assert_eq!(config.roles[&Classification], "classification_1");
            update_role_profile(&root, first, |p| p.model = Some("edited".into())).unwrap();
            let config = load_validated_forgra_config(&root).unwrap();
            for role in [Classification, WorkflowPlan] {
                let profile = profile_for_role(&config, role).unwrap();
                assert_eq!(
                    profile.model.as_deref(),
                    Some(if first == role { "edited" } else { "before" })
                );
                assert_eq!(profile.effort, None);
                assert!(profile.codex_service_tier.is_some());
                assert_eq!(profile.approval_policy.is_some(), role == WorkflowPlan);
            }
        }
    }

    #[test]
    fn copied_roles_copy_once_on_load_and_persist_independently_on_first_edit() {
        use HarnessRole::*;
        // UiPreview <- ImplementMedium via legacy roles.implement, with an
        // unrelated profile already occupying the `ui_preview` name.
        {
            let (_temp, root) = temp_utf8_dir();
            let path = config_path(&root);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let raw = r#"{"roles":{"implement":"impl"},"harness_profiles":{"impl":{"harness":"codex","model":"m-impl","effort":"medium","codex_service_tier":"fast","codex_sandbox":"workspace_write","approval_policy":"full_access"},"ui_preview":{"harness":"agy","model":"untouched"}}}"#;
            fs::write(&path, raw).unwrap();
            let before = load_validated_forgra_config(&root).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), raw);
            assert_eq!(before.roles[&UiPreview], "ui_preview_1");
            let preview = profile_for_role(&before, UiPreview).unwrap();
            assert_eq!(preview.model.as_deref(), Some("m-impl"));
            assert_eq!(preview.effort.as_deref(), Some("medium"));
            assert_eq!(preview.approval_policy, Some(ApprovalPolicy::FullAccess));
            assert_eq!(
                preview.codex_sandbox,
                Some(CodexSandboxMode::WorkspaceWrite)
            );
            assert_eq!(
                before.harness_profiles["ui_preview"].model.as_deref(),
                Some("untouched")
            );
            update_role_profile(&root, ImplementMedium, |p| {
                p.model = Some("m-edited".into());
            })
            .unwrap();
            let after = load_validated_forgra_config(&root).unwrap();
            assert_eq!(
                profile_for_role(&after, UiPreview)
                    .unwrap()
                    .model
                    .as_deref(),
                Some("m-impl")
            );
            assert_eq!(
                profile_for_role(&after, UiPreview).unwrap().approval_policy,
                Some(ApprovalPolicy::FullAccess)
            );
            assert_eq!(
                profile_for_role(&after, ImplementMedium)
                    .unwrap()
                    .model
                    .as_deref(),
                Some("m-edited")
            );
            assert_eq!(
                after.harness_profiles["ui_preview"].model.as_deref(),
                Some("untouched")
            );
        }
        // UiPreview <- direct ImplementMedium (OpenCode) preserves writable
        // opencode_agent and approval_policy when ImplementMedium is edited first.
        {
            let (_temp, root) = temp_utf8_dir();
            let path = config_path(&root);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let raw = r#"{"roles":{"implement_medium":"impl_oc"},"harness_profiles":{"impl_oc":{"harness":"opencode","model":"oc/impl","effort":"high","opencode_agent":"builder","approval_policy":"full_access"}}}"#;
            fs::write(&path, raw).unwrap();
            let before = load_validated_forgra_config(&root).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), raw);
            let preview_before = profile_for_role(&before, UiPreview).unwrap().clone();
            assert_eq!(preview_before.harness, HarnessKind::OpenCode);
            assert_eq!(preview_before.model.as_deref(), Some("oc/impl"));
            assert_eq!(preview_before.opencode_agent.as_deref(), Some("builder"));
            assert_eq!(
                preview_before.approval_policy,
                Some(ApprovalPolicy::FullAccess)
            );
            update_role_profile(&root, ImplementMedium, |p| {
                p.model = Some("oc/changed".into());
                p.opencode_agent = Some("other".into());
            })
            .unwrap();
            let after = load_validated_forgra_config(&root).unwrap();
            assert_eq!(
                profile_for_role(&after, UiPreview).unwrap(),
                &preview_before
            );
            assert_eq!(
                profile_for_role(&after, ImplementMedium)
                    .unwrap()
                    .model
                    .as_deref(),
                Some("oc/changed")
            );
        }
        // Plan -> Classification -> Labeling chain: editing Plan first persists
        // both Classification and Labeling at Plan's pre-edit profile with
        // read-only permissions stripped and avoids colliding with unrelated
        // profiles named `explain` or `labeling`.
        {
            let (_temp, root) = temp_utf8_dir();
            let path = config_path(&root);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let raw = r#"{"roles":{"plan":"planp","ask":"askp"},"harness_profiles":{"planp":{"harness":"codex","model":"plan-before","effort":"high","codex_service_tier":"fast","approval_policy":"full_access","codex_sandbox":"danger_full_access"},"askp":{"harness":"codex","model":"ask-before"},"explain":{"harness":"agy","model":"untouched-explain"},"labeling":{"harness":"agy","model":"untouched-labeling"}}}"#;
            fs::write(&path, raw).unwrap();
            let before = load_validated_forgra_config(&root).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), raw);
            assert_eq!(before.roles[&Explain], "explain_1");
            assert_eq!(before.roles[&Labeling], "labeling_1");
            let labeling_before = profile_for_role(&before, Labeling).unwrap().clone();
            assert_eq!(labeling_before.model.as_deref(), Some("plan-before"));
            assert!(labeling_before.approval_policy.is_none());
            assert!(labeling_before.codex_sandbox.is_none());
            update_role_profile(&root, WorkflowPlan, |p| {
                p.model = Some("plan-after".into());
            })
            .unwrap();
            let after = load_validated_forgra_config(&root).unwrap();
            assert_eq!(
                profile_for_role(&after, Classification),
                Some(&labeling_before)
            );
            assert_eq!(profile_for_role(&after, Labeling), Some(&labeling_before));
            assert_eq!(
                profile_for_role(&after, WorkflowPlan)
                    .unwrap()
                    .model
                    .as_deref(),
                Some("plan-after")
            );
            assert_eq!(
                after.harness_profiles["explain"].model.as_deref(),
                Some("untouched-explain")
            );
            assert_eq!(
                after.harness_profiles["labeling"].model.as_deref(),
                Some("untouched-labeling")
            );
        }
        // Sharing a profile solely with legacy `fast` still splits Explain and
        // UiPreview off so the legacy profile stays untouched.
        {
            let (_temp, root) = temp_utf8_dir();
            let path = config_path(&root);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let raw = r#"{"roles":{"explain":"fast_p","fast":"fast_p"},"harness_profiles":{"fast_p":{"harness":"codex","model":"fast-m","approval_policy":"full_access"}}}"#;
            fs::write(&path, raw).unwrap();
            let before = load_validated_forgra_config(&root).unwrap();
            assert_eq!(before.roles[&Explain], "explain");
            let explain = profile_for_role(&before, Explain).unwrap();
            assert_eq!(explain.approval_policy, Some(ApprovalPolicy::FullAccess));
            assert_eq!(
                before.harness_profiles["fast_p"].approval_policy,
                Some(ApprovalPolicy::FullAccess)
            );
            let raw_ui = r#"{"roles":{"ui_preview":"fast_p","fast":"fast_p"},"harness_profiles":{"fast_p":{"harness":"codex","model":"fast-m","approval_policy":"full_access"}}}"#;
            fs::write(&path, raw_ui).unwrap();
            let before_ui = load_validated_forgra_config(&root).unwrap();
            assert_eq!(before_ui.roles[&UiPreview], "ui_preview");
            let preview = profile_for_role(&before_ui, UiPreview).unwrap();
            assert_eq!(preview.approval_policy, Some(ApprovalPolicy::FullAccess));
            update_role_profile(&root, UiPreview, |p| {
                p.model = Some("preview-edited".into());
            })
            .unwrap();
            let after_ui = load_validated_forgra_config(&root).unwrap();
            assert_eq!(
                after_ui.harness_profiles["fast_p"].model.as_deref(),
                Some("fast-m")
            );
        }
        // Explain <- Ask with a shared profile split off and legacy `fast`
        // pinning the shared name; Labeling <- Classification on first edit.
        {
            let (_temp, root) = temp_utf8_dir();
            let path = config_path(&root);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let raw = r#"{"roles":{"ask":"shared","explain":"shared","plan":"planp","classification":"classp","fast":"shared"},"harness_profiles":{"shared":{"harness":"opencode","model":"shared/model","effort":"low","opencode_agent":"custom","approval_policy":"full_access"},"planp":{"harness":"codex","model":"plan-model"},"classp":{"harness":"codex","model":"class-model","effort":"medium","codex_service_tier":"fast","approval_policy":"full_access","codex_sandbox":"danger_full_access"}}}"#;
            fs::write(&path, raw).unwrap();
            let before = load_validated_forgra_config(&root).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), raw);
            assert_eq!(before.legacy_fast_profile.as_deref(), Some("shared"));
            assert_ne!(before.roles[&Explain], before.roles[&WorkflowAsk]);
            let explain = profile_for_role(&before, Explain).unwrap();
            assert_eq!(explain.model.as_deref(), Some("shared/model"));
            assert_eq!(explain.opencode_agent.as_deref(), Some("custom"));
            assert_eq!(explain.approval_policy, Some(ApprovalPolicy::FullAccess));
            assert_eq!(
                before.harness_profiles["shared"].opencode_agent.as_deref(),
                Some("custom")
            );
            let labeling_before = profile_for_role(&before, Labeling).unwrap().clone();
            assert_eq!(labeling_before.model.as_deref(), Some("class-model"));
            assert!(labeling_before.approval_policy.is_none());
            assert!(labeling_before.codex_sandbox.is_none());
            assert!(before.roles.contains_key(&Labeling));
            // Editing Classification first persists Labeling at its pre-edit copy.
            update_role_profile(&root, Classification, |p| {
                p.model = Some("class-edited".into());
            })
            .unwrap();
            let after = load_validated_forgra_config(&root).unwrap();
            assert_eq!(
                profile_for_role(&after, Labeling).unwrap().clone(),
                labeling_before
            );
            assert_eq!(
                profile_for_role(&after, Classification)
                    .unwrap()
                    .model
                    .as_deref(),
                Some("class-edited")
            );
            assert_eq!(
                profile_for_role(&after, Explain).unwrap().model.as_deref(),
                Some("shared/model")
            );
        }
        // Reading missing roles and a missing file never writes to disk.
        {
            let (_temp, root) = temp_utf8_dir();
            let path = config_path(&root);
            let (config, warning) = load_forgra_config(&root);
            assert!(warning.is_none());
            assert_eq!(config, ForgraConfig::default());
            assert!(!path.exists());
            let parsed = parse_forgra_config("{}").unwrap();
            for role in [Classification, Explain, UiPreview, Labeling] {
                assert!(parsed.roles.contains_key(&role), "{role:?}");
            }
        }
    }

    #[test]
    fn harness_role_metadata_drives_ids_and_defaults() {
        assert_eq!(
            HARNESS_ROLE_INFOS.map(|info| info.id),
            [
                "git",
                "git_conflict_resolution",
                "ask",
                "explain",
                "ui_preview",
                "plan",
                "classification",
                "labeling",
                "replan",
                "refactor",
                "implement_xhigh",
                "implement_high",
                "implement_medium",
                "implement_low",
                "review_xhigh",
                "review_high",
                "review_medium",
                "review_low",
            ]
        );
        for info in HARNESS_ROLE_INFOS {
            assert_eq!(role_id(info.role), info.id);
            assert_eq!(parse_harness_role(info.id).unwrap(), info.role);
            assert_eq!(
                default_profile_for_role(info.role).harness,
                info.default_harness
            );
        }
    }

    #[test]
    fn difficulty_preserves_implicit_high_defaults_on_first_role_save() {
        let plan_only = r#"{
            "roles":{"plan":"plan"},
            "harness_profiles":{"plan":{"harness":"codex","effort":"low"}}
        }"#;
        for (_, [xhigh, high, ..]) in DIFFICULTY_ROLES {
            for existing in [Some(plan_only), None] {
                let (_temp, root) = temp_utf8_dir();
                let path = config_path(&root);
                if let Some(raw) = existing {
                    fs::create_dir_all(path.parent().unwrap()).unwrap();
                    fs::write(&path, raw).unwrap();
                }
                let before = load_validated_forgra_config(&root).unwrap();
                let original = profile_for_role_or_default(&before, high);
                if let Some(raw) = existing {
                    assert_eq!(fs::read_to_string(&path).unwrap(), raw);
                    assert_eq!(profile_for_role(&before, xhigh), Some(&original));
                }
                update_role_profile(&root, high, |p| p.effort = Some("low".into())).unwrap();
                let after = load_validated_forgra_config(&root).unwrap();
                assert_eq!(profile_for_role(&after, xhigh), Some(&original));
                assert_eq!(
                    profile_for_role(&after, high).unwrap().effort.as_deref(),
                    Some("low")
                );
                let saved: serde_json::Value =
                    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
                assert_eq!(saved["roles"][role_id(xhigh)], after.roles[&xhigh]);
            }
        }
    }

    #[test]
    fn difficulty_expands_resolved_high_before_edit_without_name_collisions() {
        use HarnessRole::*;
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let raw = r#"{
            "roles":{"implement":"generic","implement_high":"picked","review_high":"generic","review_xhigh":"custom"},
            "harness_profiles":{
                "generic":{"harness":"codex"},
                "picked":{"harness":"opencode","model":"provider/model","effort":"max","opencode_agent":"agent"},
                "implement_xhigh":{"harness":"codex","model":"untouched"},
                "custom":{"harness":"antigravity","model":"custom"}
            },
            "remembered_opencode":{"review_high":{"model":"provider/saved","effort":"low"}}
        }"#;
        fs::write(&path, raw).unwrap();
        let before = load_validated_forgra_config(&root).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        assert_eq!(before.roles[&ImplementXHigh], "implement_xhigh_1");
        assert_eq!(before.roles[&ReviewXHigh], "custom");
        update_role_profile(&root, ImplementHigh, |p| p.effort = Some("low".into())).unwrap();
        let after = load_validated_forgra_config(&root).unwrap();
        assert_eq!(
            profile_for_role(&before, ImplementHigh),
            profile_for_role(&after, ImplementXHigh)
        );
        assert_eq!(
            after.harness_profiles["implement_xhigh"].model.as_deref(),
            Some("untouched")
        );
        assert_eq!(
            after.remembered_opencode[&ReviewHigh].model,
            "provider/saved"
        );
        assert_eq!(
            serde_json::to_value(ImplementXHigh).unwrap(),
            "implement_xhigh"
        );
        assert_eq!(serde_json::to_value(ReviewXHigh).unwrap(), "review_xhigh");
    }

    #[test]
    fn difficulty_defaults_and_legacy_expansion_are_independent() {
        use HarnessRole::*;
        let catalog = HarnessCatalog::default();
        for (_, family) in DIFFICULTY_ROLES {
            for role in family {
                let profile = effective_profile_for_role(&ForgraConfig::default(), &catalog, role);
                assert_eq!(profile.harness, HarnessKind::Codex);
                assert_eq!(profile.model.as_deref(), Some("gpt-6.3-astra"));
                assert_eq!(
                    profile.effort.as_deref(),
                    Some(match role {
                        ImplementXHigh | ReviewXHigh => "high",
                        ImplementHigh | ReviewHigh => "medium",
                        ImplementMedium | ReviewMedium | ImplementLow | ReviewLow => "low",
                        _ => unreachable!(),
                    })
                );
                assert_eq!(
                    catalog
                        .selectable_models_for_harness(HarnessKind::Codex, Some(role))
                        .len(),
                    3
                );
            }
        }
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let raw = r#"{
            "roles":{"implement":"legacy","review":"legacy","implement_low":"special"},
            "harness_profiles":{
                "legacy":{"harness":"codex","codex_sandbox":"workspace_write","approval_policy":"auto"},
                "special":{"harness":"antigravity","model":"custom"},
                "review_low":{"harness":"codex","model":"unrelated"}
            }
        }"#;
        fs::write(&path, raw).unwrap();
        let before = load_validated_forgra_config(&root).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        assert_eq!(before.roles.len(), 12);
        assert_eq!(
            profile_for_role(&before, ImplementLow).unwrap().harness,
            HarnessKind::Antigravity
        );
        assert_eq!(
            effective_profile_for_role(&before, &catalog, ImplementMedium)
                .effort
                .as_deref(),
            Some("low")
        );
        update_role_profile(&root, ReviewMedium, |p| p.effort = Some("low".into())).unwrap();
        let saved: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        assert!(
            saved["roles"].get("implement").is_none() && saved["roles"].get("review").is_none()
        );
        let after = load_validated_forgra_config(&root).unwrap();
        assert_eq!(after.roles, before.roles);
        assert_eq!(
            after.harness_profiles["review_low"].model.as_deref(),
            Some("unrelated")
        );
        for role in [
            ImplementHigh,
            ImplementMedium,
            ReviewHigh,
            ReviewMedium,
            ReviewLow,
        ] {
            let profile = profile_for_role(&after, role).unwrap();
            assert_eq!(
                profile.codex_sandbox,
                Some(CodexSandboxMode::WorkspaceWrite)
            );
            assert_eq!(profile.approval_policy, Some(ApprovalPolicy::Auto));
            assert_eq!(
                profile.effort.as_deref(),
                (role == ReviewMedium).then_some("low")
            );
        }
    }

    #[test]
    fn default_roles_preserve_built_in_harnesses() {
        let ask = default_profile_for_role(HarnessRole::WorkflowAsk);
        assert_eq!(ask.harness, HarnessKind::Codex);
        assert_eq!(ask.approval_policy, Some(ApprovalPolicy::Auto));
        assert_eq!(
            codex_default_effort_for_role(HarnessRole::WorkflowAsk),
            "xhigh"
        );
        assert_eq!(
            default_profile_for_role(HarnessRole::WorkflowPlan).harness,
            HarnessKind::Codex
        );
        assert_eq!(
            default_profile_for_role(HarnessRole::WorkflowReview).harness,
            HarnessKind::Codex
        );
    }

    #[test]
    fn harness_options_trim_empty_model_and_effort_values() {
        let profile = HarnessProfile {
            opencode_agent: None,
            harness: HarnessKind::Codex,
            model: Some("   ".to_owned()),
            effort: Some(" high ".to_owned()),
            codex_service_tier: None,
            codex_sandbox: None,
            approval_policy: None,
        };

        let options = profile.harness_options();

        assert_eq!(options.model, None);
        assert_eq!(options.effort.as_deref(), Some("high"));
        assert_eq!(options.codex_sandbox, None);
    }

    #[test]
    fn codex_speed_round_trips_and_legacy_override_is_explicit_standard() {
        for speed in CodexServiceTier::ALL {
            let value = serde_json::to_value(speed).unwrap();
            assert_eq!(value, speed.requested_label());
            assert_eq!(
                serde_json::from_value::<CodexServiceTier>(value).unwrap(),
                speed
            );
        }
        let legacy: crate::task_options::StepHarnessOverride =
            serde_json::from_str(r#"{"codex_service_tier":"codex-default"}"#).unwrap();
        assert_eq!(legacy.codex_service_tier, Some(CodexServiceTier::Standard));
        assert_eq!(
            serde_json::to_value(legacy).unwrap()["codex_service_tier"],
            "standard"
        );
    }

    #[test]
    fn codex_service_tier_parses_and_maps_to_harness_options() {
        let config = parse_forgra_config(
            r#"{
                "harness_profiles": {
                    "fast": {
                        "harness": "codex",
                        "codex_service_tier": "fast"
                    }
                },
                "roles": {"plan": "fast"}
            }"#,
        )
        .unwrap();
        let profile = profile_for_role(&config, HarnessRole::WorkflowPlan).unwrap();

        assert_eq!(profile.codex_service_tier, Some(CodexServiceTier::Fast));
        assert_eq!(
            profile.harness_options().codex_service_tier,
            Some(crate::harness_adapters::CodexServiceTierOverride::Fast)
        );
    }

    #[test]
    fn codex_service_tier_is_rejected_for_non_codex_profile() {
        let error = parse_forgra_config(
            r#"{
                "harness_profiles": {
                    "wrong": {
                        "harness": "antigravity",
                        "codex_service_tier": "fast"
                    }
                }
            }"#,
        )
        .unwrap_err();

        assert!(
            error
                .to_string()
                .contains("codex_service_tier is only valid for codex profiles"),
            "{error:#}"
        );
    }

    #[test]
    fn harness_profile_service_tier_is_optional() {
        let profile: HarnessProfile = serde_json::from_value(serde_json::json!({
            "harness": "codex",
            "model": null,
            "effort": null,
            "codex_sandbox": null,
            "approval_policy": null
        }))
        .unwrap();

        assert_eq!(profile.codex_service_tier, None);
    }

    #[test]
    fn default_model_and_effort_sentinels_are_rejected_without_rewrite() {
        for (field, value) in [("model", "default"), ("effort", " DEFAULT ")] {
            let text = serde_json::json!({
                "harness_profiles": {
                    "current": {
                        "harness": "codex",
                        field: value
                    }
                },
                "roles": { "git": "current" }
            })
            .to_string();
            let error = parse_forgra_config(&text).unwrap_err();
            let error = format!("{error:#}");
            assert!(error.contains("removed 'default' sentinel"), "{error}");
            assert!(error.contains(field), "{error}");
        }

        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let before = r#"{"harness_profiles":{"current":{"harness":"codex","model":"default"}},"roles":{"git":"current"}}"#;
        fs::write(&path, before).unwrap();

        let error = update_role_profile(&root, HarnessRole::Git, |profile| {
            profile.effort = Some("high".to_owned());
        })
        .unwrap_err();
        assert!(format!("{error:#}").contains("removed 'default' sentinel"));
        assert_eq!(fs::read_to_string(path).unwrap(), before);
    }

    #[test]
    fn parses_approval_policy_and_codex_sandbox_profile_values() {
        let config = parse_forgra_config(
            r#"{
                "harness_profiles": {
                    "ask": { "harness": "codex", "approval_policy": "ask_user" },
                    "auto": { "harness": "codex", "approval_policy": "auto" },
                    "full": { "harness": "codex", "approval_policy": "full_access" },
                    "agy": { "harness": "agy", "approval_policy": "ask_user" },
                    "sandboxed": { "harness": "codex", "codex_sandbox": "danger_full_access" },
                    "defaulted": { "harness": "codex" }
                }
            }"#,
        )
        .unwrap();

        assert_eq!(
            config.harness_profiles["ask"].approval_policy,
            Some(ApprovalPolicy::Auto)
        );
        assert_eq!(
            config.harness_profiles["auto"].approval_policy,
            Some(ApprovalPolicy::Auto)
        );
        assert_eq!(
            config.harness_profiles["full"].approval_policy,
            Some(ApprovalPolicy::FullAccess)
        );
        assert_eq!(
            config.harness_profiles["agy"].harness,
            HarnessKind::Antigravity
        );
        assert_eq!(
            config.harness_profiles["agy"].approval_policy,
            Some(ApprovalPolicy::Auto)
        );
        assert_eq!(
            config.harness_profiles["sandboxed"].codex_sandbox,
            Some(CodexSandboxMode::DangerFullAccess)
        );
        assert_eq!(config.harness_profiles["defaulted"].approval_policy, None);
    }

    #[test]
    fn rejects_invalid_approval_policy_values_and_unsupported_profile_fields() {
        let invalid_value = parse_forgra_config(
            r#"{"harness_profiles":{"bad":{"harness":"codex","approval_policy":"none"}}}"#,
        )
        .unwrap_err()
        .to_string();
        assert!(invalid_value.contains("unknown variant"));
        assert!(invalid_value.contains("ask_user"));

        let non_codex_sandbox = parse_forgra_config(
            r#"{"harness_profiles":{"bad":{"harness":"antigravity","codex_sandbox":"danger_full_access"}}}"#,
        )
        .unwrap_err()
        .to_string();
        assert!(non_codex_sandbox.contains("codex_sandbox"));
        assert!(non_codex_sandbox.contains("only valid for codex profiles"));
    }

    #[test]
    fn profile_for_role_or_default_falls_back_when_role_is_unconfigured() {
        let config = ForgraConfig::default();

        let profile = profile_for_role_or_default(&config, HarnessRole::WorkflowImplement);

        assert_eq!(profile.harness, HarnessKind::Codex);
        assert!(profile.model.is_none());
        assert!(profile.effort.is_none());
        assert!(profile.codex_sandbox.is_none());
        assert!(profile.approval_policy.is_none());

        let config = parse_forgra_config(
            r#"{
                "harness_profiles": {
                    "configured_plan": {
                        "harness": "antigravity",
                        "model": "plan-model",
                        "effort": "high"
                    }
                },
                "roles": { "plan": "configured_plan" }
            }"#,
        )
        .unwrap();
        let ask = profile_for_role_or_default(&config, HarnessRole::WorkflowAsk);
        assert_eq!(ask.harness, HarnessKind::Codex);
        assert_eq!(ask.model, None);
        assert_eq!(ask.effort, None);
        assert_eq!(ask.approval_policy, Some(ApprovalPolicy::Auto));
    }

    #[test]
    fn effective_profiles_fill_missing_codex_defaults_by_role() {
        let config = ForgraConfig::default();
        let catalog = HarnessCatalog::with_static_fallbacks();

        assert_effective_role(
            &config,
            &catalog,
            HarnessRole::Git,
            Some("gpt-6.3-astra"),
            Some("low"),
        );
        assert_effective_role(
            &config,
            &catalog,
            HarnessRole::ConflictResolution,
            Some("gpt-6.3-astra"),
            Some("high"),
        );
        assert_effective_role(
            &config,
            &catalog,
            HarnessRole::WorkflowAsk,
            Some("gpt-6.3-astra"),
            Some("low"),
        );
        assert_effective_role(
            &config,
            &catalog,
            HarnessRole::WorkflowPlan,
            Some("gpt-6.3-astra"),
            Some("high"),
        );
        assert_effective_role(
            &config,
            &catalog,
            HarnessRole::WorkflowImplement,
            Some("gpt-6.3-astra"),
            Some("low"),
        );
        assert_effective_role(
            &config,
            &catalog,
            HarnessRole::WorkflowReview,
            Some("gpt-6.3-astra"),
            Some("medium"),
        );
    }

    #[test]
    fn codex_role_effort_helpers_keep_non_codex_defaults_unchanged() {
        assert_eq!(
            codex_default_effort_for_role(HarnessRole::WorkflowAsk),
            "xhigh"
        );
        assert_eq!(
            codex_default_effort_for_role(HarnessRole::WorkflowPlan),
            "xhigh"
        );
        assert_eq!(
            codex_default_effort_for_role(HarnessRole::WorkflowReview),
            "high"
        );
        assert_eq!(
            codex_default_effort_for_role(HarnessRole::WorkflowImplement),
            "medium"
        );
        assert_eq!(codex_default_effort_for_role(HarnessRole::Git), "high");
        assert_eq!(
            codex_default_effort_for_role(HarnessRole::ConflictResolution),
            "xhigh"
        );
        assert_eq!(
            default_effort_for_harness_role(HarnessKind::Antigravity, HarnessRole::WorkflowPlan),
            "medium"
        );
    }

    #[test]
    fn effective_profile_uses_catalog_codex_default_when_preferred_is_absent() {
        let config = ForgraConfig::default();
        let catalog = HarnessCatalog {
            harnesses: BTreeMap::from([(
                HarnessKind::Codex,
                HarnessCatalogEntry {
                    models: vec![HarnessModel {
                        value: "gpt-5.4".to_owned(),
                        display: Some("GPT-5.4".to_owned()),
                        is_default: true,
                        context_window_tokens: None,
                        input_modalities: None,
                        efforts: vec!["low".to_owned(), "medium".to_owned()],
                        default_effort: Some("low".to_owned()),
                        codex_fast: crate::harness_catalog::CodexFastCapability::Unknown,
                        codex_ultrafast: crate::harness_catalog::CodexFastCapability::Unknown,
                    }],
                    fallback_efforts: vec!["low".to_owned(), "medium".to_owned()],
                    ..Default::default()
                },
            )]),
        };

        let profile = effective_profile_for_role(&config, &catalog, HarnessRole::Git);

        assert_eq!(profile.model.as_deref(), Some("gpt-6.3-astra"));
        assert_eq!(profile.effort.as_deref(), Some("low"));
    }

    #[test]
    fn retired_settings_survive_unrelated_profile_edits() {
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        update_role_profile(&root, HarnessRole::WorkflowPlan, |_| {}).unwrap();
        let read = || {
            serde_json::from_str::<serde_json::Value>(&fs::read_to_string(&path).unwrap()).unwrap()
        };
        let fresh = read();
        assert!(fresh.get("implement_eta").is_none());
        assert!(fresh["roles"].get("fast").is_none());
        let mut old = fresh;
        old["implement_eta"] = serde_json::json!({"enabled": true});
        old["roles"]["git"] = "fast".into();
        old["roles"]["fast"] = "fast".into();
        old["harness_profiles"]["fast"] = serde_json::json!({"harness":"codex","effort":"high"});
        fs::write(&path, old.to_string()).unwrap();
        update_role_profile(&root, HarnessRole::WorkflowReview, |_| {}).unwrap();
        let saved = read();
        assert_eq!(saved["implement_eta"], old["implement_eta"]);
        assert_eq!(saved["roles"]["fast"], old["roles"]["fast"]);
        assert_eq!(
            saved["harness_profiles"]["fast"],
            old["harness_profiles"]["fast"]
        );
        let config = load_validated_forgra_config(&root).unwrap();
        assert_eq!(config.roles[&HarnessRole::Git], "fast");
        assert!(!config.roles.contains_key(&HarnessRole::Fast));
        assert!(parse_harness_role("fast").is_err());
    }

    #[test]
    fn effective_profile_keeps_explicit_config_values() {
        let config = parse_forgra_config(
            r#"{
                "harness_profiles": {
                    "reviewer": {
                        "harness": "codex",
                        "model": "gpt-6-astra",
                        "effort": "max"
                    }
                },
                "roles": { "review": "reviewer" }
            }"#,
        )
        .unwrap();
        let catalog = HarnessCatalog::with_static_fallbacks();

        let profile = effective_profile_for_role(&config, &catalog, HarnessRole::WorkflowReview);

        assert_eq!(profile.model.as_deref(), Some("gpt-6-astra"));
        assert_eq!(profile.effort.as_deref(), Some("max"));
    }

    #[test]
    fn effective_codex_profile_downgrades_unsupported_implicit_role_default() {
        let config = parse_forgra_config(
            r#"{
                "harness_profiles": {
                    "planner": { "harness": "codex", "model": "compact-codex" },
                    "reviewer": { "harness": "codex", "model": "basic-codex" }
                },
                "roles": {
                    "plan": "planner",
                    "review": "reviewer"
                }
            }"#,
        )
        .unwrap();
        let catalog = HarnessCatalog {
            harnesses: BTreeMap::from([(
                HarnessKind::Codex,
                HarnessCatalogEntry {
                    models: vec![
                        HarnessModel {
                            value: "compact-codex".to_owned(),
                            display: None,
                            is_default: false,
                            context_window_tokens: None,
                            input_modalities: None,
                            efforts: vec!["low".to_owned(), "medium".to_owned()],
                            default_effort: Some("low".to_owned()),
                            codex_fast: crate::harness_catalog::CodexFastCapability::Unknown,
                            codex_ultrafast: crate::harness_catalog::CodexFastCapability::Unknown,
                        },
                        HarnessModel {
                            value: "basic-codex".to_owned(),
                            display: None,
                            is_default: false,
                            context_window_tokens: None,
                            input_modalities: None,
                            efforts: vec!["low".to_owned(), "medium".to_owned()],
                            default_effort: None,
                            codex_fast: crate::harness_catalog::CodexFastCapability::Unknown,
                            codex_ultrafast: crate::harness_catalog::CodexFastCapability::Unknown,
                        },
                    ],
                    fallback_efforts: vec![
                        "low".to_owned(),
                        "medium".to_owned(),
                        "high".to_owned(),
                        "xhigh".to_owned(),
                    ],
                    ..Default::default()
                },
            )]),
        };

        let plan = effective_profile_for_role(&config, &catalog, HarnessRole::WorkflowPlan);
        let review = effective_profile_for_role(&config, &catalog, HarnessRole::WorkflowReview);

        assert_eq!(plan.effort.as_deref(), Some("low"));
        assert_eq!(review.effort.as_deref(), Some("medium"));
    }

    #[test]
    fn effective_codex_profile_keeps_explicit_unsupported_effort() {
        let config = parse_forgra_config(
            r#"{
                "harness_profiles": {
                    "reviewer": {
                        "harness": "codex",
                        "model": "basic-codex",
                        "effort": "max"
                    }
                },
                "roles": { "review": "reviewer" }
            }"#,
        )
        .unwrap();
        let catalog = HarnessCatalog {
            harnesses: BTreeMap::from([(
                HarnessKind::Codex,
                HarnessCatalogEntry {
                    models: vec![HarnessModel {
                        value: "basic-codex".to_owned(),
                        display: None,
                        is_default: false,
                        context_window_tokens: None,
                        input_modalities: None,
                        efforts: vec!["low".to_owned(), "medium".to_owned()],
                        default_effort: Some("low".to_owned()),
                        codex_fast: crate::harness_catalog::CodexFastCapability::Unknown,
                        codex_ultrafast: crate::harness_catalog::CodexFastCapability::Unknown,
                    }],
                    fallback_efforts: vec!["low".to_owned(), "medium".to_owned()],
                    ..Default::default()
                },
            )]),
        };

        let profile = effective_profile_for_role(&config, &catalog, HarnessRole::WorkflowReview);

        assert_eq!(profile.effort.as_deref(), Some("max"));
    }

    #[test]
    fn antigravity_profiles_defer_unspecified_settings_to_the_acp_session() {
        let empty_config = parse_forgra_config(
            r#"{
                "harness_profiles": {
                    "agy": { "harness": "antigravity" }
                },
                "roles": { "plan": "agy" }
            }"#,
        )
        .unwrap();
        let empty_catalog = HarnessCatalog::with_static_fallbacks();

        let profile =
            effective_profile_for_role(&empty_config, &empty_catalog, HarnessRole::WorkflowPlan);

        assert_eq!(profile.harness, HarnessKind::Antigravity);
        assert_eq!(profile.model.as_deref(), Some("Gemini Neon"));
        assert_eq!(profile.effort.as_deref(), Some("XHigh"));

        let configured = parse_forgra_config(
            r#"{
                "harness_profiles": {
                    "agy": { "harness": "antigravity", "model": "Gemini 3.5 Flash" }
                },
                "roles": { "plan": "agy" }
            }"#,
        )
        .unwrap();
        let catalog = HarnessCatalog {
            harnesses: BTreeMap::from([(
                HarnessKind::Antigravity,
                HarnessCatalogEntry {
                    models: vec![HarnessModel {
                        value: "Gemini 3.5 Flash".to_owned(),
                        display: None,
                        is_default: false,
                        context_window_tokens: None,
                        input_modalities: None,
                        efforts: vec!["High".to_owned(), "Low".to_owned()],
                        default_effort: None,
                        codex_fast: crate::harness_catalog::CodexFastCapability::Unknown,
                        codex_ultrafast: crate::harness_catalog::CodexFastCapability::Unknown,
                    }],
                    fallback_efforts: Vec::new(),
                    ..Default::default()
                },
            )]),
        };

        let profile = effective_profile_for_role(&configured, &catalog, HarnessRole::WorkflowPlan);

        assert_eq!(profile.harness, HarnessKind::Antigravity);
        assert_eq!(profile.model.as_deref(), Some("Gemini 3.5 Flash"));
        assert!(profile.effort.is_none());
    }

    #[test]
    fn antigravity_legacy_aliases_preview_without_rewriting_saved_config() {
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let saved = r#"{
            "harness_profiles": {
                "legacy": { "harness": "antigravity", "model": "Gemini 4 Neon", "effort": "High" }
            },
            "roles": { "plan": "legacy" }
        }"#;
        fs::write(&path, saved).unwrap();

        let (config, warning) = load_forgra_config(&root);
        assert_eq!(warning, None);
        let catalog = HarnessCatalog::with_static_fallbacks();
        let saved_profile = profile_for_role(&config, HarnessRole::WorkflowPlan)
            .unwrap()
            .clone();
        assert_eq!(saved_profile.model.as_deref(), Some("Gemini 4 Neon"));
        let effective = effective_profile_for_role(&config, &catalog, HarnessRole::WorkflowPlan);
        assert_eq!(effective.model.as_deref(), Some("Gemini Neon"));
        assert_eq!(effective.effort.as_deref(), Some("High"));
        let preview = saved_profile.for_display(&catalog);
        assert_eq!(preview.model.as_deref(), Some("Gemini Neon"));
        assert_eq!(preview.effort.as_deref(), Some("High"));
        assert_eq!(fs::read_to_string(path).unwrap(), saved);
        assert_eq!(
            profile_for_role(&config, HarnessRole::WorkflowPlan)
                .unwrap()
                .model
                .as_deref(),
            Some("Gemini 4 Neon")
        );
    }

    fn assert_effective_role(
        config: &ForgraConfig,
        catalog: &HarnessCatalog,
        role: HarnessRole,
        expected_model: Option<&str>,
        expected_effort: Option<&str>,
    ) {
        let profile = effective_profile_for_role(config, catalog, role);
        assert_eq!(profile.harness, HarnessKind::Codex);
        assert_eq!(profile.model.as_deref(), expected_model);
        assert_eq!(profile.effort.as_deref(), expected_effort);
    }

    #[test]
    fn update_role_profile_rejects_unknown_existing_keys() {
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{
                "queue": { "tests": [["cargo", "test"]] },
                "worktrees": { "reuse": false },
                "unknown": { "keep": true },
                "harness_profiles": {
                    "plan": { "harness": "codex", "unknown_profile_key": 7 }
                }
            }"#,
        )
        .unwrap();

        let before = fs::read_to_string(&path).unwrap();
        let error = update_role_profile(&root, HarnessRole::WorkflowPlan, |profile| {
            profile.harness = HarnessKind::Antigravity;
            profile.model = Some("Gemini 4 Neon".to_owned());
        })
        .unwrap_err();

        assert!(format!("{error:#}").contains("unknown field"));
        assert_eq!(fs::read_to_string(path).unwrap(), before);
    }

    #[test]
    fn update_role_profile_isolates_legacy_review_from_shared_git_profile() {
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{
                "harness_profiles": {
                    "shared": { "harness": "codex", "model": "old" }
                },
                "roles": {
                    "git": "shared",
                    "review": "shared"
                }
            }"#,
        )
        .unwrap();

        update_role_profile(&root, HarnessRole::WorkflowReview, |profile| {
            profile.model = Some("new".to_owned());
        })
        .unwrap();

        let config = load_validated_forgra_config(&root).unwrap();
        assert_eq!(
            profile_for_role(&config, HarnessRole::Git)
                .unwrap()
                .model
                .as_deref(),
            Some("old")
        );
        assert_eq!(
            profile_for_role(&config, HarnessRole::WorkflowReview)
                .unwrap()
                .model
                .as_deref(),
            Some("new")
        );
    }

    #[test]
    fn update_role_profile_clears_codex_only_fields_when_harness_does_not_support_them() {
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{
                "harness_profiles": {
                    "commit": {
                        "harness": "codex",
                        "approval_policy": "full_access",
                        "codex_sandbox": "danger_full_access"
                    }
                },
                "roles": { "git": "commit" }
            }"#,
        )
        .unwrap();

        update_role_profile(&root, HarnessRole::Git, |profile| {
            profile.harness = HarnessKind::Antigravity;
        })
        .unwrap();

        let value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            value["harness_profiles"]["commit"]["harness"],
            "antigravity"
        );
        assert!(
            value["harness_profiles"]["commit"]
                .get("codex_sandbox")
                .is_none()
        );
        assert_eq!(
            value["harness_profiles"]["commit"]["approval_policy"],
            "full_access"
        );

        let config = load_validated_forgra_config(&root).unwrap();
        let loaded = profile_for_role(&config, HarnessRole::Git).unwrap();
        assert_eq!(loaded.harness, HarnessKind::Antigravity);
        assert_eq!(loaded.codex_sandbox, None);
        assert_eq!(loaded.approval_policy, Some(ApprovalPolicy::FullAccess));
    }

    #[test]
    fn update_role_profile_preserves_codex_sandbox_for_codex_profiles() {
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);

        let profile = update_role_profile(&root, HarnessRole::WorkflowImplement, |profile| {
            profile.harness = HarnessKind::Codex;
            profile.codex_sandbox = Some(CodexSandboxMode::WorkspaceWrite);
        })
        .unwrap();

        assert_eq!(
            profile.codex_sandbox,
            Some(CodexSandboxMode::WorkspaceWrite)
        );
        let value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            value["harness_profiles"]["implement_medium"]["codex_sandbox"],
            "workspace_write"
        );

        let config = load_validated_forgra_config(&root).unwrap();
        assert_eq!(
            profile_for_role(&config, HarnessRole::WorkflowImplement)
                .unwrap()
                .harness_options()
                .codex_sandbox,
            Some(CodexSandboxMode::WorkspaceWrite)
        );
    }

    #[test]
    fn muse_enable_reads_current_list_and_preserves_unrestricted_configs() {
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        assert!(enable_harness(&root, HarnessKind::Muse).unwrap().is_empty());
        assert!(!path.exists());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for raw in [
            r#"{}"#,
            r#"{"harnesses":{"enabled":[]}}"#,
            r#"{"harnesses":{"enabled":["muse","codex"]}}"#,
        ] {
            fs::write(&path, raw).unwrap();
            enable_harness(&root, HarnessKind::Muse).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        }
        fs::write(&path, r#"{"harnesses":{"enabled":["opencode","codex"]}}"#).unwrap();
        let expected = vec![HarnessKind::OpenCode, HarnessKind::Codex, HarnessKind::Muse];
        assert_eq!(enable_harness(&root, HarnessKind::Muse).unwrap(), expected);
        assert_eq!(enable_harness(&root, HarnessKind::Muse).unwrap(), expected);
        fs::write(&path, "{").unwrap();
        assert!(enable_harness(&root, HarnessKind::Muse).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{");
    }

    #[test]
    fn update_role_profile_blocks_invalid_existing_config() {
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{not json").unwrap();

        let error = update_role_profile(&root, HarnessRole::Git, |profile| {
            profile.model = Some("ignored".to_owned());
        })
        .unwrap_err()
        .to_string();

        assert!(error.contains("reading existing Forgra config"));
        assert_eq!(fs::read_to_string(path).unwrap(), "{not json");
    }

    #[test]
    fn rejects_unknown_harness_and_unknown_role_ids() {
        for raw in [
            r#"{"harness_profiles":{"bad":{"harness":"missing-harness"}}}"#,
            r#"{"harness_profiles":{"bad":{"harness":"fake_claude"}}}"#,
            r#"{"harnesses":{"enabled":["fake_claude"]}}"#,
        ] {
            let harness_error = parse_forgra_config(raw).unwrap_err().to_string();
            assert!(
                harness_error.contains("unknown harness")
                    || harness_error.contains("unknown enabled harness"),
                "{harness_error}"
            );
        }

        let role_error = parse_harness_role("not_a_role").unwrap_err().to_string();
        assert!(role_error.contains("unknown harness role"));
    }

    #[test]
    fn load_config_handles_missing_invalid_unreadable_and_validated_paths() {
        let (_temp, root) = temp_utf8_dir();

        let (missing, warning) = load_forgra_config(&root);
        assert_eq!(missing, ForgraConfig::default());
        assert!(warning.is_none());

        let path = config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{").unwrap();
        let (invalid, warning) = load_forgra_config(&root);
        assert_eq!(invalid, ForgraConfig::default());
        assert!(warning.unwrap().contains("Forgra config ignored"));
        assert!(load_validated_forgra_config(&root).is_err());

        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        let (_unreadable, warning) = load_forgra_config(&root);
        assert!(warning.unwrap().contains("Forgra config ignored"));

        fs::remove_dir(&path).unwrap();
        fs::write(&path, r#"{"queue":{"tests":[["cargo","test"]]}}"#).unwrap();
        let validated = load_validated_forgra_config(&root).unwrap();
        assert_eq!(validated.queue.tests, vec![vec!["cargo", "test"]]);
    }

    #[test]
    fn loading_existing_config_does_not_create_or_migrate_ask_role() {
        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let before = r#"{
            "harness_profiles": {
                "plan": { "harness": "codex", "model": "plan-model" }
            },
            "roles": { "plan": "plan" }
        }"#;
        fs::write(&path, before).unwrap();

        let (config, warning) = load_forgra_config(&root);

        assert_eq!(warning, None);
        assert!(profile_for_role(&config, HarnessRole::WorkflowAsk).is_none());
        assert_eq!(fs::read_to_string(path).unwrap(), before);
    }

    #[test]
    fn queue_test_validation_rejects_empty_commands_and_arguments() {
        let mut config = ForgraConfig::default();
        config.queue.tests = vec![vec![]];
        assert!(
            validate_queue_tests(&config)
                .unwrap_err()
                .to_string()
                .contains("empty command")
        );

        config.queue.tests = vec![vec!["cargo".to_owned(), " ".to_owned()]];
        assert!(
            validate_queue_tests(&config)
                .unwrap_err()
                .to_string()
                .contains("empty arguments")
        );
    }

    #[test]
    fn apply_step_model_settings_discards_inherited_model_and_effort_on_any_provider_switch() {
        let mut profile = HarnessProfile {
            opencode_agent: None,
            harness: HarnessKind::Antigravity,
            model: Some("Gemini 4 Neon".to_owned()),
            effort: Some("High".to_owned()),
            codex_service_tier: None,
            codex_sandbox: None,
            approval_policy: None,
        };
        profile.apply_step_model_settings(Some(HarnessKind::Codex), &None, &None);
        assert_eq!(profile.harness, HarnessKind::Codex);
        assert_eq!(profile.model, None);
        assert_eq!(profile.effort, None);

        let mut codex = HarnessProfile {
            opencode_agent: None,
            harness: HarnessKind::Codex,
            model: Some("gpt-6.2-sol".to_owned()),
            effort: Some("high".to_owned()),
            codex_service_tier: None,
            codex_sandbox: None,
            approval_policy: None,
        };
        codex.apply_step_model_settings(Some(HarnessKind::Antigravity), &None, &None);
        assert_eq!(codex.harness, HarnessKind::Antigravity);
        assert_eq!(codex.model, None);
        assert_eq!(codex.effort, None);
    }

    #[test]
    fn model_question_mode_defaults_parses_strictly_and_updates_atomically() {
        assert_eq!(
            ForgraConfig::default().questions.auto_answer,
            ModelQuestionMode::WaitForUser
        );
        for (text, expected) in [
            (
                r#"{"questions":{"auto_answer":"wait_for_user"}}"#,
                ModelQuestionMode::WaitForUser,
            ),
            (
                r#"{"questions":{"auto_answer":"recommended"}}"#,
                ModelQuestionMode::Recommended,
            ),
            (r#"{}"#, ModelQuestionMode::WaitForUser),
            (r#"{"questions":{}}"#, ModelQuestionMode::WaitForUser),
        ] {
            assert_eq!(
                parse_forgra_config(text).unwrap().questions.auto_answer,
                expected
            );
        }
        for invalid in [
            r#"{"questions":null}"#,
            r#"{"questions":[]}"#,
            r#"{"questions":{"auto_answer":"bogus"}}"#,
            r#"{"questions":{"auto_answer":true}}"#,
            r#"{"questions":{"unknown":1}}"#,
        ] {
            assert!(parse_forgra_config(invalid).is_err(), "{invalid}");
        }

        let (_temp, root) = temp_utf8_dir();
        let path = config_path(&root);
        crate::artifacts::write_atomic_text(
            &path,
            r#"{"replan":{"minimum_difficulty":"xhigh"},"queue":{"tests":[["cargo","test"]]}}"#,
        )
        .unwrap();
        update_question_auto_answer(&root, ModelQuestionMode::Recommended).unwrap();
        let saved: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["questions"]["auto_answer"], "recommended");
        assert_eq!(saved["replan"]["minimum_difficulty"], "xhigh");
        assert_eq!(
            saved["queue"]["tests"],
            serde_json::json!([["cargo", "test"]])
        );
        assert_eq!(
            load_forgra_config(&root).0.questions.auto_answer,
            ModelQuestionMode::Recommended
        );

        let before = fs::read_to_string(&path).unwrap();
        fs::write(&path, r#"{"questions":{"auto_answer":"bogus"}}"#).unwrap();
        let invalid_before = fs::read_to_string(&path).unwrap();
        assert!(update_question_auto_answer(&root, ModelQuestionMode::WaitForUser).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), invalid_before);
        fs::write(&path, before).unwrap();
    }
}
