use std::collections::{BTreeMap, BTreeSet};

use camino::Utf8PathBuf;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use time::OffsetDateTime;
use uuid::Uuid;

use super::schedule::parse_duration_seconds;
use crate::artifacts::{AutomationTriggerKind, TaskStatus};
use crate::queue::QueueDrainReport;
use crate::runtime_config::default_max_active_tasks;
use crate::workflows::types::TaskAutomationMode;

pub(super) const AUTOMATION_DIR: &str = "automation";
pub(super) const AUTOMATION_STATE_FILE: &str = "state.json";
pub(super) const AUTOMATION_LOCK_FILE: &str = "operator.lock";
pub(super) const AUTOMATION_STATE_VERSION: u32 = 1;
pub(super) const DEFAULT_POLL_INTERVAL_SECONDS: u64 = 900;
pub(super) const AUTOMATION_LOCK_STALE_AFTER_SECONDS: i64 = 60 * 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AutomationConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_poll_interval_seconds")]
    pub poll_interval_seconds: u64,
    #[serde(default = "default_automation_max_active_tasks")]
    pub max_active_tasks: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<AutomationRuleConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AutomationConfigWire {
    #[serde(default)]
    enabled: bool,
    #[serde(default = "default_poll_interval_seconds")]
    poll_interval_seconds: u64,
    #[serde(default = "default_automation_max_active_tasks")]
    max_active_tasks: usize,
    #[serde(default)]
    auto_learn: Option<Value>,
    #[serde(default)]
    rules: Vec<AutomationRuleConfig>,
}

impl<'de> Deserialize<'de> for AutomationConfig {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = AutomationConfigWire::deserialize(deserializer)?;
        let _ = wire.auto_learn;
        Ok(Self {
            enabled: wire.enabled,
            poll_interval_seconds: wire.poll_interval_seconds,
            max_active_tasks: wire.max_active_tasks,
            rules: wire.rules,
        })
    }
}

impl Default for AutomationConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            poll_interval_seconds: default_poll_interval_seconds(),
            max_active_tasks: default_automation_max_active_tasks(),
            rules: Vec::new(),
        }
    }
}

fn default_poll_interval_seconds() -> u64 {
    DEFAULT_POLL_INTERVAL_SECONDS
}

pub(super) fn default_automation_max_active_tasks() -> usize {
    default_max_active_tasks()
}

fn default_rule_enabled() -> bool {
    true
}

