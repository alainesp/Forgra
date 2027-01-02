use crate::{
    bounded_process::{
        DOCTOR_PROBE_TIMEOUT, ProcessOptions, ProcessTermination, run_async_command,
    },
    commands::muse_command,
    json_object::JsonObject,
};
use serde::{Deserialize, Deserializer, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;

const NO_USAGE_REASON: &str = "server_sent_no_usage";
pub(crate) const MUSE_LIMITS_TIMEOUT: Duration = Duration::from_secs(15);
const MUSE_USAGE_CACHE_VERSION: u32 = 1;
const CACHE_FLUSH_TIMEOUT: Duration = Duration::from_secs(1);
const TIMESTAMP_ONLY_WRITE_THROTTLE_MS: i64 = 60_000;
const MAX_NAME_LEN: usize = 80;

// The upstream launcher's `muse --version` prefix ("Muse Code ") is external
// product text, intentionally independent of Forgra's "Muse" provider label.

async fn output(
    exe: &Path,
    root: &Path,
    args: &[&str],
    timeout: Duration,
    temp_context: &crate::repo_temp::ProbeTempContext,
) -> Option<Vec<u8>> {
    let mut cmd = muse_command(exe);
    temp_context.apply_tokio(&mut cmd);
    cmd.args(args).current_dir(root);
    let result = run_async_command(
        cmd,
        "Muse diagnostic",
        ProcessOptions {
            deadline: Instant::now() + timeout,
            timeout,
            termination: ProcessTermination::ProcessTree,
        },
        None,
    )
    .await
    .ok()?;
    (result.status.success() && result.stdout.len() <= 65536).then_some(result.stdout)
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
struct Usage {
    schema_version: u32,
    // Without a default, deserialize_with requires the key even though null is valid.
    #[serde(deserialize_with = "nullable_object")]
    allowance: Option<Allowance>,
    #[serde(default)]
    reason: serde_json::Value,
}

fn nullable_object<'de, T, D>(deserializer: D) -> Result<Option<T>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Ok(Option::<JsonObject<T>>::deserialize(deserializer)?.map(|JsonObject(value)| value))
}

// CLI responses tolerate additive fields; the persisted cache uses the strict
// `StoredAllowance` record below instead of serializing this type.
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Allowance {
    tier: Option<String>,
    as_of_ms: i64,
    #[serde(default, deserialize_with = "nullable_object")]
    window: Option<Window>,
    #[serde(default, deserialize_with = "nullable_object")]
    weekly: Option<Window>,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Window {
    used_percent: f64,
    resets_at_ms: i64,
    window_duration_mins: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ObservedUsage {
    pub(crate) allowance: Allowance,
    pub(crate) tier_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LiveUsageBroadcast {
    pub(crate) observed: ObservedUsage,
    pub(crate) from_live_msp: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RefreshOutcome {
    pub(crate) outcome: UsageOutcome,
    pub(crate) cached: Option<Allowance>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum UsageOutcome {
    Reading(Allowance),
    NoUsage,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum CacheLoad {
    Missing,
    Active(ObservedUsage),
    Expired,
    InvalidOrUnsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SaveOutcome {
    Saved,
    Unchanged,
    SkippedOlder,
    Untouched,
    Failed,
}

impl UsageOutcome {
    fn into_reading(self) -> Option<Allowance> {
        match self {
            Self::Reading(allowance) => Some(allowance),
            Self::NoUsage | Self::Unavailable => None,
        }
    }
}

impl Allowance {
    #[cfg(test)]
    pub(crate) fn fixture(
        tier: Option<&str>,
        as_of_ms: i64,
        five_hour: Option<(f64, i64)>,
        weekly: Option<(f64, i64)>,
    ) -> Self {
        let window = |(used_percent, resets_at_ms)| Window {
            used_percent,
            resets_at_ms,
            window_duration_mins: None,
        };
        Self {
            tier: tier.map(str::to_owned),
            as_of_ms,
            window: five_hour.map(window),
            weekly: weekly.map(window),
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture_with_duration(
        tier: Option<&str>,
        as_of_ms: i64,
        five_hour: Option<(f64, i64, u64)>,
        weekly: Option<(f64, i64)>,
    ) -> Self {
        let mut allowance = Self::fixture(tier, as_of_ms, None, weekly);
        allowance.window = five_hour.map(|(used_percent, resets_at_ms, duration_mins)| Window {
            used_percent,
            resets_at_ms,
            window_duration_mins: Some(duration_mins),
        });
        allowance
    }

    pub(crate) fn tier(&self) -> Option<&str> {
        self.tier.as_deref()
    }
    pub(crate) fn as_of_ms(&self) -> i64 {
        self.as_of_ms
    }
    pub(crate) fn five_hour(&self) -> Option<&Window> {
        self.window.as_ref()
    }
    pub(crate) fn weekly(&self) -> Option<&Window> {
        self.weekly.as_ref()
    }
    pub(crate) fn has_active_window(&self, now: i64) -> bool {
        [self.window.as_ref(), self.weekly.as_ref()]
            .into_iter()
            .flatten()
            .any(|window| window.resets_at_ms > now.max(self.as_of_ms))
    }
    pub(crate) fn label(&self, now: i64) -> String {
        let mut windows = Vec::new();
        for (label, window) in [("5h", &self.window), ("weekly", &self.weekly)] {
            if let Some(w) = window
                && w.resets_at_ms > now.max(self.as_of_ms)
            {
                windows.push(format!("{label} {}% used", w.used_percent));
            }
        }
        windows.join(", ")
    }
    pub(crate) fn stale(&self, now: i64) -> bool {
        now.saturating_sub(self.as_of_ms) > 300_000
    }
}

impl Window {
    pub(crate) fn used_percent(&self) -> f64 {
        self.used_percent
    }
    pub(crate) fn resets_at_ms(&self) -> i64 {
        self.resets_at_ms
    }
    pub(crate) fn duration_mins(&self) -> Option<u64> {
        self.window_duration_mins
    }
}

fn parse(bytes: &[u8], now: i64) -> UsageOutcome {
    let Ok(JsonObject(response)) = serde_json::from_slice::<JsonObject<Usage>>(bytes) else {
        return UsageOutcome::Unavailable;
    };
    if response.schema_version != 1 {
        return UsageOutcome::Unavailable;
    }
    let Some(a) = response.allowance else {
        return if response.reason.as_str() == Some(NO_USAGE_REASON) {
            UsageOutcome::NoUsage
        } else {
            UsageOutcome::Unavailable
        };
    };
    validate_allowance(a, now)
}

fn valid_name(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= MAX_NAME_LEN && !value.chars().any(char::is_control)
}

fn validate_window_shape(window: &Window) -> bool {
    window.used_percent.is_finite()
        && window.used_percent >= 0.0
        && window.window_duration_mins.is_none_or(|mins| mins > 0)
}

fn validate_allowance_shape(a: &Allowance) -> bool {
    a.tier.as_deref().is_none_or(valid_name)
        && [a.window.as_ref(), a.weekly.as_ref()]
            .into_iter()
            .flatten()
            .all(validate_window_shape)
}

fn validate_observed_shape(observed: &ObservedUsage) -> bool {
    validate_allowance_shape(&observed.allowance)
        && observed.tier_id.as_deref().is_none_or(valid_name)
}

fn validate_allowance(a: Allowance, now: i64) -> UsageOutcome {
    if !(now.saturating_sub(300_000)..=now.saturating_add(30_000)).contains(&a.as_of_ms)
        || !validate_allowance_shape(&a)
        || !a.has_active_window(now)
    {
        return UsageOutcome::Unavailable;
    }
    UsageOutcome::Reading(a)
}

pub(crate) fn now() -> i64 {
    (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

async fn read(
    exe: &Path,
    root: &Path,
    timeout: Duration,
    temp_context: &crate::repo_temp::ProbeTempContext,
) -> UsageOutcome {
    let Some(bytes) = output(exe, root, &["usage", "--json"], timeout, temp_context).await else {
        return UsageOutcome::Unavailable;
    };
    parse(&bytes, now())
}

pub(super) async fn reading(
    exe: &Path,
    root: &Path,
    temp_context: &crate::repo_temp::ProbeTempContext,
) -> Option<Allowance> {
    read(exe, root, DOCTOR_PROBE_TIMEOUT, temp_context)
        .await
        .into_reading()
}

fn parse_msp_window(value: &serde_json::Value, duration_required: bool) -> Option<Window> {
    if !value.is_object() {
        return None;
    }
    let used_percent = value.get("usedPercent")?.as_f64()?;
    if !used_percent.is_finite() || used_percent < 0.0 {
        return None;
    }
    let resets_at_ms = value.get("resetsAtMs")?.as_i64()?;
    let window_duration_mins = if duration_required {
        let mins = value.get("windowDurationMins")?.as_u64()?;
        if mins == 0 {
            return None;
        }
        Some(mins)
    } else {
        None
    };
    Some(Window {
        used_percent,
        resets_at_ms,
        window_duration_mins,
    })
}

/// Parse the stable MSP `usage/changed` notification params. The wire payload
/// is `SubscriptionUsage`, the same shape as `usage/read`'s `usage` member.
fn parse_msp_notification(params: &serde_json::Value, now: i64) -> Option<ObservedUsage> {
    if !params.is_object() {
        return None;
    }
    let as_of_ms = params.get("observedAtMs")?.as_i64()?;
    let tier_id = match params.get("tier") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(tier)) if valid_name(tier) => Some(tier.clone()),
        Some(_) => return None,
    };
    let optional_window = |key: &str, duration_required: bool| match params.get(key) {
        None | Some(serde_json::Value::Null) => None,
        Some(value) => parse_msp_window(value, duration_required),
    };
    let window = optional_window("window", true);
    let weekly = optional_window("weekly", false);
    let allowance = Allowance {
        tier: None,
        as_of_ms,
        window,
        weekly,
    };
    match validate_allowance(allowance, now) {
        UsageOutcome::Reading(allowance) => Some(ObservedUsage { allowance, tier_id }),
        UsageOutcome::NoUsage | UsageOutcome::Unavailable => None,
    }
}

// Dedicated strict cache records: CLI and MSP parsing tolerate additive fields,
// but a persisted cache with unknown or invalid members must be left untouched.
#[derive(Deserialize, Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredAllowance {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tier: Option<String>,
    as_of_ms: i64,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable_object"
    )]
    window: Option<StoredWindow>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable_object"
    )]
    weekly: Option<StoredWindow>,
}

#[derive(Deserialize, Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredWindow {
    used_percent: f64,
    resets_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    window_duration_mins: Option<u64>,
}

#[derive(Deserialize, Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PersistedMuseUsage {
    version: u32,
    allowance: StoredAllowance,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tier_id: Option<String>,
}

impl From<&Window> for StoredWindow {
    fn from(window: &Window) -> Self {
        Self {
            used_percent: window.used_percent,
            resets_at_ms: window.resets_at_ms,
            window_duration_mins: window.window_duration_mins,
        }
    }
}

impl From<StoredWindow> for Window {
    fn from(window: StoredWindow) -> Self {
        Self {
            used_percent: window.used_percent,
            resets_at_ms: window.resets_at_ms,
            window_duration_mins: window.window_duration_mins,
        }
    }
}

impl From<&Allowance> for StoredAllowance {
    fn from(allowance: &Allowance) -> Self {
        Self {
            tier: allowance.tier.clone(),
            as_of_ms: allowance.as_of_ms,
            window: allowance.window.as_ref().map(StoredWindow::from),
            weekly: allowance.weekly.as_ref().map(StoredWindow::from),
        }
    }
}

impl From<StoredAllowance> for Allowance {
    fn from(allowance: StoredAllowance) -> Self {
        Self {
            tier: allowance.tier,
            as_of_ms: allowance.as_of_ms,
            window: allowance.window.map(Window::from),
            weekly: allowance.weekly.map(Window::from),
        }
    }
}

impl PersistedMuseUsage {
    fn from_observed(observed: &ObservedUsage) -> Self {
        Self {
            version: MUSE_USAGE_CACHE_VERSION,
            allowance: StoredAllowance::from(&observed.allowance),
            tier_id: observed.tier_id.clone(),
        }
    }

    fn into_observed(self) -> ObservedUsage {
        ObservedUsage {
            allowance: Allowance::from(self.allowance),
            tier_id: self.tier_id,
        }
    }
}

fn reconcile_display_tier(
    observed_tier: Option<String>,
    observed_tier_id: Option<&str>,
    existing_tier: Option<String>,
    existing_tier_id: Option<&str>,
) -> Option<String> {
    if observed_tier.is_some() {
        return observed_tier;
    }
    if existing_tier_id.is_none() || observed_tier_id == existing_tier_id {
        existing_tier
    } else {
        None
    }
}

fn merge_observed(
    existing: Option<&ObservedUsage>,
    observed: ObservedUsage,
) -> Option<ObservedUsage> {
    let Some(existing) = existing else {
        return Some(observed);
    };
    if observed.allowance.as_of_ms < existing.allowance.as_of_ms {
        return None;
    }
    let display_tier = reconcile_display_tier(
        observed.allowance.tier.clone(),
        observed.tier_id.as_deref(),
        existing.allowance.tier.clone(),
        existing.tier_id.as_deref(),
    );
    let tier_id = observed
        .tier_id
        .clone()
        .or_else(|| existing.tier_id.clone());
    let mut allowance = observed.allowance;
    allowance.tier = display_tier;
    Some(ObservedUsage { allowance, tier_id })
}

enum RecordLoad {
    Missing,
    Valid(ObservedUsage),
    Invalid,
}

fn read_record(path: &Path) -> RecordLoad {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return RecordLoad::Missing,
        Err(_) => return RecordLoad::Invalid,
    };
    let Ok(persisted) = serde_json::from_slice::<PersistedMuseUsage>(&bytes) else {
        return RecordLoad::Invalid;
    };
    if persisted.version != MUSE_USAGE_CACHE_VERSION {
        return RecordLoad::Invalid;
    }
    let observed = persisted.into_observed();
    if !validate_observed_shape(&observed) {
        return RecordLoad::Invalid;
    }
    RecordLoad::Valid(observed)
}

pub(crate) fn load_cached_at(path: &Path, now: i64) -> CacheLoad {
    match read_record(path) {
        RecordLoad::Missing => CacheLoad::Missing,
        RecordLoad::Invalid => CacheLoad::InvalidOrUnsupported,
        RecordLoad::Valid(observed) => {
            if observed.allowance.has_active_window(now) {
                CacheLoad::Active(observed)
            } else {
                CacheLoad::Expired
            }
        }
    }
}

fn load_cached_active_at(path: &Path, now: i64) -> Option<Allowance> {
    match load_cached_at(path, now) {
        CacheLoad::Active(observed) => Some(observed.allowance),
        CacheLoad::Missing | CacheLoad::Expired | CacheLoad::InvalidOrUnsupported => None,
    }
}

static CACHE_SAVE_LOCK: Mutex<()> = Mutex::new(());

fn save_cached_observed_at(
    path: &Path,
    observed: ObservedUsage,
) -> (SaveOutcome, Option<ObservedUsage>) {
    let _guard = CACHE_SAVE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !validate_observed_shape(&observed) {
        return (SaveOutcome::Untouched, None);
    }
    let existing = match read_record(path) {
        RecordLoad::Missing => None,
        RecordLoad::Valid(existing) => Some(existing),
        RecordLoad::Invalid => {
            tracing::warn!("Leaving invalid or unsupported Muse usage cache untouched");
            return (SaveOutcome::Untouched, None);
        }
    };
    let (merged, existing) = match existing {
        Some(existing) => match merge_observed(Some(&existing), observed) {
            Some(merged) => (merged, Some(existing)),
            None => return (SaveOutcome::SkippedOlder, Some(existing)),
        },
        None => (observed, None),
    };
    if let Some(existing) = &existing {
        if existing == &merged {
            return (SaveOutcome::Unchanged, Some(merged));
        }
        if existing.tier_id == merged.tier_id
            && existing.allowance.tier == merged.allowance.tier
            && existing.allowance.window == merged.allowance.window
            && existing.allowance.weekly == merged.allowance.weekly
            && merged
                .allowance
                .as_of_ms
                .saturating_sub(existing.allowance.as_of_ms)
                < TIMESTAMP_ONLY_WRITE_THROTTLE_MS
        {
            return (SaveOutcome::Unchanged, Some(merged));
        }
    }
    let persisted = PersistedMuseUsage::from_observed(&merged);
    let result = serde_json::to_string_pretty(&persisted)
        .map_err(anyhow::Error::from)
        .and_then(|json| crate::artifacts::write_atomic_text(path, &json));
    match result {
        Ok(()) => (SaveOutcome::Saved, Some(merged)),
        Err(error) => {
            tracing::warn!("Could not write Muse usage cache: {error:#}");
            (SaveOutcome::Failed, None)
        }
    }
}

pub(crate) fn save_cached_at(path: &Path, observed: &ObservedUsage) -> SaveOutcome {
    save_cached_observed_at(path, observed.clone()).0
}

fn default_cache_path() -> Option<PathBuf> {
    #[cfg(test)]
    {
        None
    }
    #[cfg(not(test))]
    {
        std::env::home_dir()
            .filter(|path| path.is_absolute())
            .map(|path| path.join(".forgra").join("muse-usage.json"))
    }
}

pub(crate) fn load_cached_active() -> Option<Allowance> {
    #[cfg(test)]
    {
        None
    }
    #[cfg(not(test))]
    {
        let path = default_cache_path()?;
        let CacheLoad::Active(observed) = load_cached_at(&path, now()) else {
            return None;
        };
        // Seed the live state so later tierless `usage/changed` notifications
        // keep the cached display tier; a newer live reading wins.
        merge_live_usage(observed, false)
            .or_else(current_live_usage)
            .map(|observed| observed.allowance)
    }
}

fn live_usage_sender() -> &'static Mutex<watch::Sender<Option<LiveUsageBroadcast>>> {
    static LIVE_USAGE: OnceLock<Mutex<watch::Sender<Option<LiveUsageBroadcast>>>> = OnceLock::new();
    LIVE_USAGE.get_or_init(|| {
        let (sender, _receiver) = watch::channel(None);
        Mutex::new(sender)
    })
}

pub(crate) fn subscribe_live_usage() -> watch::Receiver<Option<LiveUsageBroadcast>> {
    live_usage_sender()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .subscribe()
}

fn merge_live_usage(observed: ObservedUsage, from_live_msp: bool) -> Option<ObservedUsage> {
    let sender = live_usage_sender()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let existing = sender.borrow().as_ref().map(|entry| entry.observed.clone());
    let merged = merge_observed(existing.as_ref(), observed)?;
    sender.send_replace(Some(LiveUsageBroadcast {
        observed: merged.clone(),
        from_live_msp,
    }));
    Some(merged)
}

#[cfg(not(test))]
fn current_live_usage() -> Option<ObservedUsage> {
    live_usage_sender()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .borrow()
        .as_ref()
        .map(|entry| entry.observed.clone())
}

#[cfg(test)]
pub(crate) async fn test_live_usage_guard() -> tokio::sync::MutexGuard<'static, ()> {
    static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let guard = TEST_LOCK.lock().await;
    live_usage_sender()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .send_replace(None);
    guard
}

