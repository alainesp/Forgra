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
#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Allowance {
    tier: Option<String>,
    as_of_ms: i64,
    window: Option<Window>,
    weekly: Option<Window>,
}
#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
struct Window {
    used_percent: f64,
    resets_at_ms: i64,
}

impl Allowance {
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
    pub(crate) fn detail(&self, now: i64) -> String {
        let mut text = format!(
            "{} {}",
            self.tier.as_deref().unwrap_or("Muse"),
            self.label(now)
        );
        for (label, window) in [("5h", &self.window), ("weekly", &self.weekly)] {
            if let Some(w) = window
                && w.resets_at_ms > now
            {
                text.push_str(&format!(
                    " · {label} resets in {} min",
                    w.resets_at_ms.saturating_sub(now).saturating_add(59999) / 60000
                ));
            }
        }
        text
    }
    pub(crate) fn stale(&self, now: i64) -> bool {
        now - self.as_of_ms > 300_000
    }
}
fn parse(bytes: &[u8], now: i64) -> Option<Allowance> {
    let response: Usage = serde_json::from_slice(bytes).ok()?;
    let a = response.allowance;
    if response.schema_version != 1
        || !(now - 300_000..=now + 30_000).contains(&a.as_of_ms)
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
    #[test]
    fn muse_allowance_requires_current_valid_windows() {
        let data=br#"{"schemaVersion":1,"allowance":{"asOfMs":1000000,"window":{"usedPercent":0,"resetsAtMs":1000001},"weekly":{"usedPercent":42,"resetsAtMs":2000000}}}"#;
        assert!(
            parse(data, 1000000)
                .unwrap()
                .label(1000000)
                .contains("5h 0%")
        );
        assert!(!parse(data, 1000001).unwrap().label(1000001).contains("5h"));
        assert!(parse(data, 1400000).is_none());
        assert!(parse(br#"{"schemaVersion":1,"allowance":null}"#, 1000000).is_none());
        assert!(parse(br#"{"schemaVersion":1,"allowance":{"asOfMs":1000000,"weekly":{"usedPercent":101,"resetsAtMs":2000000}}}"#,1000000).is_none());
    }
}
