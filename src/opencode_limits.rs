use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use camino::Utf8Path;
use serde_json::Value;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::bounded_process::{ProcessOptions, ProcessTermination, run_async_command};
use crate::commands::{background_harness_command, resolve_command};
use crate::workflows::types::HarnessKind;

const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_INPUT_BYTES: usize = 1024 * 1024;
const USAGE_LIMITS_ROUTE: &str = "/api/experimental/usage/limits";
pub(crate) const AUTH_FAILURE: &str = "OpenCode authentication failed. Check your login and retry.";

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Snapshot {
    pub(crate) workspace_digest: Option<[u8; 32]>,
    pub(crate) go: GoLimits,
    pub(crate) budgets: Vec<Budget>,
}

impl Snapshot {
    pub(crate) fn is_empty(&self) -> bool {
        self.go.is_empty() && self.budgets.is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct GoLimits {
    pub(crate) rolling: Option<GoMeter>,
    pub(crate) weekly: Option<GoMeter>,
    pub(crate) monthly: Option<GoMeter>,
}

impl GoLimits {
    pub(crate) fn is_empty(&self) -> bool {
        self.rolling.is_none() && self.weekly.is_none() && self.monthly.is_none()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GoMeter {
    pub(crate) used_percent: f64,
    pub(crate) limited: bool,
    pub(crate) resets_at_epoch_secs: Option<i64>,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Budget {
    pub(crate) limit_cents: i64,
    pub(crate) spent_cents: i64,
    pub(crate) coverage: BudgetCoverage,
    pub(crate) resets_at_epoch_secs: Option<i64>,
    /// Opaque ordering identifier. Never expose this in UI text or diagnostics.
    pub(crate) id: String,
}

impl std::fmt::Debug for Budget {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Budget")
            .field("limit_cents", &self.limit_cents)
            .field("spent_cents", &self.spent_cents)
            .field("coverage", &self.coverage)
            .field("resets_at_epoch_secs", &self.resets_at_epoch_secs)
            .field("id", &"<opaque>")
            .finish()
    }
}

impl Budget {
    pub(crate) fn remaining_cents(&self) -> i64 {
        self.limit_cents.saturating_sub(self.spent_cents).max(0)
    }

    pub(crate) fn reached(&self) -> bool {
        self.limit_cents == 0 || self.spent_cents >= self.limit_cents
    }

    pub(crate) fn spent_ratio(&self) -> f64 {
        if self.limit_cents <= 0 {
            f64::INFINITY
        } else {
            self.spent_cents as f64 / self.limit_cents as f64
        }
    }

    pub(crate) fn consumed_percent(&self) -> f64 {
        if self.limit_cents <= 0 {
            100.0
        } else {
            self.spent_ratio() * 100.0
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BudgetCoverage {
    AllSpend,
    Models {
        models: Vec<String>,
        vendors: Vec<String>,
    },
}

impl BudgetCoverage {
    pub(crate) fn breadth(&self) -> usize {
        match self {
            Self::AllSpend => usize::MAX,
            Self::Models { models, vendors } => models.len().saturating_add(vendors.len()),
        }
    }

    pub(crate) fn matches_models(&self, active_models: &[String]) -> bool {
        match self {
            Self::AllSpend => true,
            Self::Models { models, vendors } => active_models.iter().any(|active| {
                models.iter().any(|model| model == active)
                    || active
                        .split_once('/')
                        .map(|(provider, _)| provider)
                        .is_some_and(|provider| {
                            vendors
                                .iter()
                                .any(|vendor| vendor_matches_provider(vendor, provider))
                        })
            }),
        }
    }
}

fn normalized_vendor_key(value: &str) -> String {
    value
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn vendor_matches_provider(vendor: &str, provider: &str) -> bool {
    !vendor.trim().is_empty()
        && !provider.trim().is_empty()
        && normalized_vendor_key(vendor) == normalized_vendor_key(provider)
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum LimitsOutcome {
    Limits(Snapshot),
    NoLimits,
    Unsupported,
}

impl From<Snapshot> for LimitsOutcome {
    fn from(snapshot: Snapshot) -> Self {
        if snapshot.is_empty() {
            Self::NoLimits
        } else {
            Self::Limits(snapshot)
        }
    }
}

fn parse_decimal_cents(text: &str) -> Option<i64> {
    let (base, exponent) = match text.find(['e', 'E']) {
        Some(index) => (&text[..index], text[index + 1..].parse::<i32>().ok()?),
        None => (text, 0),
    };
    if exponent.unsigned_abs() > 100 || base.starts_with(['-', '+']) {
        return None;
    }
    let (integer, fraction) = base.split_once('.').unwrap_or((base, ""));
    if integer.chars().any(|ch| !ch.is_ascii_digit())
        || fraction.chars().any(|ch| !ch.is_ascii_digit())
        || (integer.is_empty() && fraction.is_empty())
    {
        return None;
    }
    let mut digits = String::with_capacity(integer.len() + fraction.len());
    digits.push_str(integer);
    digits.push_str(fraction);
    let mut value = digits.parse::<i128>().ok()?;
    let cents_scale = i32::try_from(fraction.len())
        .ok()?
        .checked_sub(exponent)?
        .checked_sub(2)?;
    if cents_scale > 0 {
        let divisor = 10_i128.checked_pow(u32::try_from(cents_scale).ok()?)?;
        if value % divisor != 0 {
            return None;
        }
        value /= divisor;
    } else if cents_scale < 0 {
        let multiplier = 10_i128.checked_pow(u32::try_from(-cents_scale).ok()?)?;
        value = value.checked_mul(multiplier)?;
    }
    (value >= 0).then(|| i64::try_from(value).ok()).flatten()
}

fn parse_usd_cents(value: &Value) -> Option<i64> {
    parse_decimal_cents(&value.as_number()?.to_string())
}

fn epoch_millis_to_secs(value: &Value) -> Option<i64> {
    let millis = value.as_f64()?;
    if !millis.is_finite() || millis < 0.0 || millis > i64::MAX as f64 {
        return None;
    }
    let seconds = (millis / 1000.0).floor();
    (seconds <= i64::MAX as f64).then_some(seconds as i64)
}

fn parse_optional_reset(object: &serde_json::Map<String, Value>) -> Option<i64> {
    object.get("resetsAt").and_then(epoch_millis_to_secs)
}

fn parse_meter(value: &Value) -> Option<GoMeter> {
    let object = value.as_object()?;
    let used_percent = object.get("percent")?.as_f64()?;
    if !used_percent.is_finite() || !(0.0..=100.0).contains(&used_percent) {
        return None;
    }
    let limited = object.get("limited")?.as_bool()?;
    Some(GoMeter {
        used_percent,
        limited,
        resets_at_epoch_secs: parse_optional_reset(object),
    })
}

fn parse_models(value: &Value) -> Option<Vec<String>> {
    let items = value.as_array()?;
    Some(
        items
            .iter()
            .filter_map(|item| {
                let object = item.as_object()?;
                let provider = object.get("providerID")?.as_str()?.trim();
                let model = object.get("modelID")?.as_str()?.trim();
                (!provider.is_empty() && !model.is_empty()).then(|| format!("{provider}/{model}"))
            })
            .collect(),
    )
}

fn parse_vendors(value: &Value) -> Option<Vec<String>> {
    let items = value.as_array()?;
    Some(
        items
            .iter()
            .filter_map(|item| {
                let vendor = item.as_str()?.trim();
                (!vendor.is_empty()).then(|| vendor.to_owned())
            })
            .collect(),
    )
}

fn parse_coverage(object: &serde_json::Map<String, Value>) -> Option<BudgetCoverage> {
    match object.get("coverage")?.as_str()? {
        "all" => Some(BudgetCoverage::AllSpend),
        "models" => {
            let models = match object.get("models") {
                None | Some(Value::Null) => Vec::new(),
                Some(value) => parse_models(value)?,
            };
            let vendors = match object.get("vendors") {
                None | Some(Value::Null) => Vec::new(),
                Some(value) => parse_vendors(value)?,
            };
            Some(BudgetCoverage::Models { models, vendors })
        }
        _ => None,
    }
}

fn parse_budget(value: &Value) -> Option<Budget> {
    let object = value.as_object()?;
    let id = object.get("id")?.as_str()?.trim();
    if id.is_empty() {
        return None;
    }
    let limit_cents = parse_usd_cents(object.get("limit")?)?;
    let spent_cents = parse_usd_cents(object.get("spent")?)?;
    let coverage = parse_coverage(object)?;
    Some(Budget {
        limit_cents,
        spent_cents,
        coverage,
        resets_at_epoch_secs: parse_optional_reset(object),
        id: id.to_owned(),
    })
}

fn parse_go(value: &Value, malformed: &mut bool) -> GoLimits {
    let Some(object) = value.as_object() else {
        *malformed = true;
        return GoLimits::default();
    };
    let mut go = GoLimits::default();
    for (key, assign) in [("rolling", 0_u8), ("weekly", 1), ("monthly", 2)] {
        let Some(meter) = object.get(key) else {
            continue;
        };
        if meter.is_null() {
            continue;
        }
        match parse_meter(meter) {
            Some(meter) => match assign {
                0 => go.rolling = Some(meter),
                1 => go.weekly = Some(meter),
                _ => go.monthly = Some(meter),
            },
            None => *malformed = true,
        }
    }
    go
}

pub(crate) fn parse_usage(input: &[u8]) -> LimitsOutcome {
    if input.len() > MAX_INPUT_BYTES {
        return LimitsOutcome::Unsupported;
    }
    let Ok(Value::Object(root)) = serde_json::from_slice::<Value>(input) else {
        return LimitsOutcome::Unsupported;
    };
    let Some(data) = root.get("data") else {
        return LimitsOutcome::Unsupported;
    };
    if data.is_null() {
        return LimitsOutcome::NoLimits;
    }
    let Some(object) = data.as_object() else {
        return LimitsOutcome::Unsupported;
    };
    let has_go = object.contains_key("go");
    let has_budgets = object.contains_key("budgets");
    if !has_go && !has_budgets {
        return LimitsOutcome::Unsupported;
    }
    let mut malformed = false;
    let go = match object.get("go") {
        None | Some(Value::Null) => GoLimits::default(),
        Some(value) => parse_go(value, &mut malformed),
    };
    let mut budgets = Vec::new();
    match object.get("budgets") {
        None | Some(Value::Null) => {}
        Some(Value::Array(items)) => {
            for item in items {
                match parse_budget(item) {
                    Some(budget) => budgets.push(budget),
                    None => malformed = true,
                }
            }
        }
        Some(_) => malformed = true,
    }
    budgets.sort_by(|left, right| left.id.cmp(&right.id));
    // Compare workspaces without retaining the provider's ID, name or URL.
    use sha2::{Digest, Sha256};
    let workspace_digest = data
        .pointer("/workspace/id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(|id| Sha256::digest(id.as_bytes()).into());
    let outcome = LimitsOutcome::from(Snapshot {
        go,
        budgets,
        workspace_digest,
    });
    if outcome == LimitsOutcome::NoLimits && malformed {
        LimitsOutcome::Unsupported
    } else {
        outcome
    }
}

pub(crate) async fn collect(
    launch_dir: &Utf8Path,
    shutdown: &CancellationToken,
) -> Result<LimitsOutcome> {
    collect_until(launch_dir, shutdown, Instant::now() + PROBE_TIMEOUT).await
}

fn check_probe(shutdown: &CancellationToken, deadline: Instant) -> Result<()> {
    ensure!(!shutdown.is_cancelled(), "OpenCode limits probe cancelled");
    ensure!(
        Instant::now() < deadline,
        "Timed out reading OpenCode limits."
    );
    Ok(())
}

async fn collect_until(
    launch_dir: &Utf8Path,
    shutdown: &CancellationToken,
    deadline: Instant,
) -> Result<LimitsOutcome> {
    check_probe(shutdown, deadline)?;
    let executable = resolve_command("opencode").context("Could not find OpenCode.")?;
    let mut command = background_harness_command(HarnessKind::OpenCode, &executable);
    let location_param = format!("location[directory]={launch_dir}");
    let directory_header = format!("x-opencode-directory: {launch_dir}");
    command
        .arg("api")
        .arg("get")
        .arg(USAGE_LIMITS_ROUTE)
        .arg("--param")
        .arg(&location_param)
        .arg("-H")
        .arg(&directory_header)
        .current_dir(launch_dir)
        .env("OPENCODE_DISABLE_AUTOUPDATE", "true");
    if !crate::opencode_trust::repo_is_trusted(launch_dir) {
        command.env("OPENCODE_DISABLE_PROJECT_CONFIG", "true");
    }
    let options = ProcessOptions {
        deadline,
        timeout: PROBE_TIMEOUT,
        termination: ProcessTermination::ProcessTree,
    };
    check_probe(shutdown, deadline)?;
    let output = run_async_command(command, "opencode usage limits", options, Some(shutdown)).await;
    check_probe(shutdown, deadline)?;
    let output = output.map_err(|_| anyhow!("Could not run OpenCode usage limits."))?;
    if output.status.success() {
        let outcome = parse_usage(&output.stdout);
        if outcome == LimitsOutcome::Unsupported {
            bail!("OpenCode usage limits request failed.");
        }
        check_probe(shutdown, deadline)?;
        return Ok(outcome);
    }

    let diagnostic = if output.stderr.trim_ascii().is_empty() {
        &output.stdout
    } else {
        &output.stderr
    };
    let diagnostic = String::from_utf8_lossy(diagnostic);
    let diagnostic = diagnostic.trim().to_ascii_lowercase();
    if [
        "http 401",
        "http 403",
        "unauthorized",
        "unauthenticated",
        "authentication required",
        "not logged in",
    ]
    .iter()
    .any(|message| diagnostic.contains(message))
    {
        bail!(AUTH_FAILURE);
    }
    if diagnostic.contains("http 404")
        || diagnostic.contains("http 405")
        || diagnostic.contains("404 not found")
        || diagnostic.contains("405 method not allowed")
        || diagnostic.contains("unknown command")
        || diagnostic.contains("unrecognized subcommand")
        || diagnostic.contains("unknown subcommand")
        || diagnostic.contains("unknown operation")
        || diagnostic.contains("no such command")
        || diagnostic.contains("unexpected argument")
        || diagnostic.contains("unknown option")
        || diagnostic.contains("unknown flag")
        || diagnostic.contains("unrecognized option")
        || diagnostic.contains("invalid option")
    {
        return Ok(LimitsOutcome::Unsupported);
    }
    if diagnostic.contains("network")
        || diagnostic.contains("timed out")
        || diagnostic.contains("timeout")
    {
        bail!("OpenCode usage limits request timed out or failed with a network error.");
    }
    bail!("OpenCode usage limits request failed.");
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn envelope(data: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "location": {"directory": "C:/workspace"},
            "data": data
        }))
        .unwrap()
    }

    fn meter(percent: f64, limited: bool, resets_at: i64) -> Value {
        json!({"percent": percent, "limited": limited, "resetsAt": resets_at})
    }

    #[test]
    fn parses_go_and_budgets_and_drops_unrelated_fields() {
        let input = envelope(json!({
            "workspace": {"id": "wrk_secret", "name": "private", "usageURL": "https://private.test"},
            "go": {
                "rolling": meter(42.0, false, 1_792_890_000_000_i64),
                "weekly": meter(18.0, false, 1_793_232_000_000_i64),
                "monthly": meter(100.0, true, 1_793_491_200_000_i64)
            },
            "budgets": [{
                "id": "rule_b",
                "limit": 20.25,
                "spent": 15.5,
                "scope": "each",
                "per": "model",
                "coverage": "models",
                "models": [{"providerID": "opencode", "modelID": "gpt-6-astra", "name": "GPT-6 Astra", "spent": 15.5}],
                "vendors": ["OpenAI"],
                "inputPriceAtLeast": 3,
                "picked": false,
                "shared": false,
                "resetsAt": 1_793_491_200_000_i64
            }, {
                "id": "rule_a",
                "limit": 5,
                "spent": 5,
                "scope": "combined",
                "per": "set",
                "coverage": "all",
                "models": [],
                "vendors": [],
                "picked": false,
                "shared": true,
                "resetsAt": 1_793_491_200_000_i64,
                "workspaceName": "private"
            }],
            "account": {"email": "private@example.com"}
        }));
        let LimitsOutcome::Limits(snapshot) = parse_usage(&input) else {
            panic!("expected limits");
        };
        assert_eq!(snapshot.go.rolling.as_ref().unwrap().used_percent, 42.0);
        assert_eq!(
            snapshot.go.rolling.as_ref().unwrap().resets_at_epoch_secs,
            Some(1_792_890_000)
        );
        assert!(snapshot.go.monthly.as_ref().unwrap().limited);
        assert_eq!(snapshot.budgets.len(), 2);
        assert_eq!(snapshot.budgets[0].id, "rule_a");
        assert_eq!(snapshot.budgets[0].limit_cents, 500);
        assert_eq!(snapshot.budgets[0].remaining_cents(), 0);
        assert_eq!(snapshot.budgets[1].limit_cents, 2025);
        assert_eq!(snapshot.budgets[1].spent_cents, 1550);
        assert_eq!(
            snapshot.budgets[1].coverage,
            BudgetCoverage::Models {
                models: vec!["opencode/gpt-6-astra".into()],
                vendors: vec!["OpenAI".into()]
            }
        );
        let debug = format!("{snapshot:?}");
        assert!(!debug.contains("wrk_secret"));
        assert!(!debug.contains("private"));
        assert!(!debug.contains("GPT-6 Astra"));
    }

    #[test]
    fn validates_go_and_budget_sections_independently() {
        // Keep a valid budget while discarding the malformed optional section.
        let malformed_go = envelope(json!({
            "go": {"rolling": {"percent": "bad"}, "weekly": meter(10.0, false, 1_000)},
            "budgets": [{
                "id": "rule",
                "limit": 10,
                "spent": 1,
                "coverage": "all",
                "resetsAt": 1_000
            }]
        }));
        let LimitsOutcome::Limits(snapshot) = parse_usage(&malformed_go) else {
            panic!("expected valid sections");
        };
        assert!(snapshot.go.rolling.is_none());
        assert!(snapshot.go.weekly.is_some());
        assert_eq!(snapshot.budgets.len(), 1);

        let malformed_budgets = envelope(json!({
            "go": {"rolling": meter(5.0, false, 1_000)},
            "budgets": [{"id": "bad", "limit": 1.005, "spent": 0, "coverage": "all"}, "bad"]
        }));
        let LimitsOutcome::Limits(snapshot) = parse_usage(&malformed_budgets) else {
            panic!("expected valid Go section");
        };
        assert_eq!(snapshot.go.rolling.as_ref().unwrap().used_percent, 5.0);
        assert!(snapshot.budgets.is_empty());

        let all_malformed = envelope(json!({"go": "bad", "budgets": "bad"}));
        assert_eq!(parse_usage(&all_malformed), LimitsOutcome::Unsupported);
    }

    #[test]
    fn reports_null_empty_and_unrecognized_responses() {
        assert_eq!(
            parse_usage(br#"{"location":{},"data":null}"#),
            LimitsOutcome::NoLimits
        );
        assert_eq!(
            parse_usage(&envelope(json!({"workspace": {}, "budgets": []}))),
            LimitsOutcome::NoLimits
        );
        assert_eq!(
            parse_usage(&envelope(json!({"go": {}, "budgets": []}))),
            LimitsOutcome::NoLimits
        );
        for input in [
            b"".as_slice(),
            b"not json",
            br#"{"unexpected": true}"#,
            br#"{"data": {"workspace": {}}}"#,
            br#"{"data": []}"#,
            br#"{"data": {"go": {}, "budgets": []}, "extra": 1}"#,
        ] {
            let outcome = parse_usage(input);
            if input == br#"{"data": {"go": {}, "budgets": []}, "extra": 1}"# {
                assert_eq!(outcome, LimitsOutcome::NoLimits);
            } else {
                assert_eq!(outcome, LimitsOutcome::Unsupported, "{input:?}");
            }
        }
        let oversized = vec![b' '; MAX_INPUT_BYTES + 1];
        assert_eq!(parse_usage(&oversized), LimitsOutcome::Unsupported);
    }

    #[test]
    fn preserves_cents_and_rejects_fractional_cents_without_rounding() {
        assert_eq!(parse_decimal_cents("0"), Some(0));
        assert_eq!(parse_decimal_cents("12.3"), Some(1230));
        assert_eq!(parse_decimal_cents("12.34"), Some(1234));
        assert_eq!(parse_decimal_cents("12.340"), Some(1234));
        assert_eq!(parse_decimal_cents("1e2"), Some(10_000));
        assert_eq!(parse_decimal_cents("12.345"), None);
        assert_eq!(parse_decimal_cents("-1"), None);
        assert_eq!(parse_decimal_cents("NaN"), None);
    }

    fn fake_usage_record(test: &str) -> Option<std::path::PathBuf> {
        crate::test_support::fake_harness_record(test, "opencode", "opencode-limits")
    }

    #[tokio::test]
    async fn fixture_serves_outcomes_and_runner_policy_without_leaking() {
        let Some(record) = fake_usage_record(
            "opencode_limits::tests::fixture_serves_outcomes_and_runner_policy_without_leaking",
        ) else {
            return;
        };
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let shutdown = CancellationToken::new();
        let scenario_path = record.with_extension("opencode-limits-scenario");
        for (scenario, expected) in [
            ("null", "no-limits"),
            ("unsupported", "failed"),
            ("unsupported-version", "unsupported"),
            ("combined", "limits"),
            ("partial-malformed", "limits"),
            ("zero-limit", "limits"),
            ("failed", "failed"),
            ("null", "no-limits"),
        ] {
            std::fs::write(&scenario_path, scenario).unwrap();
            let outcome = collect(&root, &shutdown).await;
            match expected {
                "no-limits" => assert_eq!(outcome.unwrap(), LimitsOutcome::NoLimits, "{scenario}"),
                "unsupported" => {
                    assert_eq!(outcome.unwrap(), LimitsOutcome::Unsupported, "{scenario}")
                }
                "limits" => {
                    let LimitsOutcome::Limits(snapshot) = outcome.unwrap() else {
                        panic!("expected limits for {scenario}");
                    };
                    assert!(!snapshot.is_empty(), "{scenario}");
                    if scenario == "partial-malformed" {
                        assert!(snapshot.go.rolling.is_none());
                        assert!(snapshot.go.weekly.is_some());
                        assert_eq!(snapshot.budgets.len(), 1);
                    }
                    if scenario == "zero-limit" {
                        assert!(snapshot.budgets[0].reached());
                        assert_eq!(snapshot.budgets[0].remaining_cents(), 0);
                    }
                }
                "failed" => {
                    let error = format!("{:#}", outcome.unwrap_err());
                    assert_eq!(error, "OpenCode usage limits request failed.");
                    for secret in ["private@example.com", "wrk_fixture_private", "HTTP 503"] {
                        assert!(!error.contains(secret), "{secret}: {error}");
                    }
                }
                _ => unreachable!(),
            }
        }
        let calls = std::fs::read_to_string(&record).unwrap();
        assert_eq!(calls.lines().count(), 8);
        for line in calls.lines() {
            let call: Value = serde_json::from_str(line).unwrap();
            let args = call["args"].as_array().unwrap();
            let args: Vec<_> = args.iter().map(|value| value.as_str().unwrap()).collect();
            assert_eq!(&args[..3], ["api", "get", "/api/experimental/usage/limits"]);
            assert!(args.contains(&"--param"));
            assert!(args.contains(&"-H"));
            assert!(args.iter().any(|arg| arg.contains(&root.to_string())));
            assert!(!args.iter().any(|arg| arg.contains("private@example.com")));
            let cwd = call["cwd"].as_str().unwrap();
            assert_eq!(
                std::fs::canonicalize(cwd).unwrap(),
                std::fs::canonicalize(&root).unwrap()
            );
        }
        let env: Value = serde_json::from_str(
            &std::fs::read_to_string(record.with_extension("opencode-limits-env")).unwrap(),
        )
        .unwrap();
        assert_eq!(env["OPENCODE_DISABLE_AUTOUPDATE"], json!("true"));
        assert_eq!(env["OPENCODE_DISABLE_PROJECT_CONFIG"], json!("true"));

        let (_repo_temp, repo) = crate::test_support::temp_git_repo();
        crate::opencode_trust::trust_opencode_repository_only(&repo).unwrap();
        std::fs::write(&scenario_path, "combined").unwrap();
        assert!(matches!(
            collect(&repo, &shutdown).await.unwrap(),
            LimitsOutcome::Limits(_)
        ));
        let env: Value = serde_json::from_str(
            &std::fs::read_to_string(record.with_extension("opencode-limits-env")).unwrap(),
        )
        .unwrap();
        assert_eq!(env["OPENCODE_DISABLE_AUTOUPDATE"], json!("true"));
        assert!(env["OPENCODE_DISABLE_PROJECT_CONFIG"].is_null());
    }

    #[tokio::test]
    async fn fixture_cancellation_and_timeout_reap_the_process_tree() {
        let Some(record) = fake_usage_record(
            "opencode_limits::tests::fixture_cancellation_and_timeout_reap_the_process_tree",
        ) else {
            return;
        };
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let scenario_path = record.with_extension("opencode-limits-scenario");
        std::fs::write(&scenario_path, "hang").unwrap();
        let shutdown = CancellationToken::new();
        let expired = collect_until(&root, &shutdown, Instant::now()).await;
        assert!(expired.is_err());
        for cancel in [false, true] {
            let _ = std::fs::remove_file(record.with_extension("opencode-limits-ready"));
            let ready = record.with_extension("opencode-limits-ready");
            let interrupt_when_running = async {
                tokio::time::timeout(Duration::from_secs(10), async {
                    while !ready.exists() {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .expect("usage limits child did not acquire its lock");
                if cancel {
                    shutdown.cancel();
                } else {
                    tokio::time::pause();
                    tokio::time::advance(PROBE_TIMEOUT).await;
                    tokio::time::resume();
                }
            };
            let (result, ()) = tokio::join!(collect(&root, &shutdown), interrupt_when_running);
            let error = result.unwrap_err().to_string();
            let expected = if cancel { "cancelled" } else { "Timed out" };
            assert!(error.contains(expected), "{error}");
            let file = std::fs::File::open(record.with_extension("opencode-limits-lock")).unwrap();
            file.try_lock()
                .expect("usage limits descendant still running");
        }
    }

    #[test]
    fn budget_reached_ratio_and_coverage_matching_follow_provider_ids() {
        let all = Budget {
            limit_cents: 2_000,
            spent_cents: 1_500,
            coverage: BudgetCoverage::AllSpend,
            resets_at_epoch_secs: Some(100),
            id: "a".into(),
        };
        assert_eq!(all.remaining_cents(), 500);
        assert!(!all.reached());
        assert_eq!(all.consumed_percent(), 75.0);
        assert!(all.coverage.matches_models(&[]));
        let zero = Budget {
            limit_cents: 0,
            spent_cents: 0,
            ..all.clone()
        };
        assert!(zero.reached());
        assert_eq!(zero.remaining_cents(), 0);
        assert!(zero.spent_ratio().is_infinite());
        let models = BudgetCoverage::Models {
            models: vec!["opencode/gpt-6-astra".into()],
            vendors: vec!["OpenAI".into()],
        };
        assert!(models.matches_models(&["opencode/gpt-6-astra".into()]));
        assert!(!models.matches_models(&["opencode/other".into()]));
        assert!(models.matches_models(&["OpenAI/gpt-6".into()]));
        assert!(!models.matches_models(&[]));
    }
}
