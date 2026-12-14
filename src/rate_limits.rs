use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, bail};
use async_trait::async_trait;
use camino::Utf8PathBuf;
use serde_json::{Map, Value};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::codex_process_pool::{CodexProcessOwner, CodexProcessPool};
use crate::project_environment::ProjectCommandEnvironment;
use crate::workflows::types::{HarnessKind, HarnessRole};

pub(crate) const CODEX_LIMITS_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const CODEX_FIVE_HOUR_WINDOW_MINS: u64 = 300;
pub(crate) const CODEX_WEEKLY_WINDOW_MINS: u64 = 10_080;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ProviderRateLimitCheck {
    Available(ProviderRateLimitDetails),
    Reached(ProviderRateLimitDetails),
    Unknown {
        provider: HarnessKind,
        reason: String,
    },
}

impl ProviderRateLimitCheck {
    pub(crate) fn reached_details(&self) -> Option<&ProviderRateLimitDetails> {
        match self {
            Self::Reached(details) => Some(details),
            Self::Available(_) | Self::Unknown { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ProviderRateLimitDetails {
    pub(crate) provider: HarnessKind,
    pub(crate) explicit_reached: bool,
    pub(crate) reset_credits: CodexResetCredits,
    pub(crate) windows: Vec<ProviderRateLimitWindow>,
}

impl ProviderRateLimitDetails {
    pub(crate) fn stop_message(&self) -> String {
        let mut details = Vec::new();
        if self.explicit_reached {
            details.push("provider reported rate_limit_reached".to_owned());
        }
        details.extend(self.windows.iter().map(ProviderRateLimitWindow::summary));

        let mut message = format!("{} rate limit reached", self.provider.display_name());
        if !details.is_empty() {
            message.push_str(": ");
            message.push_str(&details.join("; "));
        }
        message
    }

    pub(crate) fn window_by_duration_mins(
        &self,
        duration_mins: u64,
    ) -> Option<&ProviderRateLimitWindow> {
        self.windows
            .iter()
            .find(|window| window.duration_mins == duration_mins)
    }

    pub(crate) fn codex_five_hour_window(&self) -> Option<&ProviderRateLimitWindow> {
        self.window_by_duration_mins(CODEX_FIVE_HOUR_WINDOW_MINS)
    }

    pub(crate) fn codex_weekly_window(&self) -> Option<&ProviderRateLimitWindow> {
        self.window_by_duration_mins(CODEX_WEEKLY_WINDOW_MINS)
    }

    pub(crate) fn is_reached(&self) -> bool {
        self.explicit_reached
            || self
                .windows
                .iter()
                .any(|window| window.used_percent >= 100.0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ProviderRateLimitWindow {
    pub(crate) duration_mins: u64,
    pub(crate) used_percent: f64,
    pub(crate) resets_at_epoch_secs: Option<i64>,
}

impl ProviderRateLimitWindow {
    fn summary(&self) -> String {
        let reset = self
            .resets_at_epoch_secs
            .map(|epoch| format!("resets at epoch {epoch}"))
            .unwrap_or_else(|| "reset unavailable".to_owned());
        format!(
            "{} window {:.0}% used ({reset})",
            rate_limit_window_label(self.duration_mins),
            self.used_percent
        )
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ProviderRateLimitRequest {
    pub(crate) harness: HarnessKind,
    pub(crate) harness_role: Option<HarnessRole>,
    pub(crate) step_id: String,
    pub(crate) cwd: Utf8PathBuf,
    pub(crate) codex_process_owner: Option<Arc<CodexProcessOwner>>,
    pub(crate) project_environment: ProjectCommandEnvironment,
}

#[async_trait]
pub(crate) trait ProviderRateLimitReader: Send + Sync {
    async fn check(&self, request: ProviderRateLimitRequest) -> ProviderRateLimitCheck;
}

#[derive(Debug, Default)]
pub(crate) struct DefaultProviderRateLimitReader;

#[async_trait]
impl ProviderRateLimitReader for DefaultProviderRateLimitReader {
    async fn check(&self, request: ProviderRateLimitRequest) -> ProviderRateLimitCheck {
        read_provider_rate_limit(request).await
    }
}

pub(crate) async fn read_provider_rate_limit(
    request: ProviderRateLimitRequest,
) -> ProviderRateLimitCheck {
    let _ = (&request.step_id, request.harness_role);
    if request.harness != request.harness.real_kind() {
        return ProviderRateLimitCheck::Unknown {
            provider: request.harness,
            reason: "fake harness".to_owned(),
        };
    }

    match request.harness.real_kind() {
        HarnessKind::Codex => read_codex_provider_rate_limit(request).await,
        HarnessKind::Antigravity => ProviderRateLimitCheck::Unknown {
            provider: request.harness,
            reason: "no verified non-interactive rate-limit reader".to_owned(),
        },
        HarnessKind::FakeCodex | HarnessKind::FakeAntigravity => ProviderRateLimitCheck::Unknown {
            provider: request.harness,
            reason: "fake harness".to_owned(),
        },
    }
}

async fn read_codex_provider_rate_limit(
    request: ProviderRateLimitRequest,
) -> ProviderRateLimitCheck {
    match read_codex_rate_limits(
        request.cwd,
        request.codex_process_owner,
        request.project_environment,
    )
    .await
    {
        Ok(value) => codex_rate_limit_check_from_payload(&value),
        Err(error) => ProviderRateLimitCheck::Unknown {
            provider: HarnessKind::Codex,
            reason: format!("{error:#}"),
        },
    }
}

pub(crate) async fn read_codex_rate_limits(
    cwd: Utf8PathBuf,
    codex_process_owner: Option<Arc<CodexProcessOwner>>,
    project_environment: ProjectCommandEnvironment,
) -> Result<Value> {
    let owner = match codex_process_owner {
        Some(owner) => owner,
        None => {
            CodexProcessPool::global().acquire_owner_with_environment(&cwd, project_environment)?
        }
    };
    let pool = owner.pool()?;
    let mut client = pool.checkout_owned(owner).await?;
    client.initialize().await?;
    client.read_rate_limits(CODEX_LIMITS_TIMEOUT).await
}

pub(crate) fn codex_rate_limit_check_from_payload(value: &Value) -> ProviderRateLimitCheck {
    match parse_codex_rate_limit_payload(value) {
        Ok(details) if details.is_reached() => ProviderRateLimitCheck::Reached(details),
        Ok(details) => ProviderRateLimitCheck::Available(details),
        Err(error) => ProviderRateLimitCheck::Unknown {
            provider: HarnessKind::Codex,
            reason: format!("{error:#}"),
        },
    }
}

pub(crate) fn provider_rate_limit_error_details(
    provider: HarnessKind,
    error: &anyhow::Error,
) -> Option<ProviderRateLimitDetails> {
    let message = format!("{error:#}");
    if let Ok(value) = serde_json::from_str::<Value>(message.trim()) {
        if provider.real_kind() == HarnessKind::Codex
            && let ProviderRateLimitCheck::Reached(mut details) =
                codex_rate_limit_check_from_payload(&value)
        {
            details.provider = provider;
            return Some(details);
        }
        if structured_rate_limit_marker(&value) {
            return Some(ProviderRateLimitDetails {
                provider,
                explicit_reached: true,
                reset_credits: Default::default(),
                windows: Vec::new(),
            });
        }
    }

    let lower = message.to_ascii_lowercase();
    if lower.contains("rate_limit_reached")
        || lower.contains("rate-limit-reached")
        || lower.contains("\"rate_limited\"")
        || lower.contains("\"ratelimited\"")
    {
        return Some(ProviderRateLimitDetails {
            provider,
            explicit_reached: true,
            reset_credits: Default::default(),
            windows: Vec::new(),
        });
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProviderRateLimitStop {
    message: String,
}

impl ProviderRateLimitStop {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for ProviderRateLimitStop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ProviderRateLimitStop {}

pub(crate) fn is_provider_rate_limit_stop(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|source| source.downcast_ref::<ProviderRateLimitStop>().is_some())
}

pub(crate) fn parse_codex_rate_limit_payload(value: &Value) -> Result<ProviderRateLimitDetails> {
    if let Some(error) = value.get("error") {
        bail!("Codex rate-limit read failed: {error}");
    }
    let root = codex_rate_limit_root(value);
    let source = codex_rate_limit_source(root)?;
    let explicit_reached = source
        .get("rateLimitReachedType")
        .is_some_and(is_non_empty_json_value);
    let reset_credits = root
        .get("rateLimitResetCredits")
        .or_else(|| source.get("rateLimitResetCredits"))
        .map(CodexResetCredits::from_payload)
        .unwrap_or_default();
    let windows = parse_codex_limit_windows(source);

    if windows.is_empty() && !explicit_reached {
        bail!("Codex rate-limit response did not include recognized rate-limit windows");
    }

    Ok(ProviderRateLimitDetails {
        provider: HarnessKind::Codex,
        explicit_reached,
        reset_credits,
        windows,
    })
}

fn codex_rate_limit_root(value: &Value) -> &Value {
    value.get("result").unwrap_or(value)
}

fn codex_rate_limit_source(root: &Value) -> Result<&Map<String, Value>> {
    if let Some(rate_limits) = root.get("rateLimits") {
        return rate_limits
            .as_object()
            .ok_or_else(|| anyhow::anyhow!("Codex rateLimits had unsupported shape"));
    }

    if let Some(codex) = root
        .get("rateLimitsByLimitId")
        .and_then(|by_id| by_id.get("codex"))
    {
        return codex.as_object().ok_or_else(|| {
            anyhow::anyhow!("Codex aggregate rate-limit fallback had unsupported shape")
        });
    }

    bail!("Codex rate-limit response did not include an aggregate codex bucket")
}

fn parse_codex_limit_windows(source: &Map<String, Value>) -> Vec<ProviderRateLimitWindow> {
    ["primary", "secondary"]
        .into_iter()
        .filter_map(|key| source.get(key))
        .filter_map(parse_codex_limit_window)
        .filter(|window| is_codex_known_window(window.duration_mins))
        .collect()
}

fn parse_codex_limit_window(value: &Value) -> Option<ProviderRateLimitWindow> {
    let object = value.as_object()?;
    let duration_mins = object.get("windowDurationMins")?.as_u64()?;
    let used_percent = object.get("usedPercent")?.as_f64()?;
    Some(ProviderRateLimitWindow {
        duration_mins,
        used_percent,
        resets_at_epoch_secs: object.get("resetsAt").and_then(value_as_i64),
    })
}

fn value_as_i64(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_u64().and_then(|value| i64::try_from(value).ok()))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CodexResetCredits {
    reported_available: Option<u64>,
    credits: Option<Vec<CodexResetCredit>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CodexResetCredit {
    id: Option<String>,
    status: Option<String>,
    reset_type: Option<String>,
    expiry: Option<CreditExpiry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CreditExpiry {
    At(OffsetDateTime),
    Never,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SelectedResetCredit {
    pub(crate) id: String,
    pub(crate) expiry: CreditExpiry,
}

impl CodexResetCredits {
    pub(crate) fn from_payload(payload: &Value) -> Self {
        let credits = payload
            .get("credits")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .map(|row| {
                        let field = |key| row.get(key).and_then(Value::as_str).map(str::to_owned);
                        let expiry = match row.get("expiresAt") {
                            Some(Value::Null) => Some(CreditExpiry::Never),
                            Some(value) => value_as_i64(value)
                                .and_then(|ts| OffsetDateTime::from_unix_timestamp(ts).ok())
                                .or_else(|| OffsetDateTime::parse(value.as_str()?, &Rfc3339).ok())
                                .map(CreditExpiry::At),
                            None => None,
                        };
                        CodexResetCredit {
                            id: field("id"),
                            status: field("status"),
                            reset_type: field("resetType"),
                            expiry,
                        }
                    })
                    .collect()
            });
        Self {
            reported_available: payload.get("availableCount").and_then(Value::as_u64),
            credits,
        }
    }

    pub(crate) fn is_known_empty(&self) -> bool {
        match self.reported_available {
            Some(count) => count == 0,
            None => self
                .credits
                .as_ref()
                .is_some_and(|credits| credits.iter().all(CodexResetCredit::is_unavailable)),
        }
    }

    fn displayable_credits(&self) -> impl Iterator<Item = &CodexResetCredit> {
        self.credits.iter().flatten().filter(|row| {
            row.status
                .as_ref()
                .is_none_or(|s| s.eq_ignore_ascii_case("available"))
                && row.expiry.is_some()
        })
    }

    #[cfg(test)]
    pub(crate) fn available_count(&self) -> Option<u64> {
        self.reported_available.or_else(|| {
            self.credits
                .as_ref()
                .map(|_| self.displayable_credits().count() as u64)
        })
    }

    pub(crate) fn expiries_at_epoch_secs(&self) -> Vec<i64> {
        let mut expiries: Vec<_> = self
            .displayable_credits()
            .filter_map(|row| match row.expiry {
                Some(CreditExpiry::At(at)) => Some(at.unix_timestamp()),
                _ => None,
            })
            .collect();
        expiries.sort_unstable();
        if let Some(count) = self.reported_available {
            expiries.truncate(usize::try_from(count).unwrap_or(usize::MAX));
        }
        expiries
    }

    fn earliest(&self, now: OffsetDateTime) -> Result<SelectedResetCredit, &'static str> {
        const INCOMPLETE: &str = "Credit details are incomplete.";
        const EMPTY: &str = "No reset credit available.";
        let count = self.reported_available.ok_or(INCOMPLETE)?;
        if count == 0 {
            return Err(EMPTY);
        }
        // Check identity before excluding expired, unavailable, or other-product rows.
        let mut by_id = BTreeMap::new();
        for row in self.credits.as_ref().ok_or(INCOMPLETE)? {
            let Some(id) = row.id.as_deref().filter(|id| !id.trim().is_empty()) else {
                if row.is_unavailable() {
                    continue;
                }
                return Err(INCOMPLETE);
            };
            if let Some(previous) = by_id.insert(id, row)
                && previous != row
            {
                return Err(INCOMPLETE);
            }
        }
        if by_id.values().filter(|row| row.is_available()).count() as u64 != count {
            return Err(INCOMPLETE);
        }

        let mut candidates = Vec::new();
        let mut unresolved = Vec::new();
        for (id, row) in by_id {
            if row.is_unavailable() || matches!(row.expiry, Some(CreditExpiry::At(at)) if at <= now)
            {
                continue;
            }
            match (row.reset_type.as_deref(), row.expiry) {
                (Some("codexRateLimits"), Some(expiry)) if row.is_available() => {
                    candidates.push((expiry, id));
                }
                (None | Some("" | "unknown" | "codexRateLimits"), expiry) => {
                    unresolved.push((expiry, id));
                }
                _ => {}
            }
        }
        let first = candidates.into_iter().min();
        // A missing expiry could be earlier than any dated credit.
        if let Some(uncertain) = unresolved.into_iter().min()
            && first.is_none_or(|(expiry, id)| uncertain < (Some(expiry), id))
        {
            return Err(INCOMPLETE);
        }
        let (expiry, id) = first.ok_or(EMPTY)?;
        Ok(SelectedResetCredit {
            id: id.to_owned(),
            expiry,
        })
    }
}

impl CodexResetCredit {
    fn is_available(&self) -> bool {
        self.status
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("available"))
    }

    fn is_unavailable(&self) -> bool {
        matches!(
            self.status.as_deref(),
            Some("redeemed" | "redeeming" | "expired" | "unavailable")
        )
    }
}

impl ProviderRateLimitDetails {
    pub(crate) fn banked_reset(
        &self,
        now: OffsetDateTime,
    ) -> Result<(f64, SelectedResetCredit), &'static str> {
        let weekly = self
            .codex_weekly_window()
            .ok_or("Weekly allowance is unknown.")?;
        if weekly.used_percent < 95.0 {
            return Err("Weekly allowance is above 5%.");
        }
        Ok((
            (100.0 - weekly.used_percent).max(0.0),
            self.reset_credits.earliest(now)?,
        ))
    }
}

fn is_non_empty_json_value(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(text) => !text.trim().is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(object) => !object.is_empty(),
        Value::Bool(_) | Value::Number(_) => true,
    }
}

fn structured_rate_limit_marker(value: &Value) -> bool {
    match value {
        Value::String(text) => {
            let text = text.to_ascii_lowercase();
            text.contains("rate_limit_reached")
                || text.contains("rate-limit-reached")
                || text.contains("rate_limited")
        }
        Value::Array(items) => items.iter().any(structured_rate_limit_marker),
        Value::Object(object) => object.iter().any(|(key, value)| {
            let key = key.to_ascii_lowercase();
            matches!(
                key.as_str(),
                "ratelimitreached" | "rate_limit_reached" | "ratelimited" | "rate_limited"
            ) || structured_rate_limit_marker(value)
        }),
        Value::Bool(_) | Value::Number(_) | Value::Null => false,
    }
}

fn is_codex_known_window(duration_mins: u64) -> bool {
    matches!(
        duration_mins,
        CODEX_FIVE_HOUR_WINDOW_MINS | CODEX_WEEKLY_WINDOW_MINS
    )
}

fn rate_limit_window_label(duration_mins: u64) -> String {
    match duration_mins {
        CODEX_FIVE_HOUR_WINDOW_MINS => "5h".to_owned(),
        CODEX_WEEKLY_WINDOW_MINS => "weekly".to_owned(),
        mins => format!("{mins}m"),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn codex_payload(five_hour: f64, weekly: f64) -> Value {
        json!({
            "result": {
                "rateLimitsByLimitId": {
                    "codex": {
                        "primary": {
                            "usedPercent": five_hour,
                            "windowDurationMins": CODEX_FIVE_HOUR_WINDOW_MINS,
                            "resetsAt": 1_000
                        },
                        "secondary": {
                            "usedPercent": weekly,
                            "windowDurationMins": CODEX_WEEKLY_WINDOW_MINS,
                            "resetsAt": 2_000
                        }
                    }
                }
            }
        })
    }

    fn assert_unknown(payload: &Value) {
        assert!(parse_codex_rate_limit_payload(payload).is_err());
        assert!(matches!(
            codex_rate_limit_check_from_payload(payload),
            ProviderRateLimitCheck::Unknown { .. }
        ));
    }

    fn window(details: &ProviderRateLimitDetails, duration_mins: u64) -> &ProviderRateLimitWindow {
        details
            .window_by_duration_mins(duration_mins)
            .expect("window")
    }

    fn rfc3339_epoch(text: &str) -> i64 {
        OffsetDateTime::parse(text, &Rfc3339)
            .unwrap()
            .unix_timestamp()
    }

    #[test]
    fn codex_parser_reports_available_with_known_windows() {
        let payload = codex_payload(12.0, 34.0);

        let parsed = parse_codex_rate_limit_payload(&payload).unwrap();

        assert_eq!(parsed.provider, HarnessKind::Codex);
        assert!(!parsed.explicit_reached);
        assert_eq!(parsed.reset_credits.available_count(), None);
        assert!(parsed.reset_credits.expiries_at_epoch_secs().is_empty());
        assert_eq!(parsed.windows.len(), 2);
        assert_eq!(
            window(&parsed, CODEX_FIVE_HOUR_WINDOW_MINS).used_percent,
            12.0
        );
        assert_eq!(
            window(&parsed, CODEX_FIVE_HOUR_WINDOW_MINS).resets_at_epoch_secs,
            Some(1_000)
        );
        assert_eq!(window(&parsed, CODEX_WEEKLY_WINDOW_MINS).used_percent, 34.0);
        assert_eq!(
            window(&parsed, CODEX_WEEKLY_WINDOW_MINS).resets_at_epoch_secs,
            Some(2_000)
        );
        assert!(matches!(
            codex_rate_limit_check_from_payload(&payload),
            ProviderRateLimitCheck::Available(details)
                if details.windows.len() == 2 && !details.explicit_reached
        ));
    }

    #[test]
    fn codex_parser_detects_explicit_rate_limit_reached() {
        let mut payload = codex_payload(12.0, 34.0);
        payload["result"]["rateLimitsByLimitId"]["codex"]["rateLimitReachedType"] =
            json!("primary");

        let parsed = parse_codex_rate_limit_payload(&payload).unwrap();
        assert!(parsed.explicit_reached);
        assert!(matches!(
            codex_rate_limit_check_from_payload(&payload),
            ProviderRateLimitCheck::Reached(details)
                if details.explicit_reached && details.windows.len() == 2
        ));
    }

    #[test]
    fn codex_parser_detects_five_hour_window_at_limit() {
        let payload = codex_payload(100.0, 9.0);

        let parsed = parse_codex_rate_limit_payload(&payload).unwrap();
        assert!(!parsed.explicit_reached);
        assert!(parsed.is_reached());
        assert!(matches!(
            codex_rate_limit_check_from_payload(&payload),
            ProviderRateLimitCheck::Reached(details)
                if details.windows.iter().any(|window| {
                    window.duration_mins == CODEX_FIVE_HOUR_WINDOW_MINS
                        && window.used_percent >= 100.0
                })
        ));
    }

    #[test]
    fn codex_parser_detects_weekly_window_at_limit() {
        let payload = codex_payload(10.0, 101.0);

        let parsed = parse_codex_rate_limit_payload(&payload).unwrap();
        assert!(!parsed.explicit_reached);
        assert!(parsed.is_reached());
        assert!(matches!(
            codex_rate_limit_check_from_payload(&payload),
            ProviderRateLimitCheck::Reached(details)
                if details.windows.iter().any(|window| {
                    window.duration_mins == CODEX_WEEKLY_WINDOW_MINS
                        && window.used_percent >= 100.0
                })
        ));
    }

    #[test]
    fn codex_parser_allows_single_known_window() {
        let payload = json!({
            "result": {
                "rateLimits": {
                    "primary": {
                        "usedPercent": 87,
                        "windowDurationMins": CODEX_FIVE_HOUR_WINDOW_MINS,
                        "resetsAt": 3_000
                    }
                }
            }
        });

        let parsed = parse_codex_rate_limit_payload(&payload).unwrap();
        assert!(!parsed.explicit_reached);
        assert_eq!(parsed.windows.len(), 1);
        assert_eq!(
            parsed
                .codex_five_hour_window()
                .unwrap()
                .resets_at_epoch_secs,
            Some(3_000)
        );
        assert!(parsed.codex_weekly_window().is_none());
        assert!(matches!(
            codex_rate_limit_check_from_payload(&payload),
            ProviderRateLimitCheck::Available(details)
                if details.windows.len() == 1 && details.codex_weekly_window().is_none()
        ));
    }

    fn available_credit(id: &str, expiry: Value) -> Value {
        json!({"id": id, "status": "available", "resetType": "codexRateLimits", "expiresAt": expiry})
    }

    #[test]
    fn reset_credits_known_empty_from_zero_count_or_unavailable_list() {
        for payload in [
            json!({"availableCount": 0}),
            json!({"availableCount": 0, "credits": [available_credit("a", json!(1))]}),
            json!({"credits": []}),
            json!({"credits": [
                {"status": "redeemed"}, {"status": "redeeming"},
                {"status": "expired"}, {"status": "unavailable"}
            ]}),
            json!({"availableCount": "bad", "credits": []}),
            json!({"availableCount": -1, "credits": [{"status": "expired"}]}),
        ] {
            assert!(
                CodexResetCredits::from_payload(&payload).is_known_empty(),
                "{payload}"
            );
        }
    }

    #[test]
    fn reset_credits_positive_or_uncertain_balances_are_not_known_empty() {
        for payload in [
            json!({"availableCount": 1, "credits": []}),
            json!({"availableCount": 2, "credits": [{"status": "redeemed"}]}),
            json!({}),
            json!({"availableCount": "0"}),
            json!({"availableCount": 0.5, "credits": [{}]}),
            json!({"credits": null}),
            json!({"credits": {}}),
            json!({"credits": [null]}),
            json!({"credits": [{"status": "redeemed"}, {}]}),
            json!({"credits": [{"status": "unknown"}]}),
            json!({"credits": [{"expiresAt": 1}]}),
            json!({"credits": [available_credit("past", json!(1))]}),
        ] {
            assert!(
                !CodexResetCredits::from_payload(&payload).is_known_empty(),
                "{payload}"
            );
        }
    }

    fn banked_reset_choice(
        weekly: Option<f64>,
        summary: Value,
    ) -> Result<(f64, SelectedResetCredit), &'static str> {
        let mut payload = codex_payload(100.0, weekly.unwrap_or_default());
        if weekly.is_none() {
            payload["result"]["rateLimitsByLimitId"]["codex"]["secondary"] = Value::Null;
        }
        payload["result"]["rateLimitResetCredits"] = summary;
        parse_codex_rate_limit_payload(&payload)
            .unwrap()
            .banked_reset(OffsetDateTime::UNIX_EPOCH)
    }

    #[test]
    fn banked_reset_requires_unrounded_weekly_eligibility() {
        let summary = json!({"availableCount": 1, "credits": [available_credit("a", Value::Null)]});
        assert_eq!(
            banked_reset_choice(Some(95.0), summary.clone()).unwrap().0,
            5.0
        );
        assert!(banked_reset_choice(Some(94.999), summary.clone()).is_err());
        assert!(banked_reset_choice(Some(12.0), summary.clone()).is_err());
        assert!(banked_reset_choice(None, summary).is_err());
    }

    #[test]
    fn banked_reset_orders_only_available_unexpired_codex_credits() {
        let mut redeemed = available_credit("redeemed", json!(1));
        redeemed["status"] = json!("redeemed");
        let mut other = available_credit("other", json!(1));
        other["resetType"] = json!("anotherProduct");
        let summary = json!({"availableCount": 7, "credits": [
            available_credit("never", Value::Null), available_credit("expired", json!(0)),
            available_credit("b",json!(2)), redeemed, available_credit("later",json!(9)),
            available_credit("a",json!(2)), available_credit("last", Value::Null), other
        ]});
        assert_eq!(banked_reset_choice(Some(100.0), summary).unwrap().1.id, "a");
        let summary = json!({"availableCount": 2, "credits": [
            available_credit("b",Value::Null), available_credit("a",Value::Null)
        ]});
        let selected = banked_reset_choice(Some(100.0), summary).unwrap().1;
        assert_eq!(
            (selected.id.as_str(), selected.expiry),
            ("a", CreditExpiry::Never)
        );
    }

    #[test]
    fn banked_reset_reconciles_distinct_ids_before_filtering() {
        let full = available_credit("a", json!(10));
        let choose = |count, other: Value| {
            banked_reset_choice(
                Some(95.0),
                json!({"availableCount": count, "credits": [full, other]}),
            )
        };
        assert!(choose(1, full.clone()).is_ok());
        assert!(choose(2, full.clone()).is_err());
        assert!(choose(2, available_credit("a", json!(0))).is_err());
        for (key, value) in [("status", "redeemed"), ("resetType", "anotherProduct")] {
            let mut conflicting = full.clone();
            conflicting[key] = json!(value);
            assert!(choose(1, conflicting).is_err());
        }
    }

    #[test]
    fn banked_reset_allows_unresolved_type_only_if_it_cannot_change_first_credit() {
        let known = available_credit("b", json!(10));
        for (id, expiry, eligible) in [
            ("a", json!(0), true),
            ("a", json!(9), false),
            ("a", json!(10), false),
            ("c", json!(10), true),
            ("a", json!(11), true),
            ("a", Value::Null, true),
            ("a", json!("invalid"), false),
        ] {
            let mut other = available_credit(id, expiry);
            other["resetType"] = json!("unknown");
            let summary = json!({"availableCount": 2, "credits": [other, known]});
            assert_eq!(
                banked_reset_choice(Some(95.0), summary)
                    .map(|(_, credit)| credit.id)
                    .ok()
                    .as_deref(),
                eligible.then_some("b")
            );
        }
    }

    #[test]
    fn banked_reset_fails_closed_for_partial_credit_details() {
        let full = available_credit("a", Value::Null);
        let mut partial = vec![
            json!({"availableCount": 1}),
            json!({"availableCount": 0, "credits": []}),
            json!({"availableCount": 2, "credits": [full]}),
            json!({"availableCount": 2, "credits": [full, full]}),
            json!({"availableCount": 1, "credits": [available_credit("a", json!("bad date"))]}),
        ];
        for key in ["id", "status", "resetType", "expiresAt"] {
            let mut missing = full.clone();
            missing.as_object_mut().unwrap().remove(key);
            partial.push(json!({"availableCount": 2, "credits": [full, missing]}));
        }
        for summary in partial {
            assert!(
                banked_reset_choice(Some(95.0), summary.clone()).is_err(),
                "{summary}"
            );
        }
    }

    #[test]
    fn codex_parser_captures_reset_credits_available_count() {
        let mut payload = codex_payload(12.0, 34.0);
        payload["result"]["rateLimitResetCredits"] = json!({
            "availableCount": 2
        });

        let parsed = parse_codex_rate_limit_payload(&payload).unwrap();

        assert_eq!(parsed.reset_credits.available_count(), Some(2));
        assert!(parsed.reset_credits.expiries_at_epoch_secs().is_empty());
        assert!(matches!(
            codex_rate_limit_check_from_payload(&payload),
            ProviderRateLimitCheck::Available(details)
                if details.reset_credits.available_count() == Some(2)
        ));
    }

    #[test]
    fn codex_parser_accepts_unix_second_reset_credit_expiries() {
        let mut payload = codex_payload(12.0, 34.0);
        payload["result"]["rateLimitResetCredits"] = json!({
            "availableCount": 2,
            "credits": [
                { "expiresAt": 1_784_294_400_i64 },
                { "expiresAt": 1_784_380_800_u64 }
            ]
        });

        let parsed = parse_codex_rate_limit_payload(&payload).unwrap();

        assert_eq!(parsed.reset_credits.available_count(), Some(2));
        assert_eq!(
            parsed.reset_credits.expiries_at_epoch_secs(),
            [1_784_294_400, 1_784_380_800]
        );
    }

    #[test]
    fn codex_parser_keeps_count_when_fewer_expiries_are_valid() {
        let mut payload = codex_payload(12.0, 34.0);
        payload["result"]["rateLimitResetCredits"] = json!({
            "availableCount": 2,
            "credits": [
                { "expiresAt": "2026-07-17T12:00:00Z" }
            ]
        });

        let parsed = parse_codex_rate_limit_payload(&payload).unwrap();

        assert_eq!(parsed.reset_credits.available_count(), Some(2));
        assert_eq!(
            parsed.reset_credits.expiries_at_epoch_secs(),
            [rfc3339_epoch("2026-07-17T12:00:00Z")]
        );
    }

    #[test]
    fn codex_parser_sorts_available_reset_credit_expiries_and_preserves_duplicates() {
        let mut payload = codex_payload(12.0, 34.0);
        payload["result"]["rateLimitResetCredits"] = json!({
            "availableCount": 4,
            "credits": [
                {
                    "status": "available",
                    "expiresAt": "2026-07-20T12:00:00Z"
                },
                {
                    "status": "AVAILABLE",
                    "expiresAt": "2026-07-17T12:00:00Z"
                },
                {
                    "expiresAt": "2026-07-18T12:00:00Z"
                },
                {
                    "expiresAt": "2026-07-17T12:00:00Z"
                }
            ]
        });

        let parsed = parse_codex_rate_limit_payload(&payload).unwrap();

        assert_eq!(
            parsed.reset_credits.expiries_at_epoch_secs(),
            [
                rfc3339_epoch("2026-07-17T12:00:00Z"),
                rfc3339_epoch("2026-07-17T12:00:00Z"),
                rfc3339_epoch("2026-07-18T12:00:00Z"),
                rfc3339_epoch("2026-07-20T12:00:00Z"),
            ]
        );
    }

    #[test]
    fn codex_parser_ignores_unavailable_or_expired_reset_credits() {
        let mut payload = codex_payload(12.0, 34.0);
        payload["result"]["rateLimitResetCredits"] = json!({
            "availableCount": 3,
            "credits": [
                {
                    "status": "unavailable",
                    "expiresAt": "2026-07-10T12:00:00Z"
                },
                {
                    "status": "expired",
                    "expiresAt": "2026-07-11T12:00:00Z"
                },
                {
                    "status": "available",
                    "expiresAt": "2026-07-20T12:00:00Z"
                }
            ]
        });

        let parsed = parse_codex_rate_limit_payload(&payload).unwrap();

        assert_eq!(
            parsed.reset_credits.expiries_at_epoch_secs(),
            [rfc3339_epoch("2026-07-20T12:00:00Z")]
        );
    }

    #[test]
    fn codex_parser_ignores_malformed_or_missing_reset_credit_expiry() {
        let mut payload = codex_payload(12.0, 34.0);
        payload["result"]["rateLimitResetCredits"] = json!({
            "availableCount": 2,
            "credits": [
                {
                    "status": "available",
                    "expiresAt": "not a timestamp"
                },
                {
                    "status": "available"
                },
                {
                    "status": "available",
                    "expiresAt": true
                }
            ]
        });

        let parsed = parse_codex_rate_limit_payload(&payload).unwrap();

        assert_eq!(parsed.reset_credits.available_count(), Some(2));
        assert!(parsed.reset_credits.expiries_at_epoch_secs().is_empty());
    }

    #[test]
    fn codex_parser_derives_available_count_from_valid_expiry_records() {
        let mut payload = codex_payload(12.0, 34.0);
        payload["result"]["rateLimitResetCredits"] = json!({
            "credits": [
                { "expiresAt": "2026-07-18T12:00:00Z" },
                { "status": "unavailable", "expiresAt": "2026-07-16T12:00:00Z" },
                { "status": "available", "expiresAt": "not a timestamp" },
                { "status": "Available", "expiresAt": "2026-07-17T12:00:00Z" }
            ]
        });

        let parsed = parse_codex_rate_limit_payload(&payload).unwrap();

        assert_eq!(parsed.reset_credits.available_count(), Some(2));
        assert_eq!(
            parsed.reset_credits.expiries_at_epoch_secs(),
            [
                rfc3339_epoch("2026-07-17T12:00:00Z"),
                rfc3339_epoch("2026-07-18T12:00:00Z"),
            ]
        );
    }

    #[test]
    fn codex_parser_caps_expiry_rows_to_available_count() {
        let mut payload = codex_payload(12.0, 34.0);
        payload["result"]["rateLimitResetCredits"] = json!({
            "availableCount": 2,
            "credits": [
                { "expiresAt": "2026-07-19T12:00:00Z" },
                { "expiresAt": "2026-07-17T12:00:00Z" },
                { "expiresAt": "2026-07-18T12:00:00Z" }
            ]
        });

        let parsed = parse_codex_rate_limit_payload(&payload).unwrap();

        assert_eq!(parsed.reset_credits.available_count(), Some(2));
        assert_eq!(
            parsed.reset_credits.expiries_at_epoch_secs(),
            [
                rfc3339_epoch("2026-07-17T12:00:00Z"),
                rfc3339_epoch("2026-07-18T12:00:00Z"),
            ]
        );
    }

    #[test]
    fn codex_parser_prefers_top_level_reset_credits() {
        let mut payload = codex_payload(12.0, 34.0);
        payload["result"]["rateLimitsByLimitId"]["codex"]["rateLimitResetCredits"] = json!({
            "availableCount": 1,
            "credits": [{ "expiresAt": "2026-07-17T12:00:00Z" }]
        });
        payload["result"]["rateLimitResetCredits"] = json!({
            "availableCount": 2,
            "credits": [
                { "expiresAt": "2026-07-17T12:00:00Z" },
                { "expiresAt": "2026-07-18T12:00:00Z" }
            ]
        });

        let parsed = parse_codex_rate_limit_payload(&payload).unwrap();

        assert_eq!(parsed.reset_credits.available_count(), Some(2));
        assert_eq!(
            parsed.reset_credits.expiries_at_epoch_secs(),
            [
                rfc3339_epoch("2026-07-17T12:00:00Z"),
                rfc3339_epoch("2026-07-18T12:00:00Z")
            ]
        );
    }

    #[test]
    fn codex_parser_uses_nested_reset_credits_as_legacy_fallback() {
        let mut payload = codex_payload(12.0, 34.0);
        payload["result"]["rateLimitsByLimitId"]["codex"]["rateLimitResetCredits"] = json!({
            "availableCount": 1,
            "credits": [{ "expiresAt": 1_784_294_400_i64 }]
        });

        let parsed = parse_codex_rate_limit_payload(&payload).unwrap();

        assert_eq!(parsed.reset_credits.available_count(), Some(1));
        assert_eq!(
            parsed.reset_credits.expiries_at_epoch_secs(),
            [1_784_294_400]
        );
    }

    #[test]
    fn codex_parser_marker_only_payload_is_unknown() {
        let payload = json!({
            "result": {
                "response": {
                    "type": "rate_limit_reached"
                }
            }
        });

        assert_unknown(&payload);
    }

    #[test]
    fn codex_parser_keeps_error_marker_detection_for_harness_failures() {
        let error = anyhow::anyhow!(
            "{}",
            r#"{"error":{"type":"rate_limit_reached","message":"limit reached"}}"#
        );

        let details = provider_rate_limit_error_details(HarnessKind::Codex, &error).unwrap();

        assert!(details.explicit_reached);
        assert!(details.windows.is_empty());
        assert_eq!(details.reset_credits.available_count(), None);
        assert!(details.reset_credits.expiries_at_epoch_secs().is_empty());
    }

    #[test]
    fn codex_parser_prefers_canonical_rate_limits_over_model_specific_buckets() {
        let payload = json!({
            "result": {
                "rateLimitsByLimitId": {
                    "codex_gpt_5": {
                        "primary": {
                            "usedPercent": 99,
                            "windowDurationMins": CODEX_FIVE_HOUR_WINDOW_MINS
                        }
                    }
                },
                "rateLimits": {
                    "primary": {
                        "usedPercent": 23,
                        "windowDurationMins": CODEX_FIVE_HOUR_WINDOW_MINS,
                        "resetsAt": 3_000
                    },
                    "secondary": {
                        "usedPercent": 35,
                        "windowDurationMins": CODEX_WEEKLY_WINDOW_MINS,
                        "resetsAt": 4_000
                    }
                }
            }
        });

        let parsed = parse_codex_rate_limit_payload(&payload).unwrap();

        assert_eq!(
            parsed
                .codex_five_hour_window()
                .unwrap()
                .resets_at_epoch_secs,
            Some(3_000)
        );
        assert_eq!(
            parsed.codex_weekly_window().unwrap().resets_at_epoch_secs,
            Some(4_000)
        );
        assert_eq!(parsed.codex_five_hour_window().unwrap().used_percent, 23.0);
        assert_eq!(parsed.codex_weekly_window().unwrap().used_percent, 35.0);
    }

    #[test]
    fn codex_parser_falls_back_to_codex_bucket_when_rate_limits_is_absent() {
        let parsed = parse_codex_rate_limit_payload(&codex_payload(23.0, 35.0)).unwrap();

        assert_eq!(parsed.codex_five_hour_window().unwrap().used_percent, 23.0);
        assert_eq!(parsed.codex_weekly_window().unwrap().used_percent, 35.0);
    }

    #[test]
    fn codex_unparseable_payload_is_unknown_without_blocking() {
        let payload = json!({"result": {"notRateLimits": true}});

        assert_unknown(&payload);
    }

    #[test]
    fn codex_payload_without_known_window_or_marker_is_unknown() {
        let payload = json!({
            "result": {
                "rateLimits": {
                    "primary": { "windowDurationMins": 60, "usedPercent": 20 },
                    "secondary": { "windowDurationMins": 1440, "usedPercent": 30 }
                }
            }
        });

        assert_unknown(&payload);
    }

    #[test]
    fn codex_parser_ignores_malformed_fallback_when_canonical_data_is_present() {
        let payload = json!({
            "result": {
                "rateLimitsByLimitId": {
                    "codex": [
                        { "windowDurationMins": 300, "usedPercent": 20 },
                        { "windowDurationMins": 10080, "usedPercent": 30 }
                    ]
                },
                "rateLimits": {
                    "primary": { "windowDurationMins": 300, "usedPercent": 1 },
                    "secondary": { "windowDurationMins": 10080, "usedPercent": 2 }
                }
            }
        });

        let parsed = parse_codex_rate_limit_payload(&payload).unwrap();

        assert_eq!(parsed.codex_five_hour_window().unwrap().used_percent, 1.0);
        assert_eq!(parsed.codex_weekly_window().unwrap().used_percent, 2.0);
    }

    #[test]
    fn codex_parser_rejects_malformed_canonical_data_without_falling_back() {
        let payload = json!({
            "result": {
                "rateLimits": null,
                "rateLimitsByLimitId": {
                    "codex": {
                        "primary": { "windowDurationMins": 300, "usedPercent": 20 },
                        "secondary": { "windowDurationMins": 10080, "usedPercent": 30 }
                    }
                }
            }
        });

        assert_unknown(&payload);
    }

    #[test]
    fn codex_parser_uses_only_canonical_window_fields() {
        let payload = json!({
            "result": {
                "rateLimits": {
                    "primary": {
                        "window_duration_mins": CODEX_FIVE_HOUR_WINDOW_MINS,
                        "used_percent": 50,
                        "resets_at": 1_000
                    },
                    "secondary": {
                        "windowDurationMinutes": CODEX_WEEKLY_WINDOW_MINS,
                        "usedPercentage": 60,
                        "resetAt": 2_000
                    }
                }
            }
        });

        assert_unknown(&payload);
    }

    #[test]
    fn codex_parser_does_not_collect_nested_window_objects() {
        let payload = json!({
            "result": {
                "rateLimits": {
                    "primary": {
                        "usage": {
                            "windowDurationMins": CODEX_FIVE_HOUR_WINDOW_MINS,
                            "usedPercent": 10
                        }
                    },
                    "secondary": {
                        "usage": {
                            "windowDurationMins": CODEX_WEEKLY_WINDOW_MINS,
                            "usedPercent": 20
                        }
                    }
                }
            }
        });

        assert_unknown(&payload);
    }
}
