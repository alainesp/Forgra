use super::*;
use std::collections::BTreeMap;

use crate::github::GitHubRepo;
use crate::skills::PinnedSkillSource;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum TaskStatus {
    Backlog,
    Queued,
    Running,
    WaitingForDependencies,
    WaitingForUser,
    Blocked,
    Stopped,
    Failed,
    CompletedPendingDelivery,
    Completed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum TaskStorageLayout {
    ExecutionV1,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum TaskTranscriptFormat {
    #[default]
    ReadableV3,
}

impl TaskStatus {
    pub fn is_running(self) -> bool {
        matches!(self, Self::Running)
    }

    pub fn is_resumable(self) -> bool {
        matches!(
            self,
            Self::Stopped | Self::Failed | Self::WaitingForUser | Self::WaitingForDependencies
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum StepStatus {
    Pending,
    Running,
    WaitingForUser,
    Blocked,
    Completed,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum TaskKind {
    Workflow,
    SubtaskGroup { title: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum StepAuxiliaryArtifactKind {
    Transcript,
    Log,
    Prompt,
    Output,
    HarnessInvocation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepAuxiliaryArtifact {
    pub label: String,
    pub path: String,
    pub kind: StepAuxiliaryArtifactKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum HarnessInvocationStatus {
    Running,
    Completed,
    WaitingForUser,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct HarnessInvocationActual {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) approval: Option<crate::harness_adapters::approval::Resolution>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_process_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_process_cwd: Option<Utf8PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_process_pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_pool_instance_id: Option<Uuid>,
}

impl HarnessInvocationActual {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    pub fn merge_missing(&mut self, other: Self) {
        fill_missing(&mut self.approval, other.approval);
        fill_missing(&mut self.thread_id, other.thread_id);
        fill_missing(&mut self.turn_id, other.turn_id);
        fill_missing(&mut self.model, other.model);
        fill_missing(&mut self.effort, other.effort);
        fill_missing(&mut self.service_tier, other.service_tier);
        fill_missing(&mut self.provider, other.provider);
        fill_missing(&mut self.codex_process_key, other.codex_process_key);
        fill_missing(&mut self.codex_process_cwd, other.codex_process_cwd);
        fill_missing(&mut self.codex_process_pid, other.codex_process_pid);
        fill_missing(
            &mut self.codex_pool_instance_id,
            other.codex_pool_instance_id,
        );
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepUsageMetrics {
    #[serde(default, skip_serializing_if = "is_default")]
    pub tool_calls: u64,
    #[serde(default, skip_serializing_if = "is_default")]
    pub context_window_compactions: u64,
    #[serde(default, skip_serializing_if = "is_default")]
    pub tokens_read: u64,
    #[serde(default, skip_serializing_if = "is_default")]
    pub tokens_written: u64,
    #[serde(default, skip_serializing_if = "is_default")]
    pub tokens_cached: u64,
    #[serde(default, skip_serializing_if = "is_default")]
    pub tokens_cache_written: u64,
}

impl StepUsageMetrics {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    pub fn saturating_add_assign(&mut self, other: Self) {
        self.tool_calls = self.tool_calls.saturating_add(other.tool_calls);
        self.context_window_compactions = self
            .context_window_compactions
            .saturating_add(other.context_window_compactions);
        self.tokens_read = self.tokens_read.saturating_add(other.tokens_read);
        self.tokens_written = self.tokens_written.saturating_add(other.tokens_written);
        self.tokens_cached = self.tokens_cached.saturating_add(other.tokens_cached);
        self.tokens_cache_written = self
            .tokens_cache_written
            .saturating_add(other.tokens_cache_written);
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestUsageWatermark {
    #[serde(default, skip_serializing_if = "is_default")]
    pub input_tokens: u64,
    #[serde(default, skip_serializing_if = "is_default")]
    pub output_tokens: u64,
    #[serde(default, skip_serializing_if = "is_default")]
    pub cached_input_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_input_tokens: Option<u64>,
}

macro_rules! request_usage_record {
    ($( $(#[$attr:meta])* $name:ident: $ty:ty, )*) => {
        #[derive(Debug, Clone, Default, PartialEq, Eq)]
        pub struct RequestUsageRecord {
            $(pub $name: $ty,)*
        }

        #[derive(Serialize,Deserialize)]
        #[serde(deny_unknown_fields)]
        struct RequestUsageRecordRaw {
            $($(#[$attr])* $name: $ty,)*
        }

        impl Serialize for RequestUsageRecord {
            fn serialize<S:serde::Serializer>(&self, serializer:S)->std::result::Result<S::Ok,S::Error>{
                self.validate_cost().map_err(serde::ser::Error::custom)?;
                RequestUsageRecordRaw { $($name:self.$name.clone(),)* }.serialize(serializer)
            }
        }

        impl<'de> Deserialize<'de> for RequestUsageRecord {
            fn deserialize<D:serde::Deserializer<'de>>(deserializer:D)->std::result::Result<Self,D::Error>{
                let raw=RequestUsageRecordRaw::deserialize(deserializer)?;
                let record=Self { $($name:raw.$name,)* };
                record.validate_cost().map_err(serde::de::Error::custom)?;
                Ok(record)
            }
        }
    };
}

request_usage_record! {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    copilot_nano_aiu: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    copilot_premium_requests: Option<serde_json::Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    copilot_provenance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    effective_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reasoning_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    context_used_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    context_window_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider_estimate_usd: Option<serde_json::Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reported_turn_usd: Option<serde_json::Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reported_turn_usd_partial: Option<serde_json::Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "is_default")]
    input_tokens: u64,
    #[serde(default, skip_serializing_if = "is_default")]
    output_tokens: u64,
    #[serde(default, skip_serializing_if = "is_default")]
    cached_input_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cache_write_input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cache_write_5m_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cache_write_1h_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cache_write_30m_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cache_write_12h_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    service_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cumulative_watermark: Option<RequestUsageWatermark>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    incomplete_reasons: Vec<String>,
}

pub(crate) fn is_exclusive_input_provider(provider: &str) -> bool {
    matches!(
        provider.trim().to_ascii_lowercase().as_str(),
        "opencode" | "opencode-go" | "opencode-go/" | "antigravity" | "agy"
    )
}

impl RequestUsageRecord {
    fn validate_cost(&self) -> std::result::Result<(), &'static str> {
        if self.reported_turn_usd.is_some() && self.reported_turn_usd_partial.is_some() {
            return Err("reported_turn_usd and reported_turn_usd_partial cannot both be populated");
        }
        Ok(())
    }

    pub fn cache_writes(&self) -> Option<u64> {
        self.cache_write_input_tokens.or_else(|| {
            [
                self.cache_write_5m_tokens,
                self.cache_write_1h_tokens,
                self.cache_write_30m_tokens,
                self.cache_write_12h_tokens,
            ]
            .into_iter()
            .flatten()
            .reduce(u64::saturating_add)
        })
    }

    pub fn usage(&self) -> StepUsageMetrics {
        let cache_written = self.cache_writes().unwrap_or_default();
        // OpenCode and Antigravity report input excluding cache reads and
        // writes. Normalize to the inclusive form the Charts token math
        // expects, so cache tokens are neither double-subtracted nor dropped
        // from totals.
        let exclusive_input = self
            .provider
            .as_deref()
            .is_some_and(is_exclusive_input_provider);
        let tokens_read = if exclusive_input {
            self.input_tokens
                .saturating_add(self.cached_input_tokens)
                .saturating_add(cache_written)
        } else {
            self.input_tokens
        };
        StepUsageMetrics {
            tokens_read,
            tokens_written: self.output_tokens,
            tokens_cached: self.cached_input_tokens,
            tokens_cache_written: cache_written,
            ..StepUsageMetrics::default()
        }
    }

    pub fn is_complete(&self) -> bool {
        self.incomplete_reasons.is_empty()
    }
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    value == &T::default()
}

fn fill_missing<T>(target: &mut Option<T>, source: Option<T>) {
    if target.is_none() {
        *target = source;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ConflictReviewDecision {
    Pending,
    Approved,
    Retry,
    Replay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ConflictReview {
    pub execution: u32,
    pub digest: [u8; 32],
    pub decision: ConflictReviewDecision,
    /// Independent of the proposal so a damaged review can still be rejected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_sha256: Option<[u8; 32]>,
    /// Only a structured commit-message repair can extend this replay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repair_execution: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutomaticSplitRecovery {
    pub sequence: u32,
    pub attempt: u32,
    pub markdown_digest: String,
    pub assessment_digest: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepRetryState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automatic_split: Option<AutomaticSplitRecovery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_baseline: Option<GroupBaseline>,
    /// Only a committed send-back can select a numbered planning revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) planning_revision: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) original_plan: Option<u32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) original_plan_approved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_change: Option<NoChange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_retry: Option<RetryCause>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) git_retry_patch: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rework: Option<ReworkOrigin>,
    /// The failed Tests or blocking Review result still needs a send-back or checkpoint.
    #[serde(default, skip_serializing_if = "is_default")]
    pub(crate) pending_rework: bool,
    /// The current Tests result was produced by Git after conflict resolution.
    #[serde(default, skip_serializing_if = "is_default")]
    pub(crate) post_conflict_tests: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) conflict_review: Option<ConflictReview>,
    /// Tests execution holding the submitted patch until implementation preflight succeeds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_rework_execution: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub implementation_retry_execution: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_success_at: Option<OffsetDateTime>,
    pub process_retries_used: u32,
    pub structured_repair_retries_used: u32,
    pub lifecycle_refresh_stale_head_retries_used: u32,
    pub implement_preflight_stale_head_retries_used: u32,
    pub git_patch_replay_stale_head_retries_used: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HarnessInvocationAudit {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<Box<ModelRequest>>,
    pub step_id: String,
    pub invocation_index: u32,
    pub attempt: u32,
    pub harness: HarnessKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<HarnessRole>,
    pub mode: StepMode,
    pub cwd: Utf8PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_service_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_sandbox: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_approval: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub image_attachments: Vec<HarnessImageAttachment>,
    pub started_at: OffsetDateTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<OffsetDateTime>,
    pub status: HarnessInvocationStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual: Option<HarnessInvocationActual>,
    #[serde(default, skip_serializing_if = "StepUsageMetrics::is_empty")]
    pub usage: StepUsageMetrics,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub request_usage: Vec<RequestUsageRecord>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub idle_recoveries: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub idle_recovery_notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepHarnessInvocationSummary {
    pub step_id: String,
    pub invocation_index: u32,
    pub attempt: u32,
    pub harness: HarnessKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<HarnessRole>,
    pub mode: StepMode,
    pub status: HarnessInvocationStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_service_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_service_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_codex_process_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_codex_process_cwd: Option<Utf8PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_codex_process_pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_codex_pool_instance_id: Option<Uuid>,
    pub started_at: OffsetDateTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "StepUsageMetrics::is_empty")]
    pub usage: StepUsageMetrics,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub request_usage: Vec<RequestUsageRecord>,
}

impl From<&HarnessInvocationAudit> for StepHarnessInvocationSummary {
    fn from(audit: &HarnessInvocationAudit) -> Self {
        let actual = audit.actual.as_ref();
        Self {
            step_id: audit.step_id.clone(),
            invocation_index: audit.invocation_index,
            attempt: audit.attempt,
            harness: audit.harness,
            role: audit.role,
            mode: audit.mode,
            status: audit.status,
            requested_model: audit.requested_model.clone(),
            requested_effort: audit.requested_effort.clone(),
            requested_service_tier: audit.requested_service_tier.clone(),
            actual_model: actual.and_then(|actual| actual.model.clone()),
            actual_effort: actual.and_then(|actual| actual.effort.clone()),
            actual_service_tier: actual.and_then(|actual| actual.service_tier.clone()),
            actual_provider: actual.and_then(|actual| actual.provider.clone()),
            actual_thread_id: actual.and_then(|actual| actual.thread_id.clone()),
            actual_turn_id: actual.and_then(|actual| actual.turn_id.clone()),
            actual_codex_process_key: actual.and_then(|actual| actual.codex_process_key.clone()),
            actual_codex_process_cwd: actual.and_then(|actual| actual.codex_process_cwd.clone()),
            actual_codex_process_pid: actual.and_then(|actual| actual.codex_process_pid),
            actual_codex_pool_instance_id: actual.and_then(|actual| actual.codex_pool_instance_id),
            started_at: audit.started_at,
            completed_at: audit.completed_at,
            usage: audit.usage,
            request_usage: audit.request_usage.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExplanationUsage {
    pub request_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<Box<SelectionEvidence>>,
    /// Step attempt within the containing step, or turn index within the session.
    pub origin_index: u32,
    pub provider: Option<String>,
    pub model_requested: bool,
    pub started_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
    pub harness: HarnessKind,
    pub model: Option<String>,
    pub service_tier: Option<String>,
    pub usage: StepUsageMetrics,
    pub request_usage: Vec<RequestUsageRecord>,
}

impl ExplanationUsage {
    pub fn publish(&self, records: &mut Vec<Self>) {
        if let Some(old) = records.iter_mut().find(|r| r.request_id == self.request_id) {
            old.clone_from(self);
        } else {
            records.push(self.clone());
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepTaskMetadata {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub explanation_usage: Vec<ExplanationUsage>,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<HarnessKind>,
    pub mode: StepMode,
    pub status: StepStatus,
    pub attempts: u32,
    pub eta_threshold_reached: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<Utf8PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_question: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auxiliary_artifacts: Vec<StepAuxiliaryArtifact>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_harness_invocation: Option<StepHarnessInvocationSummary>,
    #[serde(default, skip_serializing_if = "StepUsageMetrics::is_empty")]
    pub usage: StepUsageMetrics,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub request_usage: Vec<RequestUsageRecord>,
    pub retry_state: StepRetryState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub accumulated_elapsed_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReworkOrigin {
    pub trigger: ReworkTrigger,
    pub execution: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReworkTrigger {
    Tests,
    Review,
    Checkpoint,
    DeliveryTests,
    GitTests,
}

pub(crate) fn rework_number(id: &str) -> Option<u32> {
    id.strip_prefix("rework-")?.parse().ok()
}

pub fn configuration_id(id: &str) -> &str {
    if rework_number(id).is_some() {
        "implement"
    } else {
        id
    }
}

impl TaskMetadata {
    pub(crate) fn no_change_owner(&self) -> &str {
        if self
            .step("refactor")
            .is_some_and(|s| s.retry_state.no_change.is_some())
        {
            "refactor"
        } else {
            self.active_implementation()
        }
    }
    pub fn no_change(&self) -> Option<&NoChange> {
        let id = self.no_change_owner();
        let marker = self.step(id)?.retry_state.no_change.as_ref()?;
        (self.latest_step_execution(id)?.sequence == marker.sequence).then_some(marker)
    }

    pub(crate) fn pending_no_change_approval(&self, step_id: &str) -> Option<&NoChange> {
        self.no_change()
            .filter(|marker| marker.awaiting_approval && step_id == self.no_change_owner())
    }

    pub fn active_implementation(&self) -> &str {
        self.steps
            .iter()
            .rev()
            .find(|s| s.retry_state.rework.is_some())
            .map_or("implement", |s| &s.id)
    }

    /// Inspect the frozen graph even before eligibility has been determined.
    pub(crate) fn has_replan(&self) -> bool {
        self.graph
            .as_ref()
            .is_some_and(|g| g.step("replan").is_some())
    }

    pub(crate) fn effective_artifact_id<'a>(&self, id: &'a str) -> &'a str {
        if id == "plan"
            && self
                .step("replan")
                .is_some_and(|s| s.status == StepStatus::Completed)
        {
            "replan"
        } else {
            id
        }
    }

    pub fn runtime_graph(&self) -> Option<WorkflowGraph> {
        let mut graph = self.graph.clone()?;
        if self.workflow_id == "plan_implement_review" {
            for optional in ["replan", "refactor"] {
                if self.step(optional).is_none() {
                    graph.omit_optional(optional);
                }
            }
        }
        graph.bind_implementation(self.active_implementation());
        Some(graph)
    }

    pub fn action_id(&self, id: &str) -> Result<String> {
        let active = self.active_implementation();
        if id == "implement" {
            return Ok(active.to_owned());
        }
        anyhow::ensure!(
            id == active || self.step(id).is_none_or(|s| s.retry_state.rework.is_none()),
            "historical rework step '{id}'"
        );
        Ok(id.to_owned())
    }
}

impl StepTaskMetadata {
    pub fn pending(step: &Step) -> Self {
        Self {
            id: step.id.clone(),
            harness: matches!(step.kind, StepKind::Harness).then_some(step.harness),
            mode: step.mode,
            status: StepStatus::Pending,
            attempts: 0,
            eta_threshold_reached: false,
            worktree: None,
            artifact: None,
            patch: None,
            pending_question: None,
            auxiliary_artifacts: Vec::new(),
            warnings: Vec::new(),
            latest_harness_invocation: None,
            usage: StepUsageMetrics::default(),
            request_usage: Vec::new(),
            explanation_usage: Vec::new(),
            retry_state: StepRetryState::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        }
    }

    pub fn reset_for_retry(&mut self) {
        self.retry_state.no_change = None;
        if self.status == StepStatus::Completed {
            self.retry_state.last_success_at = self.completed_at;
        }
        self.retry_state.implementation_retry_execution = None;
        self.retry_state.conflict_review = None;
        self.reset_for_resume();
    }

    pub fn reset_for_resume(&mut self) {
        self.roll_latest_attempt_elapsed(OffsetDateTime::now_utc());
        self.retry_state.pending_rework = false;
        self.retry_state.post_conflict_tests = false;
        self.status = StepStatus::Pending;
        self.error = None;
        self.artifact = None;
        self.patch = None;
        self.pending_question = None;
        self.started_at = None;
        self.completed_at = None;
    }

    pub fn mark_running(&mut self, worktree: Option<Utf8PathBuf>) {
        let now = OffsetDateTime::now_utc();
        self.roll_latest_attempt_elapsed(now);
        self.status = StepStatus::Running;
        self.error = None;
        self.pending_question = None;
        self.started_at = Some(now);
        self.completed_at = None;
        if let Some(worktree) = worktree {
            self.worktree = Some(worktree);
        }
        self.record_attempt();
    }

    pub fn record_attempt(&mut self) {
        self.attempts += 1;
    }

    pub fn mark_waiting_for_user(&mut self) {
        self.retry_state.pending_rework = false;
        self.status = StepStatus::WaitingForUser;
        self.error = None;
    }

    pub fn mark_blocked(&mut self, message: String) {
        self.finish_started_attempt(StepStatus::Blocked, Some(message));
    }

    pub fn mark_completed(&mut self, artifact: String) {
        self.retry_state.pending_rework = false;
        self.retry_state.implementation_retry_execution = None;
        self.artifact = Some(artifact);
        self.pending_question = None;
        self.finish_attempt(StepStatus::Completed, None);
    }

    pub fn mark_skipped(&mut self) {
        self.artifact = None;
        self.patch = None;
        self.pending_question = None;
        self.finish_started_attempt(StepStatus::Skipped, None);
    }

    pub fn mark_failed(&mut self, error: String) {
        self.finish_attempt(StepStatus::Failed, Some(error));
    }

    pub fn total_elapsed_ms(&self, now: OffsetDateTime) -> u64 {
        self.accumulated_elapsed_ms
            .saturating_add(self.latest_attempt_elapsed_ms(now))
    }

    fn roll_latest_attempt_elapsed(&mut self, now: OffsetDateTime) {
        self.accumulated_elapsed_ms = self
            .accumulated_elapsed_ms
            .saturating_add(self.latest_attempt_elapsed_ms(now));
    }

    fn finish_attempt(&mut self, status: StepStatus, error: Option<String>) {
        self.status = status;
        self.error = error;
        self.completed_at = Some(OffsetDateTime::now_utc());
    }

    fn finish_started_attempt(&mut self, status: StepStatus, error: Option<String>) {
        self.status = status;
        self.error = error;
        if self.started_at.is_some() {
            self.completed_at = Some(OffsetDateTime::now_utc());
        }
    }

    fn latest_attempt_elapsed_ms(&self, now: OffsetDateTime) -> u64 {
        let Some(started_at) = self.started_at else {
            return 0;
        };
        let completed_at = self.completed_at.unwrap_or(now);
        if completed_at < started_at {
            return 0;
        }
        u64::try_from((completed_at - started_at).whole_milliseconds()).unwrap_or(u64::MAX)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskSubtasks {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<PlanGroup>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub parallel: bool,
    pub children: Vec<TaskSubtaskRef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupPhase {
    Preparing,
    Executing,
    Invalidating,
    IntegrationReady,
    Integrating,
    Verified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanMember {
    pub completion: Option<GroupResult>,
    pub retry_input: Option<GroupResult>,
    pub superseded_through: u32,
    pub inherited_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refreshed_digest: Option<String>,
    pub review_override: Option<(u32, crate::workflows::types::ReviewMinimum)>,
    pub outcome: String,
    pub generation: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupBaseline {
    pub sequence: u32,
    pub head: String,
    pub digest: String,
    pub empty: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupResult {
    pub base_head: String,
    pub id: Uuid,
    pub generation: u32,
    pub predecessor: Option<Uuid>,
    pub implementation: u32,
    pub tests: u32,
    pub review: Option<u32>,
    pub git: Option<u32>,
    pub digest: String,
    pub empty: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanGroup {
    pub sequence: u32,
    pub attempt: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    pub markdown_digest: String,
    pub review_override: Option<(u32, crate::workflows::types::ReviewMinimum)>,
    pub assessment_digest: String,
    pub outcomes: Vec<String>,
    pub generation: u32,
    pub prepared: usize,
    pub phase: GroupPhase,
    pub pause: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_order: Option<u64>,
    pub serial_predecessors: Vec<Uuid>,
    pub results: Vec<GroupResult>,
    pub superseded: Vec<GroupResult>,
    pub retry_input: Option<GroupResult>,
    pub integration: Option<GroupResult>,
    pub instructions: String,
}

impl PlanGroup {
    pub(crate) fn awaiting_integration(&self) -> bool {
        matches!(
            self.phase,
            GroupPhase::Preparing
                | GroupPhase::Executing
                | GroupPhase::Invalidating
                | GroupPhase::IntegrationReady
        )
    }
}

impl TaskMetadata {
    pub fn plan_group(&self) -> Option<&PlanGroup> {
        self.subtasks.as_ref()?.workflow.as_ref()
    }

    pub fn plan_member(&self) -> Option<&PlanMember> {
        self.parent_subtask.as_ref()?.workflow.as_ref()
    }

    pub fn automatic_split_recovery(&self) -> Option<&AutomaticSplitRecovery> {
        self.step("plan")?.retry_state.automatic_split.as_ref()
    }

    pub fn in_plan_group(&self) -> bool {
        self.plan_group().is_some() || self.plan_member().is_some()
    }
}

impl TaskSubtasks {
    pub fn is_empty(&self) -> bool {
        self.children.is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskSubtaskRef {
    #[serde(rename = "task_id")]
    pub task_id: Uuid,
    pub index: usize,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskParentSubtask {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<PlanMember>,
    pub parent_task_id: Uuid,
    pub index: usize,
    pub total: usize,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "previous_sibling_task_id")]
    pub previous_sibling_id: Option<Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum AutomationTriggerKind {
    Schedule,
    TrackerIssue,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutomationTrackerIssueIdentity {
    pub connector_id: String,
    pub provider: crate::connectors::TrackerProvider,
    pub remote_id: String,
    pub remote_key: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutomationTaskSource {
    pub rule_id: String,
    pub trigger_kind: AutomationTriggerKind,
    pub fire_key: String,
    pub fired_at: OffsetDateTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracker_issue: Option<AutomationTrackerIssueIdentity>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuxiliaryTranscript {
    pub request: TranscriptRequest,
    pub status: TranscriptStatus,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClassificationFilename {
    #[default]
    LegacyTranscript,
    PlanMarkdown,
}

impl ClassificationFilename {
    fn is_legacy(&self) -> bool {
        matches!(self, Self::LegacyTranscript)
    }

    pub fn filename(self) -> &'static str {
        match self {
            Self::LegacyTranscript => "classification-transcript.md",
            Self::PlanMarkdown => "classification.md",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptRequest {
    Explain {
        number: u32,
        request_id: Uuid,
    },
    Classification {
        invocation: u32,
        #[serde(default, skip_serializing_if = "ClassificationFilename::is_legacy")]
        filename: ClassificationFilename,
    },
    Labeling {
        invocation: u32,
    },
    UiPreview {
        invocation: u32,
    },
}

impl TranscriptRequest {
    pub fn labeling(invocation: u32) -> Self {
        Self::Labeling { invocation }
    }

    pub fn classification(invocation: u32) -> Self {
        Self::Classification {
            invocation,
            filename: ClassificationFilename::PlanMarkdown,
        }
    }

    pub fn filename(self) -> String {
        match self {
            Self::Explain { number, .. } => format!("explain-{number:02}-transcript.md"),
            Self::Classification { filename, .. } => filename.filename().to_owned(),
            Self::Labeling { .. } => "labeling.md".to_owned(),
            Self::UiPreview { .. } => "ui-preview.md".to_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
    TimedOut,
    Interrupted,
}

impl TranscriptStatus {
    pub fn notice(self) -> Option<&'static str> {
        match self {
            Self::Running | Self::Completed => None,
            Self::Failed => Some("failed"),
            Self::Cancelled => Some("cancelled"),
            Self::TimedOut => Some("timed out"),
            Self::Interrupted => Some("interrupted"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskUiPreviewRef {
    pub preview_id: Uuid,
    /// Task-relative snapshot directory, `<git execution dir>/ui-preview`.
    pub snapshot_dir: String,
    pub diff_digest: String,
    pub change_count: usize,
    pub summary: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cache_hit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepExecutionRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_cause: Option<RetryCause>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interactive_import: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<StepStatus>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forecast: Vec<ModelSelection>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requests: Vec<ModelRequest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transcripts: Vec<AuxiliaryTranscript>,
    /// Invocation index in this execution's audit and destination execution sequence.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transcript_routes: Vec<(u32, u32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invocation: Option<Box<StepHarnessInvocationSummary>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_effort: Option<Box<ReviewEffortDecision>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub difficulty: Option<PlanClassification>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labeling: Option<super::PlanLabeling>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_preview: Option<TaskUiPreviewRef>,
    pub sequence: u32,
    pub step_id: String,
    pub attempt: u32,
    #[serde(deserialize_with = "deserialize_execution_directory")]
    pub execution_dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<HarnessRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_label: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifact_paths: Vec<String>,
    pub started_at: OffsetDateTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoChange {
    pub sequence: u32,
    pub head: String,
    pub awaiting_approval: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RetryCause {
    Validation,
    Process,
    Automatic,
    Manual,
    Rework(ReworkTrigger),
}

impl StepExecutionRecord {
    pub(super) fn same_identity(&self, other: &Self) -> bool {
        self.sequence == other.sequence
            && self.step_id == other.step_id
            && self.attempt == other.attempt
            && self.execution_dir == other.execution_dir
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum TaskDeliveryBranchMode {
    #[default]
    CurrentBranch,
    TaskBranch,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskDeliveryOptions {
    pub branch_mode: TaskDeliveryBranchMode,
    pub push: bool,
    pub pull_request: bool,
}

impl TaskDeliveryOptions {
    pub fn current_branch(push: bool) -> Self {
        Self {
            branch_mode: TaskDeliveryBranchMode::CurrentBranch,
            push,
            pull_request: false,
        }
    }

    pub fn task_branch(push: bool) -> Self {
        Self {
            branch_mode: TaskDeliveryBranchMode::TaskBranch,
            push,
            pull_request: false,
        }
    }

    pub fn pull_request() -> Self {
        Self {
            branch_mode: TaskDeliveryBranchMode::TaskBranch,
            push: true,
            pull_request: true,
        }
    }

    pub fn normalized(mut self) -> Self {
        if self.pull_request {
            self.branch_mode = TaskDeliveryBranchMode::TaskBranch;
            self.push = true;
        }
        self
    }

    pub fn set_branch_mode(&mut self, branch_mode: TaskDeliveryBranchMode) {
        self.branch_mode = branch_mode;
        if branch_mode == TaskDeliveryBranchMode::CurrentBranch {
            self.pull_request = false;
        }
    }

    pub fn set_push(&mut self, push: bool) {
        self.push = push;
        if !push {
            self.pull_request = false;
        }
    }

    pub fn set_pull_request(&mut self, pull_request: bool) {
        self.pull_request = pull_request;
        if pull_request {
            self.branch_mode = TaskDeliveryBranchMode::TaskBranch;
            self.push = true;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskGitHubIssueClosure {
    pub repo: GitHubRepo,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue_id: Option<u64>,
    pub issue_number: u64,
    pub issue_url: String,
    pub commit_sha: String,
    pub branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment_url: Option<String>,
    pub closed_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskTrackerClaim {
    pub connector_id: String,
    pub provider: crate::connectors::TrackerProvider,
    pub remote_id: String,
    pub remote_key: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_set: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assigned_to: Option<String>,
    pub claimed_at: OffsetDateTime,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskTrackerPlanSync {
    pub connector_id: String,
    pub provider: crate::connectors::TrackerProvider,
    pub remote_id: String,
    pub remote_key: String,
    pub synced_step_id: String,
    pub synced_sequence: u32,
    pub content_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synced_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment_url: Option<String>,
    pub synced_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockedWorktreeRecovery {
    pub folder: Utf8PathBuf,
    pub steps: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_release: Option<Utf8PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_step: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore_step: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restore_in_progress: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskMetadata {
    /// Distinguishes execution records created with the current ACP-backed
    /// OpenCode integration from preserved pre-removal OpenCode records.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub acp_backed: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub claude_acp_backed: bool,
    pub title: String,
    pub prompt: String,
    #[serde(rename = "task_id")]
    pub id: Uuid,
    pub storage_layout: TaskStorageLayout,
    pub transcript_format: TaskTranscriptFormat,
    pub workflow_id: String,
    pub target: Utf8PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<WorkflowInput>,
    pub kind: TaskKind,
    pub status: TaskStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_recovery: Option<BlockedWorktreeRecovery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_recovery_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dependency_blocker: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub favorite: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracker_source: Option<crate::connectors::TrackerItemSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracker_claim: Option<TaskTrackerClaim>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracker_plan_sync: Option<TaskTrackerPlanSync>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_source: Option<GitHubTaskSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_issue_closure: Option<TaskGitHubIssueClosure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation_source: Option<AutomationTaskSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_options: Option<TaskOptions>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
    pub jobs: usize,
    pub serial: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtasks: Option<TaskSubtasks>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_subtask: Option<TaskParentSubtask>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_delivery: Option<TaskDeliveryOptions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_commit: Option<TaskGitCommit>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previous_deliveries: Vec<PreviousDelivery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<TaskPullRequest>,
    pub steps: Vec<StepTaskMetadata>,
    pub step_executions: Vec<StepExecutionRecord>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pinned_skill_sources: BTreeMap<String, PinnedSkillSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_snapshot: Option<Box<PromptSnapshot>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph: Option<WorkflowGraph>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviousDelivery {
    pub commit: TaskGitCommit,
    pub pull_request: Option<TaskPullRequest>,
    pub succeeded_items: Vec<Uuid>,
}

#[derive(Debug)]
pub(crate) struct TaskDependencyMetadata {
    pub group: Option<PlanGroup>,
    pub previous_deliveries: Vec<PreviousDelivery>,
    pub target: Utf8PathBuf,
    pub status: TaskStatus,
    pub depends_on: Vec<Uuid>,
    pub parent_subtask: Option<TaskParentSubtask>,
    pub git_commit: Option<TaskGitCommit>,
    pub pull_request: Option<TaskPullRequest>,
}

impl TaskMetadata {
    pub(crate) fn is_user_ask(&self) -> bool {
        self.workflow_id == crate::workflows::ASK_WORKFLOW_ID
            && matches!(self.kind, TaskKind::Workflow)
            && self
                .input
                .as_ref()
                .and_then(|i| i.input.as_ref())
                .is_none_or(|value| value.get("audit_codebase").is_none())
    }

    pub fn new(
        workflow_id: impl Into<String>,
        target: Utf8PathBuf,
        input: Option<WorkflowInput>,
        kind: TaskKind,
        jobs: usize,
    ) -> Self {
        let now = OffsetDateTime::now_utc();
        let workflow_id = workflow_id.into();
        let prompt = input
            .as_ref()
            .map(|input| input.user_prompt.clone())
            .unwrap_or_else(|| workflow_id.clone());
        let title = task_title_from_prompt(&prompt);
        Self {
            acp_backed: false,
            claude_acp_backed: false,
            title,
            prompt,
            id: Uuid::new_v4(),
            storage_layout: TaskStorageLayout::ExecutionV1,
            transcript_format: TaskTranscriptFormat::ReadableV3,
            workflow_id,
            target,
            input,
            kind,
            status: TaskStatus::Backlog,
            worktree_recovery: None,
            worktree_recovery_error: None,
            dependency_blocker: None,
            depends_on: Vec::new(),
            labels: Vec::new(),
            favorite: false,
            tracker_source: None,
            tracker_claim: None,
            tracker_plan_sync: None,
            github_source: None,
            github_issue_closure: None,
            automation_source: None,
            runtime_options: None,
            created_at: now,
            updated_at: now,
            jobs,
            serial: false,
            subtasks: None,
            parent_subtask: None,
            git_delivery: None,
            git_commit: None,
            previous_deliveries: Vec::new(),
            pull_request: None,
            steps: Vec::new(),
            step_executions: Vec::new(),
            pinned_skill_sources: BTreeMap::new(),
            prompt_snapshot: None,
            graph: None,
        }
    }

    pub fn touch(&mut self) {
        self.updated_at = OffsetDateTime::now_utc();
    }

    fn uses_provider(
        &self,
        matches_provider: fn(crate::workflows::types::HarnessKind) -> bool,
    ) -> bool {
        self.steps.iter().any(|step| {
            step.harness.is_some_and(matches_provider)
                || step
                    .latest_harness_invocation
                    .as_ref()
                    .is_some_and(|invocation| matches_provider(invocation.harness))
                || step
                    .explanation_usage
                    .iter()
                    .any(|usage| matches_provider(usage.harness))
        }) || self.step_executions.iter().any(|execution| {
            execution
                .invocation
                .as_ref()
                .is_some_and(|invocation| matches_provider(invocation.harness))
                || execution
                    .forecast
                    .iter()
                    .any(|selection| matches_provider(selection.harness))
                || execution
                    .requests
                    .iter()
                    .any(|request| matches_provider(request.selection.harness))
        }) || self.graph.as_ref().is_some_and(|graph| {
            graph.steps().iter().any(|step| {
                matches!(step.kind, crate::workflows::types::StepKind::Harness)
                    && matches_provider(step.harness)
            })
        }) || self
            .runtime_options
            .as_ref()
            .is_some_and(|options| options.uses_provider(matches_provider))
    }

    pub(crate) fn sync_acp_backed_marker(&mut self) {
        use crate::workflows::types::HarnessKind;
        self.acp_backed |= self.uses_provider(HarnessKind::requires_acp_marker);
        self.claude_acp_backed |=
            self.uses_provider(|kind| kind.real_kind() == HarnessKind::Claude);
    }

    pub fn tracker_source(&self) -> Option<crate::connectors::TrackerItemSource> {
        self.tracker_source.clone()
    }

    pub fn set_status(&mut self, status: TaskStatus) {
        self.status = status;
        if status != TaskStatus::Blocked {
            self.dependency_blocker = None;
        }
        self.touch();
    }

    pub(crate) fn set_backlog_workflow(&mut self, workflow_id: &str) {
        if self.workflow_id != workflow_id {
            self.workflow_id = workflow_id.to_owned();
            self.graph = None;
            self.prompt_snapshot = None;
        }
    }

    pub fn step_mut(&mut self, id: &str) -> Result<&mut StepTaskMetadata> {
        self.steps
            .iter_mut()
            .find(|step| step.id == id)
            .ok_or_else(|| anyhow!("task metadata does not contain step '{id}'"))
    }

    pub fn update_step(
        &mut self,
        id: &str,
        update: impl FnOnce(&mut StepTaskMetadata),
    ) -> Result<()> {
        update(self.step_mut(id)?);
        self.sync_step_execution_completion(id);
        self.touch();
        Ok(())
    }

    pub fn step(&self, id: &str) -> Option<&StepTaskMetadata> {
        self.steps.iter().find(|step| step.id == id)
    }

    pub fn ensure_step_auxiliary_artifact(
        &mut self,
        step_id: &str,
        label: impl Into<String>,
        path: impl Into<String>,
        kind: StepAuxiliaryArtifactKind,
    ) -> Result<()> {
        let label = label.into();
        let path = path.into();
        let step = self.step_mut(step_id)?;
        if let Some(existing) = step
            .auxiliary_artifacts
            .iter_mut()
            .find(|artifact| artifact.path == path && artifact.kind == kind)
        {
            existing.label = label;
        } else {
            step.auxiliary_artifacts
                .push(StepAuxiliaryArtifact { label, path, kind });
        }
        self.touch();
        Ok(())
    }

    pub fn record_step_execution_start(
        &mut self,
        step_id: &str,
        attempt: u32,
        started_at: OffsetDateTime,
    ) -> u32 {
        if let Some(record) = self.active_step_execution(step_id, attempt) {
            return record.sequence;
        }
        self.record_execution_start(step_id, attempt, None, None, Vec::new(), started_at)
    }

    pub fn record_artifact_execution_start(
        &mut self,
        step_id: &str,
        attempt: u32,
        role: Option<HarnessRole>,
        display_label: Option<String>,
        artifact_paths: Vec<String>,
        started_at: OffsetDateTime,
    ) -> u32 {
        self.record_execution_start(
            step_id,
            attempt,
            role,
            display_label,
            artifact_paths,
            started_at,
        )
    }

    fn record_execution_start(
        &mut self,
        step_id: &str,
        attempt: u32,
        role: Option<HarnessRole>,
        display_label: Option<String>,
        artifact_paths: Vec<String>,
        started_at: OffsetDateTime,
    ) -> u32 {
        // The public staging API is infallible. An exhausted proposal must
        // never resolve to the existing last execution, even before commit.
        let sequence = self
            .step_executions
            .iter()
            .map(|record| record.sequence)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .unwrap_or(0);
        let directory_label = display_label.as_deref().unwrap_or(step_id);
        let execution_dir = execution_directory_name(sequence, directory_label);
        let retry_cause = if self.workflow_id == "plan_implement_review"
            && step_id == self.active_implementation()
        {
            self.step_mut(step_id).ok().and_then(|s| {
                s.retry_state.next_retry.take().or_else(|| {
                    s.retry_state
                        .rework
                        .as_ref()
                        .filter(|_| attempt == 1)
                        .map(|o| RetryCause::Rework(o.trigger))
                })
            })
        } else {
            None
        };
        self.step_executions.push(StepExecutionRecord {
            retry_cause,
            interactive_import: false,
            outcome: None,
            forecast: Vec::new(),
            requests: Vec::new(),
            transcripts: Default::default(),
            transcript_routes: Default::default(),
            review_effort: None,
            invocation: None,
            difficulty: None,
            labeling: None,
            ui_preview: None,
            sequence,
            step_id: step_id.to_owned(),
            attempt,
            execution_dir,
            role,
            display_label,
            artifact_paths,
            started_at,
            completed_at: None,
        });
        self.touch();
        sequence
    }

    pub(super) fn validate_execution_identities(&self) -> Result<()> {
        let mut sequences = std::collections::HashSet::new();
        let mut directories = std::collections::HashSet::new();
        let mut explanations = std::collections::HashSet::new();
        for record in &self.step_executions {
            let mut filenames = std::collections::HashSet::new();
            let mut invocations = std::collections::HashSet::new();
            for transcript in &record.transcripts {
                let valid = match transcript.request {
                    TranscriptRequest::Explain { number, request_id } => {
                        number > 0 && explanations.insert(request_id)
                    }
                    TranscriptRequest::Classification { invocation, .. } => {
                        record.step_id == "plan" && invocation > 0 && invocations.insert(invocation)
                    }
                    TranscriptRequest::Labeling { invocation } => {
                        record.step_id == "plan" && invocation > 0 && invocations.insert(invocation)
                    }
                    TranscriptRequest::UiPreview { invocation } => {
                        invocation > 0 && invocations.insert(invocation)
                    }
                };
                if !valid || !filenames.insert(transcript.request.filename()) {
                    bail!("invalid transcript in execution {}", record.sequence);
                }
            }
            for &(invocation, destination) in &record.transcript_routes {
                if invocation == 0
                    || !invocations.insert(invocation)
                    || self.execution(destination).is_none()
                {
                    bail!(
                        "invalid transcript destination in execution {}",
                        record.sequence
                    );
                }
            }
            if record.sequence == 0 {
                bail!("execution sequence exhausted");
            }
            if !sequences.insert(record.sequence) {
                bail!("conflicting execution sequence {}", record.sequence);
            }
            if !super::paths::is_execution_directory(&record.execution_dir)
                || !directories.insert(record.execution_dir.to_ascii_lowercase())
            {
                bail!(
                    "invalid or conflicting execution directory {:?}",
                    record.execution_dir
                );
            }
            if let Some(ui_preview) = &record.ui_preview
                && !ui_preview.snapshot_dir.is_empty()
                && !crate::ui_preview_types::valid_relative_path(&ui_preview.snapshot_dir)
            {
                bail!(
                    "invalid UI preview snapshot directory {:?} in execution {}",
                    ui_preview.snapshot_dir,
                    record.sequence
                );
            }
        }
        Ok(())
    }

    pub fn execution(&self, sequence: u32) -> Option<&StepExecutionRecord> {
        if sequence == 0 {
            return None;
        }
        self.step_executions
            .iter()
            .find(|record| record.sequence == sequence)
    }

    pub fn latest_step_execution(&self, step_id: &str) -> Option<&StepExecutionRecord> {
        self.step_executions
            .iter()
            .filter(|record| {
                record.step_id == step_id
                    && self
                        .plan_member()
                        .is_none_or(|p| record.sequence > p.superseded_through)
            })
            .max_by_key(|record| record.sequence)
    }

    pub fn step_execution(&self, step_id: &str, attempt: u32) -> Option<&StepExecutionRecord> {
        self.step_executions
            .iter()
            .rev()
            .find(|record| record.step_id == step_id && record.attempt == attempt)
    }

    pub fn active_step_execution(
        &self,
        step_id: &str,
        attempt: u32,
    ) -> Option<&StepExecutionRecord> {
        let superseded = self.plan_member().map_or(0, |p| p.superseded_through);
        self.step_executions.iter().rev().find(|record| {
            record.step_id == step_id && record.attempt == attempt && record.sequence > superseded
        })
    }

    pub(crate) fn transcript_destination<'a>(
        &'a self,
        owner: &'a StepExecutionRecord,
        invocation: u32,
        role: Option<HarnessRole>,
        started_at: OffsetDateTime,
    ) -> &'a StepExecutionRecord {
        if let Some(destination) = owner
            .transcript_routes
            .iter()
            .find(|(index, _)| *index == invocation)
            .and_then(|(_, sequence)| self.execution(*sequence))
        {
            return destination;
        }
        if role != Some(HarnessRole::ConflictResolution) {
            return owner;
        }
        // Before explicit routes, resolver attempts were numbered independently.
        // A repair can issue multiple invocations within one resolver execution.
        let resolver = format!("{}_conflict_resolution", owner.step_id);
        self.step_executions
            .iter()
            .filter(|e| e.sequence > owner.sequence)
            .take_while(|e| e.step_id != owner.step_id)
            .filter(|e| e.role == role && e.step_id == resolver && e.started_at <= started_at)
            .max_by_key(|e| e.sequence)
            .unwrap_or(owner)
    }

    pub fn add_step_execution_artifact_path(&mut self, sequence: u32, path: impl Into<String>) {
        let path = path.into();
        let mut changed = false;
        if let Some(record) = self
            .step_executions
            .iter_mut()
            .find(|record| record.sequence == sequence)
            && !record
                .artifact_paths
                .iter()
                .any(|existing| existing == &path)
        {
            record.artifact_paths.push(path);
            changed = true;
        }
        if changed {
            self.touch();
        }
    }

    pub fn complete_step_execution(&mut self, sequence: u32, completed_at: OffsetDateTime) {
        let mut changed = false;
        if let Some(record) = self
            .step_executions
            .iter_mut()
            .find(|record| record.sequence == sequence)
        {
            record.completed_at = Some(completed_at);
            changed = true;
        }
        if changed {
            self.touch();
        }
    }

    fn sync_step_execution_completion(&mut self, step_id: &str) {
        let Some(step) = self.step(step_id) else {
            return;
        };
        let Some(completed_at) = step.completed_at else {
            return;
        };
        let attempt = step.attempts;
        // A failure checkpoint waits for a decision about an already failed attempt.
        let outcome = if step.status == StepStatus::WaitingForUser && step.error.is_some() {
            StepStatus::Failed
        } else {
            step.status
        };
        if let Some(record) = self.step_executions.iter_mut().rev().find(|record| {
            record.step_id == step_id && record.attempt == attempt && record.completed_at.is_none()
        }) {
            record.completed_at = Some(completed_at);
            if !record.requests.is_empty() {
                record.outcome = Some(outcome);
            }
        }
    }
}

fn execution_directory_name(sequence: u32, label: &str) -> String {
    let mut slug = String::with_capacity(label.len());
    let mut separator_pending = false;
    for ch in label.chars() {
        if ch.is_ascii_alphanumeric() {
            if separator_pending && !slug.is_empty() {
                slug.push('-');
            }
            slug.push(ch.to_ascii_lowercase());
            separator_pending = false;
        } else {
            separator_pending = true;
        }
    }
    if slug.is_empty() {
        slug.push_str("step");
    }
    format!("{sequence:02}-{slug}")
}

fn deserialize_execution_directory<'de, D>(deserializer: D) -> std::result::Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let execution_dir = String::deserialize(deserializer)?;
    if super::paths::is_execution_directory(&execution_dir) {
        Ok(execution_dir)
    } else {
        Err(serde::de::Error::custom(format!(
            "execution directory must be one safe relative path component: {execution_dir:?}"
        )))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskGitCommit {
    pub sha: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub committed_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskPullRequest {
    pub url: String,
    pub number: u64,
    pub branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_branch: Option<String>,
    pub created_at: OffsetDateTime,
}

fn task_title_from_prompt(prompt: &str) -> String {
    crate::task_titles::prompt_title_from_markdown(prompt)
        .unwrap_or_else(|| "Untitled task".to_owned())
}

#[cfg(test)]
#[path = "tests/metadata.rs"]
mod ownership_tests;

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn github_issue_closure_is_backward_compatible_and_round_trips() {
        // Legacy JSON without the optional field deserializes.
        let mut metadata =
            TaskMetadata::new("ask", Utf8PathBuf::from("."), None, TaskKind::Workflow, 1);
        let legacy = serde_json::to_value(&metadata).unwrap();
        assert!(legacy.get("github_issue_closure").is_none(), "{legacy}");
        let parsed: TaskMetadata = serde_json::from_value(legacy).unwrap();
        assert!(parsed.github_issue_closure.is_none());

        let closure = TaskGitHubIssueClosure {
            repo: GitHubRepo::parse("owner/repo").unwrap(),
            issue_id: Some(101),
            issue_number: 7,
            issue_url: "https://github.com/owner/repo/issues/7".to_owned(),
            commit_sha: "abc123".to_owned(),
            branch: "main".to_owned(),
            comment_url: Some("https://github.com/owner/repo/issues/7#issuecomment-1".to_owned()),
            closed_at: OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap(),
        };
        metadata.github_issue_closure = Some(closure.clone());
        let value = serde_json::to_value(&metadata).unwrap();
        assert!(value.get("github_issue_closure").is_some(), "{value}");
        let round_tripped: TaskMetadata = serde_json::from_value(value).unwrap();
        assert_eq!(round_tripped.github_issue_closure, Some(closure));

        // Connector state without closed_issue_links also deserializes.
        let state_value = serde_json::json!({
            "version": 1,
            "ignored_remote_ids": [],
            "started_item_links": {},
            "created_item_links": {}
        });
        let state: crate::connectors::ConnectorState = serde_json::from_value(state_value).unwrap();
        assert!(state.closed_issue_links.is_empty());
        let mut state_with_link = state.clone();
        state_with_link.closed_issue_links.insert(
            metadata.id,
            crate::connectors::CodeHostClosedIssueLink {
                provider: crate::connectors::CodeHostProvider::GitHub,
                repo: GitHubRepo::parse("owner/repo").unwrap(),
                task_id: metadata.id,
                issue_id: Some(101),
                issue_number: 7,
                issue_url: "https://github.com/owner/repo/issues/7".to_owned(),
                commit_sha: "abc123".to_owned(),
                branch: "main".to_owned(),
                comment_url: None,
                closed_at: OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap(),
            },
        );
        let state_json = serde_json::to_value(&state_with_link).unwrap();
        let state_round_tripped: crate::connectors::ConnectorState =
            serde_json::from_value(state_json).unwrap();
        assert_eq!(state_round_tripped.closed_issue_links.len(), 1);
    }

    #[test]
    fn github_issue_closure_survives_runtime_metadata_preservation() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut metadata =
            TaskMetadata::new("ask", root.to_path_buf(), None, TaskKind::Workflow, 1);
        let closure = TaskGitHubIssueClosure {
            repo: GitHubRepo::parse("owner/repo").unwrap(),
            issue_id: Some(101),
            issue_number: 7,
            issue_url: "https://github.com/owner/repo/issues/7".to_owned(),
            commit_sha: "abc123".to_owned(),
            branch: "main".to_owned(),
            comment_url: None,
            closed_at: OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap(),
        };
        let store = crate::artifacts::ArtifactStore::create(&root, &metadata).unwrap();
        metadata.github_issue_closure = Some(closure.clone());
        store.replace_metadata(&metadata).unwrap();
        // A stale runtime copy without the closure must not drop it.
        let mut stale = store.read_metadata().unwrap();
        stale.github_issue_closure = None;
        stale.title = "Updated title".to_owned();
        store
            .write_runtime_metadata_preserving_user_fields(&mut stale)
            .unwrap();
        let persisted = store.read_metadata().unwrap();
        assert_eq!(persisted.github_issue_closure, Some(closure));
    }

    #[test]
    fn task_metadata_rejects_removed_generation_and_round_trips_supported_variants() {
        let mut removed = serde_json::to_value(TaskMetadata::new(
            "generated",
            Utf8PathBuf::from("."),
            None,
            TaskKind::Workflow,
            1,
        ))
        .expect("task metadata json");
        let removed = removed.as_object_mut().expect("task metadata object");
        removed.insert("kind".to_owned(), json!("workflow_generation"));
        removed.insert("workflow_name".to_owned(), json!("generated"));
        removed.insert("source_repo".to_owned(), json!("."));
        assert!(
            serde_json::from_value::<TaskMetadata>(serde_json::Value::Object(removed.clone()))
                .is_err()
        );

        for kind in [
            TaskKind::Workflow,
            TaskKind::SubtaskGroup {
                title: "subtasks".to_owned(),
            },
        ] {
            let metadata = TaskMetadata::new("ask", Utf8PathBuf::from("."), None, kind.clone(), 1);
            let value = serde_json::to_value(&metadata).expect("task metadata json");
            let parsed: TaskMetadata =
                serde_json::from_value(value).expect("supported task metadata");
            assert_eq!(parsed.kind, kind);
        }
    }

    #[test]
    fn harness_invocation_actual_empty_and_merge_missing() {
        let mut actual = HarnessInvocationActual::default();
        assert!(actual.is_empty());

        let pool_instance_id = Uuid::new_v4();
        actual.merge_missing(HarnessInvocationActual {
            approval: None,
            thread_id: Some("thread-existing".to_owned()),
            turn_id: None,
            model: Some("gpt-5".to_owned()),
            effort: Some("medium".to_owned()),
            service_tier: None,
            provider: Some("openai".to_owned()),
            codex_process_key: Some("pool-key".to_owned()),
            codex_process_cwd: Some(Utf8PathBuf::from("worktree")),
            codex_process_pid: Some(42),
            codex_pool_instance_id: Some(pool_instance_id),
        });

        assert!(!actual.is_empty());
        assert_eq!(actual.thread_id.as_deref(), Some("thread-existing"));
        assert_eq!(actual.turn_id, None);
        assert_eq!(actual.model.as_deref(), Some("gpt-5"));
        assert_eq!(actual.codex_process_pid, Some(42));
        assert_eq!(actual.codex_pool_instance_id, Some(pool_instance_id));

        let replacement_pool_instance_id = Uuid::new_v4();
        actual.merge_missing(HarnessInvocationActual {
            approval: None,
            thread_id: Some("thread-replacement".to_owned()),
            turn_id: Some("turn-filled".to_owned()),
            model: Some("gpt-5.1".to_owned()),
            effort: None,
            service_tier: None,
            provider: None,
            codex_process_key: None,
            codex_process_cwd: None,
            codex_process_pid: Some(99),
            codex_pool_instance_id: Some(replacement_pool_instance_id),
        });

        assert_eq!(actual.thread_id.as_deref(), Some("thread-existing"));
        assert_eq!(actual.turn_id.as_deref(), Some("turn-filled"));
        assert_eq!(actual.model.as_deref(), Some("gpt-5"));
        assert_eq!(actual.codex_process_pid, Some(42));
        assert_eq!(actual.codex_pool_instance_id, Some(pool_instance_id));
    }

    #[test]
    fn task_metadata_rejects_legacy_run_field_names() {
        let task_id = Uuid::new_v4();
        let mut value = serde_json::to_value(TaskMetadata::new(
            "ask",
            Utf8PathBuf::from("."),
            None,
            TaskKind::Workflow,
            1,
        ))
        .expect("metadata json");
        let object = value.as_object_mut().expect("metadata object");
        object.remove("task_id");
        object.insert("run_id".to_owned(), json!(task_id));

        assert!(serde_json::from_value::<TaskMetadata>(value).is_err());

        let subtask_id = Uuid::new_v4();
        assert!(
            serde_json::from_value::<TaskSubtaskRef>(json!({
                "run_id": subtask_id,
                "index": 0,
                "title": "child"
            }))
            .is_err()
        );

        let parent_task_id = Uuid::new_v4();
        let parent: TaskParentSubtask = serde_json::from_value(json!({
            "parent_task_id": parent_task_id,
            "index": 1,
            "total": 2,
            "title": "child"
        }))
        .expect("current parent subtask");
        assert_eq!(parent.parent_task_id, parent_task_id);
    }

    #[test]
    fn task_metadata_serializes_task_field_names() {
        let task_id = Uuid::new_v4();
        let subtask_id = Uuid::new_v4();
        let parent_task_id = Uuid::new_v4();
        let mut metadata =
            TaskMetadata::new("ask", Utf8PathBuf::from("."), None, TaskKind::Workflow, 1);
        metadata.id = task_id;
        metadata.subtasks = Some(TaskSubtasks {
            workflow: None,
            parallel: false,
            children: vec![TaskSubtaskRef {
                task_id: subtask_id,
                index: 0,
                title: "child".to_owned(),
            }],
        });
        metadata.parent_subtask = Some(TaskParentSubtask {
            workflow: None,
            parent_task_id,
            index: 0,
            total: 1,
            title: "child".to_owned(),
            previous_sibling_id: None,
        });

        let value = serde_json::to_value(metadata).expect("metadata json");
        assert_eq!(value["task_id"], json!(task_id));
        assert!(value.get("run_id").is_none());
        assert_eq!(
            value["subtasks"]["children"][0]["task_id"],
            json!(subtask_id)
        );
        assert!(value["subtasks"]["children"][0].get("run_id").is_none());
        assert_eq!(
            value["parent_subtask"]["parent_task_id"],
            json!(parent_task_id)
        );
        assert!(value["parent_subtask"].get("parent_run_id").is_none());
    }

    #[test]
    fn task_metadata_records_simple_and_artifact_execution_starts() {
        let mut metadata =
            TaskMetadata::new("ask", Utf8PathBuf::from("."), None, TaskKind::Workflow, 1);
        let simple_started_at = OffsetDateTime::from_unix_timestamp(1_700_000_000)
            .expect("valid simple start timestamp");
        let artifact_started_at = OffsetDateTime::from_unix_timestamp(1_700_000_001)
            .expect("valid artifact start timestamp");

        let simple_sequence = metadata.record_step_execution_start("plan", 1, simple_started_at);
        let artifact_sequence = metadata.record_artifact_execution_start(
            "review",
            2,
            Some(HarnessRole::WorkflowReview),
            Some("Review / Output".to_owned()),
            vec!["review.md".to_owned()],
            artifact_started_at,
        );

        assert_eq!(simple_sequence, 1);
        assert_eq!(artifact_sequence, 2);
        assert_eq!(
            metadata.step_executions,
            vec![
                StepExecutionRecord {
                    retry_cause: None,
                    interactive_import: false,
                    outcome: None,
                    forecast: Vec::new(),
                    requests: Vec::new(),
                    transcripts: Default::default(),
                    transcript_routes: Default::default(),
                    review_effort: None,
                    invocation: None,
                    difficulty: None,
                    labeling: None,
                    ui_preview: None,
                    sequence: 1,
                    step_id: "plan".to_owned(),
                    attempt: 1,
                    execution_dir: "01-plan".to_owned(),
                    role: None,
                    display_label: None,
                    artifact_paths: Vec::new(),
                    started_at: simple_started_at,
                    completed_at: None,
                },
                StepExecutionRecord {
                    retry_cause: None,
                    interactive_import: false,
                    outcome: None,
                    forecast: Vec::new(),
                    requests: Vec::new(),
                    transcripts: Default::default(),
                    transcript_routes: Default::default(),
                    review_effort: None,
                    invocation: None,
                    difficulty: None,
                    labeling: None,
                    ui_preview: None,
                    sequence: 2,
                    step_id: "review".to_owned(),
                    attempt: 2,
                    execution_dir: "02-review-output".to_owned(),
                    role: Some(HarnessRole::WorkflowReview),
                    display_label: Some("Review / Output".to_owned()),
                    artifact_paths: vec!["review.md".to_owned()],
                    started_at: artifact_started_at,
                    completed_at: None,
                },
            ]
        );
    }

    #[test]
    fn task_delivery_options_default_to_unpublished_current_branch() {
        assert_eq!(
            TaskDeliveryOptions::default(),
            TaskDeliveryOptions::current_branch(false)
        );
    }

    #[test]
    fn task_metadata_rejects_unsafe_execution_directories() {
        let mut metadata =
            TaskMetadata::new("ask", Utf8PathBuf::from("."), None, TaskKind::Workflow, 1);
        metadata.record_step_execution_start("plan", 1, OffsetDateTime::now_utc());
        let value = serde_json::to_value(metadata).expect("metadata json");

        serde_json::from_value::<TaskMetadata>(value.clone())
            .expect("generated execution directory should be valid");

        for execution_dir in [
            "",
            ".",
            "..",
            "../escape",
            "nested/escape",
            r"nested\escape",
            "/absolute",
            r"C:\absolute",
            "C:relative",
            "bad\0name",
            "history",
            "attachments",
            "NUL.log",
            "trailing.",
        ] {
            let mut unsafe_value = value.clone();
            unsafe_value["step_executions"][0]["execution_dir"] = json!(execution_dir);

            let error = serde_json::from_value::<TaskMetadata>(unsafe_value)
                .expect_err("unsafe execution directory should be rejected");
            assert!(
                error.to_string().contains("execution directory"),
                "unexpected error for {execution_dir:?}: {error}"
            );
        }
    }

    #[test]
    fn task_metadata_new_derives_title_from_first_markdown_sentence() {
        let metadata = TaskMetadata::new(
            "ask",
            Utf8PathBuf::from("."),
            Some(WorkflowInput {
                user_prompt: "## Fix **metadata** titles. Then update docs.".to_owned(),
                target: Utf8PathBuf::from("."),
                input: None,
                image_attachments: Vec::new(),
            }),
            TaskKind::Workflow,
            1,
        );

        assert_eq!(metadata.title, "Fix metadata titles");
    }

    #[test]
    fn task_metadata_favorite_defaults_false_round_trips_true_and_skips_false() {
        let mut metadata =
            TaskMetadata::new("ask", Utf8PathBuf::from("."), None, TaskKind::Workflow, 1);

        let mut value = serde_json::to_value(&metadata).expect("metadata json");
        assert!(value.get("favorite").is_none());

        let parsed: TaskMetadata =
            serde_json::from_value(value.clone()).expect("metadata without favorite");
        assert!(!parsed.favorite);

        metadata.favorite = true;
        value = serde_json::to_value(&metadata).expect("metadata json");
        assert_eq!(value["favorite"], json!(true));

        let parsed: TaskMetadata = serde_json::from_value(value).expect("metadata with favorite");
        assert!(parsed.favorite);

        metadata.favorite = false;
        value = serde_json::to_value(&metadata).expect("metadata json");
        assert!(value.get("favorite").is_none());
    }

    #[test]
    fn task_metadata_missing_step_executions_fails_deserialization() {
        let mut value = serde_json::to_value(TaskMetadata::new(
            "ask",
            Utf8PathBuf::from("."),
            None,
            TaskKind::Workflow,
            1,
        ))
        .expect("metadata json");
        value
            .as_object_mut()
            .expect("metadata object")
            .remove("step_executions");

        assert!(serde_json::from_value::<TaskMetadata>(value).is_err());
    }

    #[test]
    fn task_metadata_preserves_empty_step_executions() {
        let current = TaskMetadata::new("ask", Utf8PathBuf::from("."), None, TaskKind::Workflow, 1);
        let current_value = serde_json::to_value(&current).expect("current metadata json");
        assert_eq!(current_value["step_executions"], json!([]));

        let parsed_current: TaskMetadata =
            serde_json::from_value(current_value).expect("current metadata");
        assert_eq!(parsed_current.step_executions, Vec::new());
    }

    #[test]
    fn task_metadata_runtime_options_round_trips_when_present_or_absent() {
        let mut metadata =
            TaskMetadata::new("ask", Utf8PathBuf::from("."), None, TaskKind::Workflow, 1);
        let options = TaskOptions::serial().with_labels(["review".to_owned()]);
        metadata.runtime_options = Some(options.clone());

        let mut value = serde_json::to_value(&metadata).expect("metadata json");
        assert!(value.get("runtime_options").is_some());
        let parsed: TaskMetadata =
            serde_json::from_value(value.clone()).expect("metadata with runtime options");
        assert_eq!(parsed.runtime_options, Some(options));

        value
            .as_object_mut()
            .expect("metadata object")
            .remove("runtime_options");
        let parsed: TaskMetadata =
            serde_json::from_value(value).expect("metadata without runtime options");
        assert!(parsed.runtime_options.is_none());
    }

    #[test]
    fn task_metadata_pinned_skill_sources_round_trip_and_default_empty() {
        let mut metadata =
            TaskMetadata::new("ask", Utf8PathBuf::from("."), None, TaskKind::Workflow, 1);
        metadata.pinned_skill_sources.insert(
            "plan".to_owned(),
            PinnedSkillSource {
                name: "source-skill".to_owned(),
                path: Utf8PathBuf::from("C:/repo/.agents/skills/source-skill/SKILL.md"),
                content_sha256: "5b87aeb4871f58b2ca367525e36c307c9ac9262d89084ecbb87ae0017f63b306"
                    .to_owned(),
            },
        );

        let mut value = serde_json::to_value(&metadata).expect("metadata json");
        assert!(value.get("pinned_skill_sources").is_some());
        let parsed: TaskMetadata =
            serde_json::from_value(value.clone()).expect("metadata with pinned skill sources");
        assert_eq!(parsed.pinned_skill_sources, metadata.pinned_skill_sources);

        value
            .as_object_mut()
            .expect("metadata object")
            .remove("pinned_skill_sources");
        let parsed: TaskMetadata =
            serde_json::from_value(value).expect("metadata without pinned skill sources");
        assert!(parsed.pinned_skill_sources.is_empty());
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewEffortDecision {
    pub review_step: String,
    pub index: usize,
    pub mode: crate::harness_config::ReviewReworkEffort,
    pub harness: HarnessKind,
    pub model: Option<String>,
    pub baseline: Option<String>,
    pub requested: Option<String>,
    pub manual: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escalation_from: Option<String>,
    pub increased: bool,
    pub reason: String,
    pub highs: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionOrigin {
    Profile,
    RoleOverride,
    StepOverride,
    Diagram,
    TaskApproval,
    Catalog,
    Provider,
    Rework,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelSelection {
    pub step: String,
    pub role: Option<HarnessRole>,
    pub plan: Option<u32>,
    pub difficulty: Option<Difficulty>,
    pub manual: bool,
    pub harness: HarnessKind,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub provider_origin: SelectionOrigin,
    pub model_origin: SelectionOrigin,
    pub effort_origin: SelectionOrigin,
    pub fallback: Option<String>,
    pub rework: Option<Box<ReviewEffortDecision>>,
    /// A built-in Review step disabled by the task's saved minimum.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disabled: bool,
}

/// A snapshot from one provider turn, independent of usage attribution.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectionEvidence {
    pub provider: Option<HarnessKind>,
    pub turn: Option<String>,
    pub thread_default: Option<String>,
    pub backend: Option<String>,
    pub model: Option<String>,
    pub model_id: Option<String>,
    pub effort: Option<String>,
    pub managed: bool,
    pub fallback: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelRequest {
    pub owner: u32,
    pub index: u32,
    pub selection: ModelSelection,
    pub status: HarnessInvocationStatus,
    pub evidence: Option<SelectionEvidence>,
}
