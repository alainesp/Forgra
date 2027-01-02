use std::collections::BTreeSet;

use anyhow::{Result, anyhow};
use camino::Utf8Path;
use time::OffsetDateTime;

use crate::runtime_config::effective_max_active_tasks;
use crate::task_runner::TaskOptions;
use crate::workflows::types::WorkflowInput;

use super::backlog::{
    BacklogReconcileStats, RemoteTrackerIssue, TrackerBacklog, for_each_task,
    task_connector_remote_id,
};
use super::claim::{
    BacklogCheckOutcome, TrackerClaimApiRefs, claim_verified_remote_issue_with_refs,
    verify_tracker_issue_with_config,
};
use super::config::{TrackerConnectorConfig, TrackerProvider, load_connector_config};
use super::jira::{
    JiraApi, SharedJiraApi, jira_remote_issue, jira_site_url, jira_sync_jql, real_jira_api,
};
use super::linear::{LinearApi, SharedLinearApi, linear_remote_issue, real_linear_api};
use super::reports::{ConnectorAutoStartedTask, ConnectorSyncReport, ConnectorsSyncReport};
use super::source::TrackerStartedTaskLink;
use super::state::{TrackerLastSyncStatus, load_connector_state, update_connector_state};

pub fn sync_all_trackers(base: &Utf8Path) -> Result<ConnectorsSyncReport> {
    sync_trackers_with_apis(base, None, None, None, None)
}

pub fn sync_selected_trackers(
    base: &Utf8Path,
    connector_ids: &[String],
) -> Result<ConnectorsSyncReport> {
    let selected = connector_ids.iter().cloned().collect::<BTreeSet<_>>();
    sync_trackers_with_apis(base, None, None, None, Some(&selected))
}

pub fn sync_all_trackers_with_apis(
    base: &Utf8Path,
    github_api: Option<crate::github::SharedGitHubApi>,
    linear_api: Option<SharedLinearApi>,
) -> Result<ConnectorsSyncReport> {
    sync_trackers_with_apis(base, github_api, linear_api, None, None)
}

pub fn sync_all_trackers_with_jira_api(
    base: &Utf8Path,
    github_api: Option<crate::github::SharedGitHubApi>,
    linear_api: Option<SharedLinearApi>,
    jira_api: Option<SharedJiraApi>,
) -> Result<ConnectorsSyncReport> {
    sync_trackers_with_apis(base, github_api, linear_api, jira_api, None)
}

pub(super) fn sync_trackers_with_apis(
    base: &Utf8Path,
    github_api: Option<crate::github::SharedGitHubApi>,
    linear_api: Option<SharedLinearApi>,
    jira_api: Option<SharedJiraApi>,
    selected: Option<&BTreeSet<String>>,
) -> Result<ConnectorsSyncReport> {
    let config = load_connector_config(base)?;
    let mut reports = Vec::new();
    for (connector_id, tracker) in config.trackers {
        if selected.is_some_and(|selected| !selected.contains(&connector_id)) {
            continue;
        }
        if !tracker.enabled {
            reports.push(disabled_report(connector_id, tracker.provider));
            continue;
        }
        let report = match sync_tracker_with_apis(
            base,
            &connector_id,
            &tracker,
            github_api.clone(),
            linear_api.clone(),
            jira_api.clone(),
        ) {
            Ok(report) => report,
            Err(error) => failed_report(base, &connector_id, tracker.provider, error),
        };
        reports.push(report);
    }
    Ok(ConnectorsSyncReport::from_reports(reports))
}

fn sync_tracker_with_apis(
    base: &Utf8Path,
    connector_id: &str,
    tracker: &TrackerConnectorConfig,
    github_api: Option<crate::github::SharedGitHubApi>,
    linear_api: Option<SharedLinearApi>,
    jira_api: Option<SharedJiraApi>,
) -> Result<ConnectorSyncReport> {
    match tracker.provider {
        TrackerProvider::GitHub => {
            let api = match github_api {
                Some(api) => api,
                None => crate::github::real_github_api()?,
            };
            crate::github::sync_github_tracker(base, connector_id, tracker, api.as_ref())
        }
        TrackerProvider::Linear => {
            let api = match linear_api {
                Some(api) => api,
                None => real_linear_api()?,
            };
            sync_linear_tracker(base, connector_id, tracker, api.as_ref())
        }
        TrackerProvider::Jira => {
            let api = match jira_api {
                Some(api) => api,
                None => real_jira_api(base, jira_site_url(tracker, connector_id)?)?,
            };
            sync_jira_tracker(base, connector_id, tracker, api.as_ref())
        }
    }
}