fn pending_cache_writes() -> &'static Mutex<Vec<tokio::task::JoinHandle<()>>> {
    static PENDING: OnceLock<Mutex<Vec<tokio::task::JoinHandle<()>>>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(Vec::new()))
}

fn queue_cache_save(observed: ObservedUsage) {
    let Some(path) = default_cache_path() else {
        return;
    };
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let join = handle.spawn_blocking(move || {
        let _ = save_cached_at(&path, &observed);
    });
    let mut pending = pending_cache_writes()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    pending.retain(|handle| !handle.is_finished());
    pending.push(join);
}

pub(crate) async fn flush_pending_cache_writes() {
    let handles = std::mem::take(
        &mut *pending_cache_writes()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
    );
    if handles.is_empty() {
        return;
    }
    let deadline = tokio::time::Instant::now() + CACHE_FLUSH_TIMEOUT;
    for handle in handles {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        let _ = tokio::time::timeout(remaining, handle).await;
    }
}

/// Feeds a validated MSP frame to the live observer when it is a stable
/// `usage/changed` notification. Persistence runs off the transport reader.
pub(crate) fn observe_msp_frame(msg: &serde_json::Value) {
    if msg.get("id").is_some() || msg["method"] != "usage/changed" {
        return;
    }
    let Some(observed) = parse_msp_notification(&msg["params"], now()) else {
        return;
    };
    let Some(merged) = merge_live_usage(observed, true) else {
        return;
    };
    queue_cache_save(merged);
}

