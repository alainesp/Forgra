use crate::{
    bounded_process::{
        DOCTOR_PROBE_TIMEOUT, ProcessOptions, ProcessTermination, run_async_command,
    },
    commands::muse_command,
};
use serde::Deserialize;
use std::path::Path;
use tokio::time::Instant;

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
    allowance: Allowance,
}
#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Allowance {
    tier: Option<String>,
    as_of_ms: i64,
    window: Option<Window>,
    weekly: Option<Window>,
}
#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Window {
    used_percent: f64,
    resets_at_ms: i64,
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
fn parse(bytes: &[u8], now: i64) -> Option<Allowance> {
    let response: Usage = serde_json::from_slice(bytes).ok()?;
    let a = response.allowance;
    if response.schema_version != 1
        || !(now.saturating_sub(300_000)..=now.saturating_add(30_000)).contains(&a.as_of_ms)
        || [&a.window, &a.weekly]
            .into_iter()
            .flatten()
            .any(|w| !(0.0..=100.0).contains(&w.used_percent))
        || a.tier
            .as_ref()
            .is_some_and(|s| s.len() > 80 || s.chars().any(char::is_control))
        || a.label(now).is_empty()
    {
        return None;
    }
    Some(a)
}
pub(crate) fn now() -> i64 {
    (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}
pub(super) async fn reading(exe: &Path, root: &Path) -> Option<Allowance> {
    let bytes = output(exe, root, &["usage", "--json"]).await?;
    parse(&bytes, now())
}

#[cfg(not(test))]
pub(crate) async fn refresh() -> Option<Allowance> {
    let dir = tempfile::tempdir().ok()?;
    reading(&crate::commands::resolve_muse().ok()?, dir.path()).await
}
#[cfg(test)]
pub(crate) async fn refresh() -> Option<Allowance> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_json(value: serde_json::Value, now: i64) -> Option<Allowance> {
        parse(serde_json::to_vec(&value).unwrap().as_slice(), now)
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

    #[test]
    fn muse_allowance_requires_current_valid_windows() {
        let data = br#"{"schemaVersion":1,"allowance":{"asOfMs":1000000,"window":{"usedPercent":0,"resetsAtMs":1000001},"weekly":{"usedPercent":42,"resetsAtMs":2000000}}}"#;
        assert!(
            parse(data, 1000000)
                .unwrap()
                .label(1000000)
                .contains("5h 0%")
        );
        assert!(!parse(data, 1000001).unwrap().label(1000001).contains("5h"));
        assert!(parse(data, 1400000).is_none());
        assert!(parse(br#"{"schemaVersion":1,"allowance":null}"#, 1000000).is_none());
        assert!(
            parse(
                br#"{"schemaVersion":1,"allowance":{"asOfMs":1000000,"weekly":{"usedPercent":101,"resetsAtMs":2000000}}}"#,
                1000000
            )
            .is_none()
        );
    }

    #[test]
    fn muse_allowance_exposes_structured_windows_and_keeps_doctor_label() {
        let allowance = parse_json(valid_allowance(), 1_000_000).unwrap();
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
        let allowance = parse_json(
            serde_json::json!({
                "schemaVersion": 1,
                "allowance": {
                    "asOfMs": 1_000_000,
                    "weekly": {"usedPercent": 5, "resetsAtMs": 3_000_000}
                }
            }),
            1_000_000,
        )
        .unwrap();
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
            assert!(parse_json(value, now).is_none(), "{label}");
        }
        let mut boundary = valid_allowance();
        boundary["allowance"]["asOfMs"] = serde_json::json!(now - 300_000);
        assert!(parse_json(boundary, now).is_some());
        let mut ahead = valid_allowance();
        ahead["allowance"]["asOfMs"] = serde_json::json!(now + 30_000);
        assert!(parse_json(ahead, now).is_some());
    }
}