fn disabled_report(connector_id: String, provider: TrackerProvider) -> ConnectorSyncReport {
    ConnectorSyncReport {
        connector_id,
        provider,
        enabled: false,
        error: None,
        imported: 0,
        updated: 0,
        removed: 0,
        ignored: 0,
        auto_started: 0,
        auto_start_failed: 0,
        auto_started_tasks: Vec::new(),
        warnings: Vec::new(),
        status: "disabled".to_owned(),
    }
}

fn failed_report(
    base: &Utf8Path,
    connector_id: &str,
    provider: TrackerProvider,
    error: anyhow::Error,
) -> ConnectorSyncReport {
    let error = format!("{error:#}");
    let warnings = persist_failed_connector_state(base, connector_id, provider, &error);
    ConnectorSyncReport {
        connector_id: connector_id.to_owned(),
        provider,
        enabled: true,
        error: Some(error),
        imported: 0,
        updated: 0,
        removed: 0,
        ignored: 0,
        auto_started: 0,
        auto_start_failed: 0,
        auto_started_tasks: Vec::new(),
        warnings,
        status: "failed".to_owned(),
    }
}

fn persist_failed_connector_state(
    base: &Utf8Path,
    connector_id: &str,
    provider: TrackerProvider,
    error: &str,
) -> Vec<String> {
    update_connector_state(base, connector_id, |state| {
        state.last_sync = Some(failed_last_sync(provider, error.to_owned()));
        state.warnings.clone()
    })
    .unwrap_or_else(|error| {
        vec![format!(
            "failed to persist connector failure state for '{connector_id}': {error:#}"
        )]
    })
}

fn finalize_tracker_sync(
    base: &Utf8Path,
    connector_id: &str,
    provider: TrackerProvider,
    result: Result<ConnectorSyncReport>,
) -> Result<ConnectorSyncReport> {
    let last_sync = match result.as_ref() {
        Ok(report) => successful_last_sync(provider, report),
        Err(error) => failed_last_sync(provider, format!("{error:#}")),
    };
    update_connector_state(base, connector_id, |state| {
        state.last_sync = Some(last_sync);
    })?;
    result
}

fn successful_last_sync(
    provider: TrackerProvider,
    report: &ConnectorSyncReport,
) -> TrackerLastSyncStatus {
    TrackerLastSyncStatus {
        synced_at: OffsetDateTime::now_utc(),
        provider,
        ok: true,
        error: None,
        imported: report.imported,
        updated: report.updated,
        removed: report.removed,
        auto_started: report.auto_started,
    }
}

fn failed_last_sync(provider: TrackerProvider, error: String) -> TrackerLastSyncStatus {
    TrackerLastSyncStatus {
        synced_at: OffsetDateTime::now_utc(),
        provider,
        ok: false,
        error: Some(error),
        imported: 0,
        updated: 0,
        removed: 0,
        auto_started: 0,
    }
}

fn ok_report(
    connector_id: &str,
    provider: TrackerProvider,
    stats: BacklogReconcileStats,
    auto_started_tasks: Vec<ConnectorAutoStartedTask>,
    auto_start_failed: usize,
    warnings: Vec<String>,
) -> ConnectorSyncReport {
    ConnectorSyncReport {
        connector_id: connector_id.to_owned(),
        provider,
        enabled: true,
        error: None,
        imported: stats.imported,
        updated: stats.updated,
        removed: stats.removed,
        ignored: stats.ignored,
        auto_started: auto_started_tasks.len(),
        auto_start_failed,
        auto_started_tasks,
        warnings,
        status: "ok".to_owned(),
    }
}

