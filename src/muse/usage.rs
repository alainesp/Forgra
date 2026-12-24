use crate::{
    bounded_process::{
        DOCTOR_PROBE_TIMEOUT, ProcessOptions, ProcessTermination, run_async_command,
    },
    commands::muse_command,
    json_object::JsonObject,
};
use serde::{Deserialize, Deserializer};
use std::path::Path;
use tokio::time::Instant;

const NO_USAGE_REASON: &str = "server_sent_no_usage";

async fn output(exe: &Path, root: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let mut cmd = muse_command(exe);
    cmd.args(args).current_dir(root);
    let result = run_async_command(
        cmd,
        "Muse diagnostic",
        ProcessOptions {
            deadline: Instant::now() + DOCTOR_PROBE_TIMEOUT,
            timeout: DOCTOR_PROBE_TIMEOUT,
            termination: ProcessTermination::ProcessTree,
        },
        None,
    )
    .await
    .ok()?;
    (result.status.success() && result.stdout.len() <= 65536).then_some(result.stdout)
}

pub(super) async fn version(exe: &Path, root: &Path) -> Option<String> {
    let bytes = output(exe, root, &["--version"]).await?;
    let version = std::str::from_utf8(&bytes)
        .ok()?
        .trim()
        .strip_prefix("Muse Code ")?;
    (version.len() < 80
        && version.starts_with(|c: char| c.is_ascii_digit())
        && version
            .chars()
            .all(|c| c.is_ascii_digit() || ". ()-R".contains(c)))
    .then(|| version.to_owned())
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
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum UsageOutcome {
    Reading(Allowance),
    NoUsage,
    Unavailable,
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
        };
        Self {
            tier: tier.map(str::to_owned),
            as_of_ms,
            window: five_hour.map(window),
            weekly: weekly.map(window),
        }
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

fn validate_allowance(a: Allowance, now: i64) -> UsageOutcome {
    if !(now.saturating_sub(300_000)..=now.saturating_add(30_000)).contains(&a.as_of_ms)
        || [&a.window, &a.weekly]
            .into_iter()
            .flatten()
            .any(|w| !(0.0..=100.0).contains(&w.used_percent))
        || a.tier
            .as_ref()
            .is_some_and(|s| s.trim().is_empty() || s.len() > 80 || s.chars().any(char::is_control))
        || a.label(now).is_empty()
    {
        return UsageOutcome::Unavailable;
    }
    UsageOutcome::Reading(a)
}
pub(crate) fn now() -> i64 {
    (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}
async fn read(exe: &Path, root: &Path) -> UsageOutcome {
    let Some(bytes) = output(exe, root, &["usage", "--json"]).await else {
        return UsageOutcome::Unavailable;
    };
    parse(&bytes, now())
}
pub(super) async fn reading(exe: &Path, root: &Path) -> Option<Allowance> {
    read(exe, root).await.into_reading()
}

// Stable UsageReadResult has no CLI envelope. An empty result means the
// host has not observed subscription data for the current account.
fn parse_msp(result: serde_json::Value, now: i64) -> UsageOutcome {
    if result == serde_json::json!({}) {
        return UsageOutcome::NoUsage;
    }
    let usage = &result["usage"];
    let window = &usage["window"];
    let weekly = &usage["weekly"];
    let parse_window = |value: &serde_json::Value| {
        Some(Window {
            used_percent: value["usedPercent"].as_u64()? as f64,
            resets_at_ms: value["resetsAtMs"].as_i64()?,
        })
    };
    let (Some(as_of_ms), Some(tier), Some(window), Some(weekly)) = (
        usage["observedAtMs"].as_i64(),
        usage["tier"].as_str(),
        parse_window(window).filter(|_| window["windowDurationMins"] == 300),
        parse_window(weekly),
    ) else {
        return UsageOutcome::Unavailable;
    };
    validate_allowance(
        Allowance {
            tier: Some(tier.into()),
            as_of_ms,
            window: Some(window),
            weekly: Some(weekly),
        },
        now,
    )
}

async fn resolve_usage(
    cli: impl Future<Output = UsageOutcome>,
    fallback: impl Future<Output = UsageOutcome>,
) -> UsageOutcome {
    let first = cli.await;
    if matches!(first, UsageOutcome::Reading(_)) {
        return first;
    }
    match fallback.await {
        UsageOutcome::Unavailable => first,
        result => result,
    }
}

#[cfg(not(test))]
pub(crate) async fn refresh() -> UsageOutcome {
    let Ok(dir) = tempfile::tempdir() else {
        return UsageOutcome::Unavailable;
    };
    let Ok(exe) = crate::commands::resolve_muse() else {
        return UsageOutcome::Unavailable;
    };
    resolve_usage(read(&exe, dir.path()), async {
        let mut stage = super::Stage::Startup;
        match super::restricted_probe(&exe, dir.path(), &mut stage, super::usage_probe).await {
            Ok(result) => parse_msp(result, now()),
            Err(_) => UsageOutcome::Unavailable,
        }
    })
    .await
}
#[cfg(test)]
pub(crate) async fn refresh() -> UsageOutcome {
    UsageOutcome::Unavailable
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn muse_usage_sources_and_validation() {
        use UsageOutcome::*;
        use serde_json::json;
        let data = json!({"usage":{"observedAtMs":1000000,"tier":"Pro",
            "window":{"windowDurationMins":300,"usedPercent":25,"resetsAtMs":2000000},
            "weekly":{"usedPercent":42,"resetsAtMs":3000000}}});
        let reading = parse_msp(data.clone(), 1000000);
        assert_eq!(
            reading,
            Reading(Allowance::fixture(
                Some("Pro"),
                1000000,
                Some((25., 2000000)),
                Some((42., 3000000))
            ))
        );
        for first in [reading.clone(), NoUsage, Unavailable] {
            for second in [reading.clone(), NoUsage, Unavailable] {
                let mut calls = 0;
                let result = resolve_usage(async { first.clone() }, async {
                    calls += 1;
                    second.clone()
                })
                .await;
                assert_eq!(calls, usize::from(first != reading));
                assert_eq!(
                    result,
                    if first == reading || second == Unavailable {
                        first.clone()
                    } else {
                        second
                    }
                );
            }
        }
        assert_eq!(parse_msp(json!({}), 0), NoUsage);
        for invalid in [
            json!({"usage":null}),
            json!({"reason":"unknown"}),
            json!([]),
        ] {
            assert_eq!(parse_msp(invalid, 0), Unavailable);
        }
        for time in [969999, 1300001] {
            assert_eq!(parse_msp(data.clone(), time), Unavailable);
        }
        for time in [970000, 1300000] {
            assert_eq!(parse_msp(data.clone(), time), reading);
        }
        for invalid in [json!(101), json!(-1), json!(1.5), json!("2")] {
            let mut altered = data.clone();
            altered["usage"]["window"]["usedPercent"] = invalid;
            assert_eq!(parse_msp(altered, 1000000), Unavailable);
        }
    }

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
        assert_eq!(
            parse(
                br#"{"schemaVersion":1,"allowance":{"asOfMs":1000000,"weekly":{"usedPercent":101,"resetsAtMs":2000000}}}"#,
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
        let five_hour = allowance.five_hour().unwrap();
        assert_eq!(five_hour.used_percent(), 25.0);
        assert_eq!(five_hour.resets_at_ms(), 2_000_000);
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
            ("percentage above 100", {
                let mut value = valid_allowance();
                value["allowance"]["weekly"]["usedPercent"] = serde_json::json!(100.1);
                value
            }),
            ("long tier", {
                let mut value = valid_allowance();
                value["allowance"]["tier"] = serde_json::json!("x".repeat(81));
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
        invalid_allowance["allowance"]["window"]["usedPercent"] = serde_json::json!(101);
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
}