#[cfg(not(test))]
pub(crate) async fn refresh(temp_context: &crate::repo_temp::ProbeTempContext) -> RefreshOutcome {
    let outcome = async {
        let Ok(dir) = tempfile::tempdir() else {
            return UsageOutcome::Unavailable;
        };
        let Ok(exe) = crate::commands::resolve_muse() else {
            return UsageOutcome::Unavailable;
        };
        read(&exe, dir.path(), MUSE_LIMITS_TIMEOUT, temp_context).await
    }
    .await;
    match outcome {
        UsageOutcome::Reading(allowance) => {
            let observed = ObservedUsage {
                allowance,
                tier_id: None,
            };
            let candidate = match default_cache_path() {
                Some(path) => {
                    let input = observed.clone();
                    match tokio::task::spawn_blocking(move || save_cached_observed_at(&path, input))
                        .await
                    {
                        Ok((_, Some(merged))) => merged,
                        _ => observed,
                    }
                }
                None => observed,
            };
            let merged = merge_live_usage(candidate.clone(), false)
                .or_else(current_live_usage)
                .unwrap_or(candidate);
            RefreshOutcome {
                outcome: UsageOutcome::Reading(merged.allowance),
                cached: None,
            }
        }
        UsageOutcome::NoUsage => {
            let cached = match default_cache_path() {
                Some(path) => {
                    let now_ms = now();
                    tokio::task::spawn_blocking(move || load_cached_active_at(&path, now_ms))
                        .await
                        .ok()
                        .flatten()
                }
                None => None,
            };
            RefreshOutcome {
                outcome: UsageOutcome::NoUsage,
                cached,
            }
        }
        UsageOutcome::Unavailable => RefreshOutcome {
            outcome: UsageOutcome::Unavailable,
            cached: None,
        },
    }
}