pub fn sync_linear_tracker(
    base: &Utf8Path,
    connector_id: &str,
    settings: &TrackerConnectorConfig,
    api: &dyn LinearApi,
) -> Result<ConnectorSyncReport> {
    if !settings.enabled {
        return Ok(disabled_report(
            connector_id.to_owned(),
            TrackerProvider::Linear,
        ));
    }
    let team_key = settings
        .team_id
        .as_deref()
        .or(settings.team.as_deref())
        .ok_or_else(|| {
            anyhow!("Linear tracker connector '{connector_id}' requires team or team_id")
        })?;
    sync_tracker_issues(
        base,
        connector_id,
        settings,
        None,
        TrackerClaimApiRefs {
            linear: Some(api),
            ..TrackerClaimApiRefs::default()
        },
        || {
            let team = api.team_by_key_or_id(team_key)?;
            api.list_open_issues(&team.id)?
                .iter()
                .map(|issue| linear_remote_issue(base, connector_id, issue))
                .collect()
        },
    )
}

pub fn sync_jira_tracker(
    base: &Utf8Path,
    connector_id: &str,
    settings: &TrackerConnectorConfig,
    api: &dyn JiraApi,
) -> Result<ConnectorSyncReport> {
    if !settings.enabled {
        return Ok(disabled_report(
            connector_id.to_owned(),
            TrackerProvider::Jira,
        ));
    }
    sync_tracker_issues(
        base,
        connector_id,
        settings,
        None,
        TrackerClaimApiRefs {
            jira: Some(api),
            ..TrackerClaimApiRefs::default()
        },
        || {
            let site_url = jira_site_url(settings, connector_id)?;
            api.search_issues(jira_sync_jql(settings, connector_id)?)?
                .iter()
                .map(|issue| jira_remote_issue(base, connector_id, site_url, issue))
                .collect()
        },
    )
}

pub(crate) fn sync_tracker_issues(
    base: &Utf8Path,
    connector_id: &str,
    settings: &TrackerConnectorConfig,
    repo: Option<&crate::github::GitHubRepo>,
    claim_apis: TrackerClaimApiRefs<'_>,
    fetch: impl FnOnce() -> Result<Vec<RemoteTrackerIssue>>,
) -> Result<ConnectorSyncReport> {
    let result = (|| {
        let backlog = TrackerBacklog::capture(base, connector_id, settings.provider, repo)?;
        let mut issues = fetch()?;
        let state = load_connector_state(base, connector_id)?;
        let stats = backlog.reconcile(&settings.default_workflow_id, &issues, &state)?;
        let mut warnings = state.warnings;
        if stats.deferred > 0 {
            warnings.push(format!(
                "Deferred {} new issues until the next sync because issue creation or import is in progress.",
                stats.deferred
            ));
            issues.retain(|issue| backlog.contains(issue));
        }
        let (auto_started_tasks, auto_start_failed) = auto_start_tracker_issues(
            base,
            connector_id,
            settings,
            repo,
            &issues,
            claim_apis,
            &mut warnings,
        )?;
        Ok(ok_report(
            connector_id,
            settings.provider,
            stats,
            auto_started_tasks,
            auto_start_failed,
            warnings,
        ))
    })();
    finalize_tracker_sync(base, connector_id, settings.provider, result)
}

fn tracker_start_limit(base: &Utf8Path) -> Result<usize> {
    Ok(effective_max_active_tasks(
        crate::github::read_tui_max_active_tasks(base)?,
    ))
}

#[test]
fn tracker_max_active_tasks_uses_scheduler_setting() {
    let (_temp, base) = crate::test_support::temp_utf8_dir();
    assert_eq!(
        tracker_start_limit(&base).unwrap(),
        crate::runtime_config::default_max_active_tasks()
    );
    let limit = crate::runtime_config::available_cpus();
    crate::runtime_config::tui_document::update_tasks(
        &base,
        serde_json::json!({"max_active":limit}),
    )
    .unwrap();
    assert_eq!(tracker_start_limit(&base).unwrap(), limit);
}

