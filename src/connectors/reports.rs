use camino::Utf8PathBuf;
use serde::Serialize;
use uuid::Uuid;

use super::config::TrackerProvider;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConnectorAutoStartedTask {
    pub task_id: Uuid,
    pub task_dir: Utf8PathBuf,
    pub workflow_id: String,
    pub prompt: String,
    pub connector_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConnectorSyncReport {
    pub connector_id: String,
    pub provider: TrackerProvider,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub imported: usize,
    pub updated: usize,
    pub removed: usize,
    pub ignored: usize,
    pub auto_started: usize,
    pub auto_start_failed: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub auto_started_tasks: Vec<ConnectorAutoStartedTask>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    pub status: String,
}

impl ConnectorSyncReport {
    fn failed(&self) -> bool {
        self.enabled && self.status == "failed"
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConnectorsSyncReport {
    pub status: String,
    pub reports: Vec<ConnectorSyncReport>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

impl ConnectorsSyncReport {
    pub fn from_reports(reports: Vec<ConnectorSyncReport>) -> Self {
        let mut enabled_count = 0;
        let mut failed_count = 0;
        let mut warnings = Vec::new();
        for report in &reports {
            if report.enabled {
                enabled_count += 1;
            }
            if report.failed() {
                failed_count += 1;
                let error = report.error.as_deref().unwrap_or("unknown error");
                warnings.push(format!(
                    "connector '{}' ({}) failed: {error}",
                    report.connector_id,
                    report.provider.id()
                ));
            }
            warnings.extend(
                report
                    .warnings
                    .iter()
                    .map(|warning| format!("connector '{}': {warning}", report.connector_id)),
            );
        }
        let status = if enabled_count > 0 && failed_count == enabled_count {
            "failed"
        } else if !warnings.is_empty() {
            "warning"
        } else {
            "ok"
        }
        .to_owned();
        Self {
            status,
            reports,
            warnings,
        }
    }

    pub fn totals(&self) -> ConnectorSyncTotals {
        let mut totals = ConnectorSyncTotals::default();
        for report in &self.reports {
            if report.failed() {
                totals.failed += 1;
            }
            totals.imported += report.imported;
            totals.updated += report.updated;
            totals.removed += report.removed;
            totals.ignored += report.ignored;
            totals.auto_started += report.auto_started;
            totals.auto_start_failed += report.auto_start_failed;
        }
        totals
    }

    pub fn auto_started_tasks(&self) -> Vec<ConnectorAutoStartedTask> {
        self.reports
            .iter()
            .flat_map(|report| report.auto_started_tasks.clone())
            .collect()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ConnectorSyncTotals {
    pub failed: usize,
    pub imported: usize,
    pub updated: usize,
    pub removed: usize,
    pub ignored: usize,
    pub auto_started: usize,
    pub auto_start_failed: usize,
}

#[cfg(test)]
mod tests {
    use camino::Utf8PathBuf;
    use serde_json::json;
    use uuid::Uuid;

    use super::{ConnectorAutoStartedTask, ConnectorSyncReport, ConnectorsSyncReport};
    use crate::connectors::TrackerProvider;

    fn report(
        connector_id: &str,
        provider: TrackerProvider,
        enabled: bool,
        status: &str,
    ) -> ConnectorSyncReport {
        ConnectorSyncReport {
            connector_id: connector_id.to_owned(),
            provider,
            enabled,
            error: None,
            imported: 0,
            updated: 0,
            removed: 0,
            ignored: 0,
            auto_started: 0,
            auto_start_failed: 0,
            auto_started_tasks: Vec::new(),
            warnings: Vec::new(),
            status: status.to_owned(),
        }
    }

    #[test]
    fn empty_and_disabled_only_reports_are_ok() {
        let empty = ConnectorsSyncReport::from_reports(Vec::new());
        assert_eq!(empty.status, "ok");
        assert!(empty.warnings.is_empty());

        let disabled = ConnectorsSyncReport::from_reports(vec![report(
            "github",
            TrackerProvider::GitHub,
            false,
            "failed",
        )]);
        assert_eq!(disabled.status, "ok");
        assert!(disabled.warnings.is_empty());
    }

    #[test]
    fn partial_failure_is_a_warning() {
        let mut failed = report("github", TrackerProvider::GitHub, true, "failed");
        failed.error = Some("unavailable".to_owned());
        let report = ConnectorsSyncReport::from_reports(vec![
            failed,
            report("linear", TrackerProvider::Linear, true, "ok"),
        ]);

        assert_eq!(report.status, "warning");
    }

    #[test]
    fn all_enabled_reports_failing_is_failed() {
        let report = ConnectorsSyncReport::from_reports(vec![
            report("github", TrackerProvider::GitHub, true, "failed"),
            report("linear", TrackerProvider::Linear, true, "failed"),
            report("jira", TrackerProvider::Jira, false, "ok"),
        ]);

        assert_eq!(report.status, "failed");
    }

    #[test]
    fn warnings_are_prefixed_and_ordered_with_missing_error_fallback() {
        let mut github = report("primary", TrackerProvider::GitHub, true, "failed");
        github.error = Some("unavailable".to_owned());
        github.warnings.push("stale issue".to_owned());
        let mut jira = report("tickets", TrackerProvider::Jira, true, "ok");
        jira.warnings.push("rate limited".to_owned());
        let linear = report("roadmap", TrackerProvider::Linear, true, "failed");

        let report = ConnectorsSyncReport::from_reports(vec![github, jira, linear]);

        assert_eq!(
            report.warnings,
            vec![
                "connector 'primary' (github) failed: unavailable",
                "connector 'primary': stale issue",
                "connector 'tickets': rate limited",
                "connector 'roadmap' (linear) failed: unknown error",
            ]
        );
    }

    #[test]
    fn totals_count_enabled_failures_and_sum_all_counters() {
        let mut enabled_failure = report("github", TrackerProvider::GitHub, true, "failed");
        enabled_failure.imported = 1;
        enabled_failure.updated = 2;
        enabled_failure.removed = 3;
        enabled_failure.ignored = 4;
        enabled_failure.auto_started = 5;
        enabled_failure.auto_start_failed = 6;
        let mut disabled_failure = report("linear", TrackerProvider::Linear, false, "failed");
        disabled_failure.imported = 10;
        disabled_failure.updated = 20;
        disabled_failure.removed = 30;
        disabled_failure.ignored = 40;
        disabled_failure.auto_started = 50;
        disabled_failure.auto_start_failed = 60;

        let totals =
            ConnectorsSyncReport::from_reports(vec![enabled_failure, disabled_failure]).totals();

        assert_eq!(totals.failed, 1);
        assert_eq!(totals.imported, 11);
        assert_eq!(totals.updated, 22);
        assert_eq!(totals.removed, 33);
        assert_eq!(totals.ignored, 44);
        assert_eq!(totals.auto_started, 55);
        assert_eq!(totals.auto_start_failed, 66);
    }

    #[test]
    fn serialization_keeps_field_names_and_omits_empty_values() {
        let mut github = report("github", TrackerProvider::GitHub, true, "ok");
        github.auto_started_tasks.push(ConnectorAutoStartedTask {
            task_id: Uuid::nil(),
            task_dir: Utf8PathBuf::from("tasks/example"),
            workflow_id: "sync".to_owned(),
            prompt: "implement".to_owned(),
            connector_id: "github".to_owned(),
        });

        let report = ConnectorsSyncReport::from_reports(vec![github]);

        assert_eq!(
            serde_json::to_value(report).unwrap(),
            json!({
                "status": "ok",
                "reports": [{
                    "connector_id": "github",
                    "provider": "github",
                    "enabled": true,
                    "imported": 0,
                    "updated": 0,
                    "removed": 0,
                    "ignored": 0,
                    "auto_started": 0,
                    "auto_start_failed": 0,
                    "auto_started_tasks": [{
                        "task_id": "00000000-0000-0000-0000-000000000000",
                        "task_dir": "tasks/example",
                        "workflow_id": "sync",
                        "prompt": "implement",
                        "connector_id": "github"
                    }],
                    "status": "ok"
                }]
            })
        );
    }
}