#[cfg(test)]
pub(crate) async fn refresh(_temp_context: &crate::repo_temp::ProbeTempContext) -> RefreshOutcome {
    RefreshOutcome {
        outcome: UsageOutcome::Unavailable,
        cached: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_json(value: serde_json::Value, now: i64) -> UsageOutcome {
        parse(serde_json::to_vec(&value).unwrap().as_slice(), now)
    }

    fn parse_reading(bytes: &[u8], now: i64) -> Allowance {
        match parse(bytes, now) {
            UsageOutcome::Reading(allowance) => allowance,
            other => panic!("expected a reading, got {other:?}"),
        }
    }

    fn reading_json(value: serde_json::Value, now: i64) -> Allowance {
        parse_reading(&serde_json::to_vec(&value).unwrap(), now)
    }

    fn valid_allowance() -> serde_json::Value {
        serde_json::json!({
            "schemaVersion": 1,
            "allowance": {
                "tier": "Pro",
                "asOfMs": 1_000_000,
                "window": {"usedPercent": 25, "resetsAtMs": 2_000_000},
                "weekly": {"usedPercent": 42, "resetsAtMs": 3_000_000}
            }
        })
    }

    fn no_usage_response() -> serde_json::Value {
        serde_json::json!({
            "schemaVersion": 1,
            "allowance": null,
            "reason": "server_sent_no_usage"
        })
    }

    #[test]
    fn muse_usage_timeouts_keep_doctor_and_tui_bounds() {
        assert_eq!(MUSE_LIMITS_TIMEOUT, Duration::from_secs(15));
        assert_eq!(DOCTOR_PROBE_TIMEOUT, Duration::from_secs(5));
    }

    #[test]
    fn muse_usage_parses_msp_usage_changed_notification() {
        let now = 1_000_000;
        let params = serde_json::json!({
            "observedAtMs": 1_000_000,
            "tier": "pro-tier-id",
            "window": {
                "windowDurationMins": 300,
                "usedPercent": 25,
                "resetsAtMs": 2_000_000
            },
            "weekly": {"usedPercent": 42, "resetsAtMs": 3_000_000}
        });
        let observed = parse_msp_notification(&params, now).unwrap();
        assert_eq!(observed.tier_id.as_deref(), Some("pro-tier-id"));
        assert_eq!(observed.allowance.tier(), None);
        assert_eq!(observed.allowance.as_of_ms(), 1_000_000);
        assert_eq!(
            observed.allowance.five_hour().unwrap().duration_mins(),
            Some(300)
        );
        assert_eq!(observed.allowance.weekly().unwrap().duration_mins(), None);
        assert_eq!(
            observed.allowance.label(now),
            "5h 25% used, weekly 42% used"
        );

        let mut custom_duration = params.clone();
        custom_duration["window"]["windowDurationMins"] = serde_json::json!(90);
        let observed = parse_msp_notification(&custom_duration, now).unwrap();
        assert_eq!(
            observed.allowance.five_hour().unwrap().duration_mins(),
            Some(90)
        );

        for used in [serde_json::json!(105), serde_json::json!(150)] {
            let mut over_quota = params.clone();
            over_quota["window"]["usedPercent"] = used.clone();
            let observed = parse_msp_notification(&over_quota, now).unwrap();
            assert_eq!(
                observed.allowance.five_hour().unwrap().used_percent(),
                used.as_f64().unwrap()
            );
        }

        let mut fractional = params.clone();
        fractional["window"]["usedPercent"] = serde_json::json!(25.5);
        let observed = parse_msp_notification(&fractional, now).unwrap();
        assert_eq!(observed.allowance.five_hour().unwrap().used_percent(), 25.5);

        let mut weekly_only = params.clone();
        weekly_only.as_object_mut().unwrap().remove("window");
        let observed = parse_msp_notification(&weekly_only, now).unwrap();
        assert!(observed.allowance.five_hour().is_none());
        assert!(observed.allowance.weekly().is_some());

        let mut window_only = params.clone();
        window_only.as_object_mut().unwrap().remove("weekly");
        let observed = parse_msp_notification(&window_only, now).unwrap();
        assert!(observed.allowance.five_hour().is_some());
        assert!(observed.allowance.weekly().is_none());

        let mut malformed_window = params.clone();
        malformed_window["window"]["windowDurationMins"] = serde_json::json!(0);
        let observed = parse_msp_notification(&malformed_window, now).unwrap();
        assert!(observed.allowance.five_hour().is_none());
        assert!(observed.allowance.weekly().is_some());
        let mut only_malformed_window = malformed_window;
        only_malformed_window
            .as_object_mut()
            .unwrap()
            .remove("weekly");
        assert!(parse_msp_notification(&only_malformed_window, now).is_none());

        let mut no_tier = params.clone();
        no_tier.as_object_mut().unwrap().remove("tier");
        let observed = parse_msp_notification(&no_tier, now).unwrap();
        assert_eq!(observed.tier_id, None);
        assert_eq!(observed.allowance.tier(), None);

        for bad_tier in [
            serde_json::json!(""),
            serde_json::json!("   "),
            serde_json::json!("x".repeat(81)),
            serde_json::json!("Pro\u{7}"),
            serde_json::json!(42),
        ] {
            let mut invalid = params.clone();
            invalid["tier"] = bad_tier;
            assert!(parse_msp_notification(&invalid, now).is_none());
        }
        let mut null_tier = params.clone();
        null_tier["tier"] = serde_json::json!(null);
        assert_eq!(
            parse_msp_notification(&null_tier, now).unwrap().tier_id,
            None
        );

        for invalid in [
            serde_json::json!({"weekly":{"usedPercent":42,"resetsAtMs":3000000}}),
            serde_json::json!({"observedAtMs":"1000000","window":{"windowDurationMins":300,"usedPercent":25,"resetsAtMs":2000000}}),
            serde_json::json!({"observedAtMs":1000000}),
            serde_json::json!([]),
        ] {
            assert!(parse_msp_notification(&invalid, now).is_none(), "{invalid}");
        }
        for invalid_window in [
            serde_json::json!({"windowDurationMins":0,"usedPercent":25,"resetsAtMs":2000000}),
            serde_json::json!({"windowDurationMins":"300","usedPercent":25,"resetsAtMs":2000000}),
            serde_json::json!({"usedPercent":25,"resetsAtMs":2000000}),
            serde_json::json!({"windowDurationMins":300,"usedPercent":-1,"resetsAtMs":2000000}),
            serde_json::json!({"windowDurationMins":300,"usedPercent":"25","resetsAtMs":2000000}),
            serde_json::json!({"windowDurationMins":300,"usedPercent":25,"resetsAtMs":"2000000"}),
        ] {
            let mut invalid = params.clone();
            invalid.as_object_mut().unwrap().remove("weekly");
            invalid["window"] = invalid_window.clone();
            assert!(
                parse_msp_notification(&invalid, now).is_none(),
                "{invalid_window}"
            );
        }
        for time in [now - 30_001, now + 300_001] {
            assert!(parse_msp_notification(&params, time).is_none(), "{time}");
        }
        let mut expired = params.clone();
        expired["window"]["resetsAtMs"] = serde_json::json!(now);
        expired["weekly"]["resetsAtMs"] = serde_json::json!(now);
        assert!(parse_msp_notification(&expired, now).is_none());
    }

    #[test]
    fn muse_allowance_requires_current_valid_windows() {
        let data = br#"{"schemaVersion":1,"allowance":{"asOfMs":1000000,"window":{"usedPercent":0,"resetsAtMs":1000001},"weekly":{"usedPercent":42,"resetsAtMs":2000000}}}"#;
        assert!(
            parse_reading(data, 1000000)
                .label(1000000)
                .contains("5h 0%")
        );
        assert!(!parse_reading(data, 1000001).label(1000001).contains("5h"));
        assert_eq!(parse(data, 1400000), UsageOutcome::Unavailable);
        assert_eq!(
            parse(br#"{"schemaVersion":1,"allowance":null}"#, 1000000),
            UsageOutcome::Unavailable
        );
        assert!(matches!(
            parse(
                br#"{"schemaVersion":1,"allowance":{"asOfMs":1000000,"weekly":{"usedPercent":101,"resetsAtMs":2000000}}}"#,
                1000000
            ),
            UsageOutcome::Reading(_)
        ));
        assert_eq!(
            parse(
                br#"{"schemaVersion":1,"allowance":{"asOfMs":1000000,"weekly":{"usedPercent":-1,"resetsAtMs":2000000}}}"#,
                1000000
            ),
            UsageOutcome::Unavailable
        );
    }

    #[test]
    fn muse_allowance_exposes_structured_windows_and_keeps_doctor_label() {
        let allowance = reading_json(valid_allowance(), 1_000_000);
        assert_eq!(allowance.tier(), Some("Pro"));
        assert_eq!(allowance.as_of_ms(), 1_000_000);
        assert!(allowance.has_active_window(1_000_000));
        let five_hour = allowance.five_hour().unwrap();
        assert_eq!(five_hour.used_percent(), 25.0);
        assert_eq!(five_hour.resets_at_ms(), 2_000_000);
        assert_eq!(five_hour.duration_mins(), None);
        let weekly = allowance.weekly().unwrap();
        assert_eq!(weekly.used_percent(), 42.0);
        assert_eq!(weekly.resets_at_ms(), 3_000_000);
        assert_eq!(allowance.label(1_000_000), "5h 25% used, weekly 42% used");
        assert_eq!(allowance.label(2_000_000), "weekly 42% used");
        assert_eq!(allowance.label(3_000_000), "");
        assert!(!allowance.stale(1_000_000 + 300_000));
        assert!(allowance.stale(1_000_000 + 300_001));
    }

    #[test]
    fn muse_allowance_supports_optional_tier_and_windows() {
        let allowance = reading_json(
            serde_json::json!({
                "schemaVersion": 1,
                "allowance": {
                    "asOfMs": 1_000_000,
                    "weekly": {"usedPercent": 5, "resetsAtMs": 3_000_000}
                }
            }),
            1_000_000,
        );
        assert_eq!(allowance.tier(), None);
        assert!(allowance.five_hour().is_none());
        assert_eq!(allowance.weekly().unwrap().used_percent(), 5.0);
        assert_eq!(allowance.label(1_000_000), "weekly 5% used");
    }

    #[test]
    fn muse_allowance_rejects_unsupported_or_invalid_responses() {
        let now = 1_000_000;
        for (label, value) in [
            ("unsupported schema", {
                let mut value = valid_allowance();
                value["schemaVersion"] = serde_json::json!(2);
                value
            }),
            ("negative percentage", {
                let mut value = valid_allowance();
                value["allowance"]["window"]["usedPercent"] = serde_json::json!(-0.1);
                value
            }),
            ("zero window duration", {
                let mut value = valid_allowance();
                value["allowance"]["window"]["windowDurationMins"] = serde_json::json!(0);
                value
            }),
            ("long tier", {
                let mut value = valid_allowance();
                value["allowance"]["tier"] = serde_json::json!("x".repeat(81));
                value
            }),
            ("empty tier", {
                let mut value = valid_allowance();
                value["allowance"]["tier"] = serde_json::json!("   ");
                value
            }),
            ("control tier", {
                let mut value = valid_allowance();
                value["allowance"]["tier"] = serde_json::json!("Pro\u{7}");
                value
            }),
            ("sample too old", {
                let mut value = valid_allowance();
                value["allowance"]["asOfMs"] = serde_json::json!(now - 300_001);
                value
            }),
            ("sample too far ahead", {
                let mut value = valid_allowance();
                value["allowance"]["asOfMs"] = serde_json::json!(now + 30_001);
                value
            }),
            ("no windows", {
                let mut value = valid_allowance();
                value["allowance"].as_object_mut().unwrap().remove("window");
                value["allowance"].as_object_mut().unwrap().remove("weekly");
                value
            }),
            ("no current windows", {
                let mut value = valid_allowance();
                value["allowance"]["window"]["resetsAtMs"] = serde_json::json!(now - 1);
                value["allowance"]["weekly"]["resetsAtMs"] = serde_json::json!(now);
                value
            }),
        ] {
            assert_eq!(parse_json(value, now), UsageOutcome::Unavailable, "{label}");
        }
        let mut boundary = valid_allowance();
        boundary["allowance"]["asOfMs"] = serde_json::json!(now - 300_000);
        assert!(matches!(
            parse_json(boundary, now),
            UsageOutcome::Reading(_)
        ));
        let mut ahead = valid_allowance();
        ahead["allowance"]["asOfMs"] = serde_json::json!(now + 30_000);
        assert!(matches!(parse_json(ahead, now), UsageOutcome::Reading(_)));
    }

    #[test]
    fn muse_usage_cli_accepts_over_quota_and_rejects_non_finite() {
        let now = 1_000_000;
        let mut value = valid_allowance();
        value["allowance"]["window"]["usedPercent"] = serde_json::json!(120.5);
        value["allowance"]["weekly"]["usedPercent"] = serde_json::json!(250);
        let allowance = reading_json(value, now);
        assert_eq!(allowance.five_hour().unwrap().used_percent(), 120.5);
        assert_eq!(allowance.weekly().unwrap().used_percent(), 250.0);

        let mut custom = valid_allowance();
        custom["allowance"]["window"]["windowDurationMins"] = serde_json::json!(300);
        let allowance = reading_json(custom, now);
        assert_eq!(allowance.five_hour().unwrap().duration_mins(), Some(300));

        let mut bad = Allowance::fixture(None, now, Some((f64::NAN, now + 1_000_000)), None);
        assert_eq!(
            validate_allowance(bad.clone(), now),
            UsageOutcome::Unavailable
        );
        bad.window.as_mut().unwrap().used_percent = f64::INFINITY;
        assert_eq!(
            validate_allowance(bad.clone(), now),
            UsageOutcome::Unavailable
        );
        bad.window.as_mut().unwrap().used_percent = -0.1;
        assert_eq!(validate_allowance(bad, now), UsageOutcome::Unavailable);
    }

    #[test]
    fn muse_missing_usage_requires_exact_schema_v1_reason() {
        let now = 1_000_000;
        assert_eq!(parse_json(no_usage_response(), now), UsageOutcome::NoUsage);

        let mut hinted = no_usage_response();
        hinted["hints"] = serde_json::json!({
            "reason": "api_key",
            "message": "sensitive provider hint text",
            "nested": {"allowance": {"tier": "secret"}}
        });
        hinted["provider"] = serde_json::json!("sensitive-metadata");
        assert_eq!(parse_json(hinted, now), UsageOutcome::NoUsage);

        let mut missing_allowance = no_usage_response();
        missing_allowance
            .as_object_mut()
            .unwrap()
            .remove("allowance");
        let mut missing_reason = no_usage_response();
        missing_reason.as_object_mut().unwrap().remove("reason");
        for reason in [
            serde_json::Value::Null,
            serde_json::json!(42),
            serde_json::json!({"value": "server_sent_no_usage"}),
            serde_json::json!(["server_sent_no_usage"]),
            serde_json::json!("unknown"),
            serde_json::json!("SERVER_SENT_NO_USAGE"),
            serde_json::json!("Server_Sent_No_Usage"),
            serde_json::json!(" server_sent_no_usage"),
            serde_json::json!("server_sent_no_usage "),
            serde_json::json!("api_key"),
            serde_json::json!("no_allowance"),
        ] {
            let mut value = no_usage_response();
            value["reason"] = reason.clone();
            assert_eq!(
                parse_json(value, now),
                UsageOutcome::Unavailable,
                "{reason}"
            );
        }

        let mut invalid_allowance = valid_allowance();
        invalid_allowance["allowance"]["window"]["usedPercent"] = serde_json::json!(-1);
        invalid_allowance["reason"] = serde_json::json!("server_sent_no_usage");
        let mut expired_allowance = valid_allowance();
        expired_allowance["allowance"]["window"]["resetsAtMs"] = serde_json::json!(now);
        expired_allowance["allowance"]["weekly"]["resetsAtMs"] = serde_json::json!(now - 1);
        expired_allowance["reason"] = serde_json::json!("server_sent_no_usage");
        let mut stale_sample = valid_allowance();
        stale_sample["allowance"]["asOfMs"] = serde_json::json!(now - 300_001);
        stale_sample["reason"] = serde_json::json!("server_sent_no_usage");
        let mut unsupported_schema = no_usage_response();
        unsupported_schema["schemaVersion"] = serde_json::json!(2);
        let mut missing_schema = no_usage_response();
        missing_schema
            .as_object_mut()
            .unwrap()
            .remove("schemaVersion");
        let mut string_schema = no_usage_response();
        string_schema["schemaVersion"] = serde_json::json!("1");

        for (label, value) in [
            ("missing allowance", missing_allowance),
            ("missing reason", missing_reason),
            ("invalid allowance with reason", invalid_allowance),
            ("expired allowance with reason", expired_allowance),
            ("stale sample with reason", stale_sample),
            ("unsupported schema", unsupported_schema),
            ("missing schema", missing_schema),
            ("string schema", string_schema),
        ] {
            assert_eq!(parse_json(value, now), UsageOutcome::Unavailable, "{label}");
        }

        let malformed: &[(&str, &[u8])] = &[
            ("positional root", br#"[1,null,"server_sent_no_usage"]"#),
            (
                "positional allowance",
                br#"{"schemaVersion":1,"allowance":[null,1000000,{"usedPercent":25,"resetsAtMs":2000000},null],"reason":"server_sent_no_usage"}"#,
            ),
            (
                "positional window",
                br#"{"schemaVersion":1,"allowance":{"asOfMs":1000000,"window":[25,2000000]}}"#,
            ),
            ("malformed JSON", br#"{"schemaVersion":1"#),
            ("array root", b"[]"),
            ("null root", b"null"),
            ("string root", br#""response""#),
            ("number root", b"1"),
        ];
        for (label, bytes) in malformed {
            assert_eq!(parse(bytes, now), UsageOutcome::Unavailable, "{label}");
        }
    }

    #[test]
    fn muse_valid_allowance_ignores_reason_field() {
        let now = 1_000_000;
        for reason in [
            serde_json::json!("server_sent_no_usage"),
            serde_json::json!("api_key"),
            serde_json::json!(42),
            serde_json::Value::Null,
        ] {
            let mut value = valid_allowance();
            value["reason"] = reason;
            let allowance = reading_json(value, now);
            assert_eq!(allowance.tier(), Some("Pro"));
            assert_eq!(allowance.five_hour().unwrap().used_percent(), 25.0);
            assert_eq!(allowance.weekly().unwrap().used_percent(), 42.0);
        }
    }

    #[test]
    fn muse_only_a_valid_reading_provides_doctor_evidence() {
        let now = 1_000_000;
        let reading = parse_json(valid_allowance(), now);
        assert!(matches!(&reading, UsageOutcome::Reading(_)));
        assert!(reading.into_reading().is_some());

        let no_usage = parse_json(no_usage_response(), now);
        assert_eq!(no_usage, UsageOutcome::NoUsage);
        assert!(no_usage.into_reading().is_none());

        let unavailable = parse_json(
            serde_json::json!({"schemaVersion": 1, "allowance": null}),
            now,
        );
        assert_eq!(unavailable, UsageOutcome::Unavailable);
        assert!(unavailable.into_reading().is_none());
    }

    #[test]
    fn muse_usage_cache_round_trips_and_skips_older_readings() {
        let dir = crate::test_support::TestTempDir::new().unwrap();
        let path = dir.path().join(".forgra").join("muse-usage.json");
        let now = 1_700_000_000_000;
        assert_eq!(load_cached_at(&path, now), CacheLoad::Missing);
        let observed = ObservedUsage {
            allowance: Allowance::fixture(
                Some("Pro"),
                now,
                Some((25.0, now + 3_600_000)),
                Some((42.0, now + 604_800_000)),
            ),
            tier_id: Some("tier-pro".into()),
        };
        assert_eq!(save_cached_at(&path, &observed), SaveOutcome::Saved);
        let json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(json["version"], 1);
        assert_eq!(json["tierId"], "tier-pro");
        assert_eq!(
            load_cached_at(&path, now),
            CacheLoad::Active(observed.clone())
        );

        let older = ObservedUsage {
            allowance: Allowance::fixture(Some("Old"), now - 1, Some((1.0, now + 3_600_000)), None),
            tier_id: None,
        };
        assert_eq!(save_cached_at(&path, &older), SaveOutcome::SkippedOlder);
        assert_eq!(load_cached_at(&path, now), CacheLoad::Active(observed));
    }

    #[test]
    fn muse_usage_cache_reconciles_display_tier_with_tier_id() {
        let dir = crate::test_support::TestTempDir::new().unwrap();
        let path = dir.path().join(".forgra").join("muse-usage.json");
        let now = 1_700_000_000_000;
        let reset = now + 3_600_000;
        let mut observed = ObservedUsage {
            allowance: Allowance::fixture(Some("Pro"), now, Some((10.0, reset)), None),
            tier_id: None,
        };
        assert_eq!(save_cached_at(&path, &observed), SaveOutcome::Saved);
        assert_eq!(
            load_cached_at(&path, now),
            CacheLoad::Active(observed.clone())
        );

        observed.allowance = Allowance::fixture(None, now + 1, Some((11.0, reset)), None);
        observed.tier_id = Some("tier-a".into());
        assert_eq!(save_cached_at(&path, &observed), SaveOutcome::Saved);
        let CacheLoad::Active(loaded) = load_cached_at(&path, now + 1) else {
            panic!("expected active cache");
        };
        assert_eq!(loaded.allowance.tier(), Some("Pro"));
        assert_eq!(loaded.tier_id.as_deref(), Some("tier-a"));

        let same_tier = ObservedUsage {
            allowance: Allowance::fixture(None, now + 2, Some((12.0, reset)), None),
            tier_id: Some("tier-a".into()),
        };
        assert_eq!(save_cached_at(&path, &same_tier), SaveOutcome::Saved);
        let CacheLoad::Active(loaded) = load_cached_at(&path, now + 2) else {
            panic!("expected active cache");
        };
        assert_eq!(loaded.allowance.tier(), Some("Pro"));
        assert_eq!(loaded.tier_id.as_deref(), Some("tier-a"));

        let changed_tier = ObservedUsage {
            allowance: Allowance::fixture(None, now + 3, Some((13.0, reset)), None),
            tier_id: Some("tier-b".into()),
        };
        assert_eq!(save_cached_at(&path, &changed_tier), SaveOutcome::Saved);
        let CacheLoad::Active(loaded) = load_cached_at(&path, now + 3) else {
            panic!("expected active cache");
        };
        assert_eq!(loaded.allowance.tier(), None);
        assert_eq!(loaded.tier_id.as_deref(), Some("tier-b"));

        let cli_reading = ObservedUsage {
            allowance: Allowance::fixture(Some("Team"), now + 4, Some((14.0, reset)), None),
            tier_id: None,
        };
        assert_eq!(save_cached_at(&path, &cli_reading), SaveOutcome::Saved);
        let CacheLoad::Active(loaded) = load_cached_at(&path, now + 4) else {
            panic!("expected active cache");
        };
        assert_eq!(loaded.allowance.tier(), Some("Team"));
        assert_eq!(loaded.tier_id.as_deref(), Some("tier-b"));

        let matching_notification = ObservedUsage {
            allowance: Allowance::fixture(None, now + 5, Some((15.0, reset)), None),
            tier_id: Some("tier-b".into()),
        };
        let merged = merge_observed(Some(&loaded), matching_notification).unwrap();
        assert_eq!(merged.allowance.tier(), Some("Team"));
        assert_eq!(merged.tier_id.as_deref(), Some("tier-b"));
        let changed_notification = ObservedUsage {
            allowance: Allowance::fixture(None, now + 6, Some((16.0, reset)), None),
            tier_id: Some("tier-c".into()),
        };
        let merged = merge_observed(Some(&merged), changed_notification).unwrap();
        assert_eq!(merged.allowance.tier(), None);
        assert_eq!(merged.tier_id.as_deref(), Some("tier-c"));
    }

    #[test]
    fn muse_usage_cache_leaves_corrupt_unknown_and_unsupported_untouched() {
        let dir = crate::test_support::TestTempDir::new().unwrap();
        let now = 1_700_000_000_000;
        let observed = ObservedUsage {
            allowance: Allowance::fixture(Some("Pro"), now, Some((25.0, now + 3_600_000)), None),
            tier_id: None,
        };
        let valid = PersistedMuseUsage::from_observed(&observed);
        let valid_json = serde_json::to_value(&valid).unwrap();
        let mut unknown_top = valid_json.clone();
        unknown_top["extra"] = serde_json::json!(true);
        let mut unknown_allowance = valid_json.clone();
        unknown_allowance["allowance"]["extra"] = serde_json::json!(true);
        let mut unknown_window = valid_json.clone();
        unknown_window["allowance"]["window"]["extra"] = serde_json::json!(true);
        let mut unsupported_version = valid_json.clone();
        unsupported_version["version"] = serde_json::json!(2);
        let mut negative_percent = valid_json.clone();
        negative_percent["allowance"]["window"]["usedPercent"] = serde_json::json!(-1);
        let mut empty_tier = valid_json.clone();
        empty_tier["allowance"]["tier"] = serde_json::json!("");
        let mut invalid_tier_id = valid_json;
        invalid_tier_id["tierId"] = serde_json::json!("");

        for (index, (label, value)) in [
            ("unknown top", unknown_top),
            ("unknown allowance", unknown_allowance),
            ("unknown window", unknown_window),
            ("unsupported version", unsupported_version),
            ("negative percent", negative_percent),
            ("empty tier", empty_tier),
            ("invalid tier id", invalid_tier_id),
        ]
        .into_iter()
        .enumerate()
        {
            let path = dir.path().join(format!("invalid-{index}.json"));
            let bytes = serde_json::to_vec_pretty(&value).unwrap();
            std::fs::write(&path, &bytes).unwrap();
            assert_eq!(
                load_cached_at(&path, now),
                CacheLoad::InvalidOrUnsupported,
                "{label}"
            );
            assert_eq!(
                save_cached_at(&path, &observed),
                SaveOutcome::Untouched,
                "{label}"
            );
            assert_eq!(std::fs::read(&path).unwrap(), bytes, "{label}");
        }
        let corrupt = dir.path().join("corrupt.json");
        let bytes = b"{not json".to_vec();
        std::fs::write(&corrupt, &bytes).unwrap();
        assert_eq!(
            load_cached_at(&corrupt, now),
            CacheLoad::InvalidOrUnsupported
        );
        assert_eq!(save_cached_at(&corrupt, &observed), SaveOutcome::Untouched);
        assert_eq!(std::fs::read(&corrupt).unwrap(), bytes);
    }

    #[test]
    fn muse_usage_cache_requires_an_active_window_for_hydration() {
        let dir = crate::test_support::TestTempDir::new().unwrap();
        let path = dir.path().join(".forgra").join("muse-usage.json");
        let now = 1_700_000_000_000;
        let partially_expired = ObservedUsage {
            allowance: Allowance::fixture(
                None,
                now - 10_000,
                Some((25.0, now - 1)),
                Some((42.0, now + 1_000)),
            ),
            tier_id: None,
        };
        assert_eq!(
            save_cached_at(&path, &partially_expired),
            SaveOutcome::Saved
        );
        assert_eq!(
            load_cached_at(&path, now),
            CacheLoad::Active(partially_expired)
        );
        assert_eq!(
            load_cached_active_at(&path, now)
                .unwrap()
                .weekly()
                .unwrap()
                .used_percent(),
            42.0
        );

        let expired = ObservedUsage {
            allowance: Allowance::fixture(None, now, Some((25.0, now)), Some((42.0, now - 1))),
            tier_id: None,
        };
        assert_eq!(save_cached_at(&path, &expired), SaveOutcome::Saved);
        assert_eq!(load_cached_at(&path, now), CacheLoad::Expired);
        assert!(load_cached_active_at(&path, now).is_none());
    }

    #[test]
    fn muse_usage_cache_suppresses_identical_and_throttled_timestamp_only_rewrites() {
        let dir = crate::test_support::TestTempDir::new().unwrap();
        let path = dir.path().join(".forgra").join("muse-usage.json");
        let now = 1_700_000_000_000;
        let reset = now + 3_600_000;
        let weekly_reset = now + 604_800_000;
        let initial = ObservedUsage {
            allowance: Allowance::fixture(
                Some("Pro"),
                now,
                Some((25.0, reset)),
                Some((42.0, weekly_reset)),
            ),
            tier_id: Some("tier-pro".into()),
        };
        assert_eq!(save_cached_at(&path, &initial), SaveOutcome::Saved);

        // Pin file mtime to an earlier timestamp so any accidental rewrite changes it.
        let sentinel = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(sentinel)
            .unwrap();
        let before_mtime = std::fs::metadata(&path).unwrap().modified().unwrap();

        // Exact equal reading -> Unchanged without touching disk.
        let (outcome, merged) = save_cached_observed_at(&path, initial.clone());
        assert_eq!(outcome, SaveOutcome::Unchanged);
        assert_eq!(merged, Some(initial.clone()));
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            before_mtime
        );

        // Timestamp-only bump (< 60s) with identical tier/windows -> Unchanged without disk write.
        let bump_30s = ObservedUsage {
            allowance: Allowance::fixture(
                Some("Pro"),
                now + 30_000,
                Some((25.0, reset)),
                Some((42.0, weekly_reset)),
            ),
            tier_id: Some("tier-pro".into()),
        };
        let (outcome, merged) = save_cached_observed_at(&path, bump_30s.clone());
        assert_eq!(outcome, SaveOutcome::Unchanged);
        assert_eq!(merged, Some(bump_30s));
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            before_mtime
        );

        // Timestamp-only bump >= 60s -> Saved to keep cached freshness up to date.
        let bump_60s = ObservedUsage {
            allowance: Allowance::fixture(
                Some("Pro"),
                now + TIMESTAMP_ONLY_WRITE_THROTTLE_MS,
                Some((25.0, reset)),
                Some((42.0, weekly_reset)),
            ),
            tier_id: Some("tier-pro".into()),
        };
        assert_eq!(save_cached_at(&path, &bump_60s), SaveOutcome::Saved);
        assert_ne!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            before_mtime
        );

        // Any usage percentage change saves immediately even within 1ms.
        let usage_changed = ObservedUsage {
            allowance: Allowance::fixture(
                Some("Pro"),
                now + TIMESTAMP_ONLY_WRITE_THROTTLE_MS + 1,
                Some((26.0, reset)),
                Some((42.0, weekly_reset)),
            ),
            tier_id: Some("tier-pro".into()),
        };
        assert_eq!(save_cached_at(&path, &usage_changed), SaveOutcome::Saved);
        assert_eq!(
            load_cached_at(&path, now + TIMESTAMP_ONLY_WRITE_THROTTLE_MS + 1),
            CacheLoad::Active(usage_changed)
        );
    }
}