fn auto_start_tracker_issues(
    base: &Utf8Path,
    connector_id: &str,
    settings: &TrackerConnectorConfig,
    repo: Option<&crate::github::GitHubRepo>,
    issues: &[RemoteTrackerIssue],
    claim_apis: TrackerClaimApiRefs<'_>,
    warnings: &mut Vec<String>,
) -> Result<(Vec<ConnectorAutoStartedTask>, usize)> {
    let Some(auto_start_label) = settings.auto_start_label.as_deref() else {
        return Ok((Vec::new(), 0));
    };
    let max_starts = tracker_start_limit(base)?;
    let mut started_tasks = Vec::new();
    let mut failed = 0;
    let mut owned_non_backlog_remote_ids = BTreeSet::new();
    for_each_task(base, |metadata| {
        if metadata.status != crate::artifacts::TaskStatus::Backlog
            && let Some(remote_id) =
                task_connector_remote_id(&metadata, connector_id, settings.provider, repo)
        {
            owned_non_backlog_remote_ids.insert(remote_id);
        }
    })?;
    let state = load_connector_state(base, connector_id)?;
    for issue in issues {
        if started_tasks.len() >= max_starts {
            break;
        }
        let remote_id = &issue.source.remote_id;
        if state.ignored_remote_ids.contains(remote_id)
            || state.started_item_links.contains_key(remote_id)
            || owned_non_backlog_remote_ids.contains(remote_id)
            || !issue
                .source
                .original_labels
                .iter()
                .any(|label| label.eq_ignore_ascii_case(auto_start_label))
        {
            continue;
        }
        // Verify remote backlog eligibility outside state.lock so provider I/O never holds it.
        let verified_claim = match verify_tracker_issue_with_config(
            base,
            connector_id,
            settings,
            &issue.source,
            issue.github.as_ref(),
            claim_apis,
        ) {
            Ok(BacklogCheckOutcome::Eligible(verified)) => Some(*verified),
            Ok(BacklogCheckOutcome::Skipped { .. }) => None,
            Ok(BacklogCheckOutcome::Ineligible { .. }) => continue,
            Err(error) => {
                warnings.push(crate::log_redaction::redact_secrets(&format!(
                    "Skipped auto-start for {}: backlog verification failed: {error:#}",
                    issue.source.source_chip()
                )));
                continue;
            }
        };
        // Recheck and checkpoint each launch against current state, even on failure.
        let prepared_task_id = update_connector_state(base, connector_id, |state| {
            if state.ignored_remote_ids.contains(remote_id)
                || state.started_item_links.contains_key(remote_id)
            {
                return None;
            }
            let (task_id, failure) = match prepare_tracker_issue_run(
                base,
                connector_id,
                &settings.default_workflow_id,
                issue,
            ) {
                Ok(run) => {
                    let id = run.task_id;
                    started_tasks.push(run);
                    (Some(id), None)
                }
                Err(error) => {
                    failed += 1;
                    (None, Some(format!("{error:#}")))
                }
            };
            state.started_item_links.insert(
                remote_id.clone(),
                TrackerStartedTaskLink {
                    source: issue.source.clone(),
                    task_id,
                    started_at: OffsetDateTime::now_utc(),
                    failure,
                },
            );
            task_id
        })?;
        if let (Some(task_id), Some(verified)) = (prepared_task_id, verified_claim) {
            let claim_report =
                claim_verified_remote_issue_with_refs(base, task_id, verified, claim_apis);
            warnings.extend(claim_report.warnings);
        }
    }
    Ok((started_tasks, failed))
}

fn prepare_tracker_issue_run(
    base: &Utf8Path,
    connector_id: &str,
    workflow_id: &str,
    issue: &RemoteTrackerIssue,
) -> Result<ConnectorAutoStartedTask> {
    let input = WorkflowInput {
        user_prompt: issue.prompt.clone(),
        target: base.to_path_buf(),
        input: None,
        image_attachments: Vec::new(),
    };
    let mut options = TaskOptions::default()
        .with_labels(issue.source.labels.clone())
        .with_tracker_source(issue.source.clone());
    if let Some(github) = &issue.github {
        options = options.with_github_source(github.clone());
    }
    let (outcome, _) = crate::launch_manifest::prepare_triggered_workflow_launch(
        base,
        workflow_id,
        input,
        1,
        options,
    )?;
    Ok(ConnectorAutoStartedTask {
        task_id: outcome.task_id,
        task_dir: outcome.task_dir,
        workflow_id: workflow_id.to_owned(),
        prompt: issue.prompt.clone(),
        connector_id: connector_id.to_owned(),
    })
}