fn default_jobs() -> usize {
    1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutomationRuleConfig {
    pub id: String,
    #[serde(default = "default_rule_enabled")]
    pub enabled: bool,
    pub trigger: AutomationTriggerConfig,
    pub action: AutomationWorkflowActionConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum AutomationTriggerConfig {
    Schedule {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        every: Option<EverySchedule>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        daily_at: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        weekly_at: Option<WeeklyAtConfig>,
    },
    TrackerIssue {
        connector_id: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        labels_any: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        labels_all: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        labels_none: Vec<String>,
    },
}

impl AutomationTriggerConfig {
    pub fn kind(&self) -> AutomationTriggerKind {
        match self {
            Self::Schedule { .. } => AutomationTriggerKind::Schedule,
            Self::TrackerIssue { .. } => AutomationTriggerKind::TrackerIssue,
        }
    }

    pub fn kind_id(&self) -> &'static str {
        match self {
            Self::Schedule { .. } => "schedule",
            Self::TrackerIssue { .. } => "tracker_issue",
        }
    }

    pub(super) fn supported_placeholders(&self) -> &'static [&'static str] {
        match self {
            Self::Schedule { .. } => &["schedule.due_at"],
            Self::TrackerIssue { .. } => &[
                "issue.key",
                "issue.id",
                "issue.title",
                "issue.body",
                "issue.labels",
                "issue.url",
                "tracker.provider",
                "tracker.connector_id",
            ],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutomationWorkflowActionConfig {
    pub workflow_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Utf8PathBuf>,
    pub prompt_template: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    #[serde(default)]
    pub serial: bool,
    #[serde(default)]
    pub automation: TaskAutomationMode,
    #[serde(default = "default_jobs")]
    pub jobs: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EverySchedule {
    pub seconds: u64,
}

impl Serialize for EverySchedule {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u64(self.seconds)
    }
}

impl<'de> Deserialize<'de> for EverySchedule {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        if let Some(seconds) = value.as_u64() {
            return Ok(Self { seconds });
        }
        if let Some(text) = value.as_str() {
            return parse_duration_seconds(text)
                .map(|seconds| Self { seconds })
                .map_err(serde::de::Error::custom);
        }
        Err(serde::de::Error::custom(
            "schedule every must be a positive number of seconds or a duration string",
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum WeeklyAtConfig {
    Text(String),
    Parts { weekday: String, time: String },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationState {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_evaluated_at: Option<OffsetDateTime>,
    #[serde(default)]
    pub rules: BTreeMap<String, AutomationRuleState>,
}

impl AutomationState {
    pub(super) fn new() -> Self {
        Self {
            version: AUTOMATION_STATE_VERSION,
            last_evaluated_at: None,
            rules: BTreeMap::new(),
        }
    }

    pub(super) fn rule_mut(&mut self, rule_id: &str) -> &mut AutomationRuleState {
        self.rules.entry(rule_id.to_owned()).or_default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationRuleState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_evaluated_at: Option<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_due: Option<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_fired_at: Option<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_fire_key: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub fired_keys: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AutomationRunReport {
    pub enabled: bool,
    pub evaluated_at: OffsetDateTime,
    pub poll_interval_seconds: u64,
    pub max_active_tasks: usize,
    pub launched: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub launched_tasks: Vec<AutomationLaunchedTask>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<AutomationSkippedRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<AutomationRuleError>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<QueueDrainReport>,
}

impl AutomationRunReport {
    pub(super) fn empty(
        enabled: bool,
        evaluated_at: OffsetDateTime,
        poll_interval_seconds: u64,
        max_active_tasks: usize,
    ) -> Self {
        Self {
            enabled,
            evaluated_at,
            poll_interval_seconds,
            max_active_tasks,
            launched: 0,
            launched_tasks: Vec::new(),
            skipped: Vec::new(),
            errors: Vec::new(),
            queue: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AutomationLaunchedTask {
    pub rule_id: String,
    pub fire_key: String,
    pub task_id: Uuid,
    pub task_dir: Utf8PathBuf,
    pub status: TaskStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AutomationSkippedRule {
    pub rule_id: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fire_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AutomationRuleError {
    pub rule_id: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fire_key: Option<String>,
}

impl AutomationRuleError {
    pub(super) fn new(
        rule_id: impl Into<String>,
        message: impl Into<String>,
        fire_key: Option<String>,
    ) -> Self {
        Self {
            rule_id: rule_id.into(),
            message: message.into(),
            fire_key,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AutomationStatusReport {
    pub enabled: bool,
    pub poll_interval_seconds: u64,
    pub max_active_tasks: usize,
    pub lock: AutomationLockStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_evaluated_at: Option<OffsetDateTime>,
    pub rules: Vec<AutomationRuleStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AutomationLockStatus {
    pub state: AutomationLockState,
    pub lock_path: Utf8PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_reason: Option<String>,
    pub diagnostic: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomationLockState {
    Unlocked,
    Active,
    Stale,
}

#[derive(Debug, Clone, Serialize)]
pub struct AutomationRuleStatus {
    pub id: String,
    pub enabled: bool,
    pub trigger_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_due: Option<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_fired_at: Option<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_fire_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    pub fired_key_count: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automation_config_rejects_legacy_max_active_runs() {
        assert!(
            serde_json::from_value::<AutomationConfig>(serde_json::json!({
                "enabled": true,
                "max_active_runs": 2,
                "rules": []
            }))
            .is_err()
        );
    }

    #[test]
    fn automation_config_accepts_max_active_tasks() {
        let config: AutomationConfig = serde_json::from_value(serde_json::json!({
            "enabled": true,
            "max_active_tasks": 2,
            "rules": []
        }))
        .unwrap();

        assert!(config.enabled);
        assert_eq!(config.max_active_tasks, 2);
    }

    #[test]
    fn automation_config_silently_ignores_arbitrary_legacy_auto_learn_values() {
        for value in [
            serde_json::json!(null),
            serde_json::json!("obsolete"),
            serde_json::json!({"interval": "nonsense", "extra": [1, 2]}),
        ] {
            let config: AutomationConfig = serde_json::from_value(serde_json::json!({
                "enabled": true,
                "auto_learn": value,
                "rules": []
            }))
            .unwrap();
            assert!(config.enabled);
            assert!(
                serde_json::to_value(config)
                    .unwrap()
                    .get("auto_learn")
                    .is_none()
            );
        }
    }

    #[test]
    fn automation_config_still_rejects_other_unknown_fields() {
        assert!(
            serde_json::from_value::<AutomationConfig>(serde_json::json!({
                "auto_learn": {"interval": "daily"},
                "unknown": true
            }))
            .is_err()
        );
    }
}
