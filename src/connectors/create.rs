use anyhow::{Result, anyhow};
use camino::Utf8Path;
use time::OffsetDateTime;
use uuid::Uuid;

use super::backlog::{ConnectorBacklogItem, load_backlog_for_sync, save_backlog_for_sync};
use super::config::{ResolvedTrackerConnector, TrackerProvider, load_connector_config};
use super::jira::{
    JiraApi, RestJiraClient, jira_create_issue_request, jira_issue_source, jira_site_url,
};
use super::linear::{
    CreateLinearIssueRequest, LinearApi, RestLinearClient, linear_issue_source,
    resolve_linear_create_label_ids,
};
use super::source::{TrackerIssueLink, TrackerItemSource};
use super::state::{load_connector_state, save_connector_state};

pub fn create_default_tracker_item_from_backlog_item(
    base: &Utf8Path,
    backlog_id: Uuid,
) -> Result<TrackerIssueLink> {
    let config = load_connector_config(base)?;
    let tracker = config
        .default_tracker_config()
        .ok_or_else(|| anyhow!("no default tracker connector is configured"))?;
    create_tracker_item_from_backlog_item(base, backlog_id, &tracker)
}

pub fn create_tracker_item_from_backlog_item(
    base: &Utf8Path,
    backlog_id: Uuid,
    tracker: &ResolvedTrackerConnector,
) -> Result<TrackerIssueLink> {
    if let Some(source) = load_backlog_for_sync(base)?
        .into_iter()
        .find(|item| item.id == backlog_id)
        .and_then(|item| item.tracker_source())
    {
        return Ok(tracker_issue_link_from_source(source, Vec::new()));
    }
    match tracker.config.provider {
        TrackerProvider::GitHub => {
            let client = crate::github::RestGitHubClient::from_env()?;
            let link = crate::github::create_issue_from_backlog_item_with_tracker(
                base,
                backlog_id,
                &tracker.id,
                &tracker.config,
                &client,
            )?;
            Ok(TrackerIssueLink {
                provider: TrackerProvider::GitHub,
                remote_id: link.issue_id.to_string(),
                remote_key: link.issue_number.to_string(),
                url: link.issue_url,
                linked_at: link.linked_at,
                warnings: Vec::new(),
            })
        }
        TrackerProvider::Linear => {
            let client = RestLinearClient::from_env()?;
            create_linear_issue_from_backlog_item(base, backlog_id, tracker, &client)
        }
        TrackerProvider::Jira => {
            let client =
                RestJiraClient::from_env(base, jira_site_url(&tracker.config, &tracker.id)?)?;
            create_jira_issue_from_backlog_item(base, backlog_id, tracker, &client)
        }
    }
}

pub fn create_linear_issue_from_backlog_item(
    base: &Utf8Path,
    backlog_id: Uuid,
    tracker: &ResolvedTrackerConnector,
    api: &dyn LinearApi,
) -> Result<TrackerIssueLink> {
    create_provider_issue_from_backlog_item(base, backlog_id, tracker, |item| {
        let team_key = tracker
            .config
            .team_id
            .as_deref()
            .or(tracker.config.team.as_deref())
            .ok_or_else(|| {
                anyhow!(
                    "Linear tracker connector '{}' requires team or team_id",
                    tracker.id
                )
            })?;
        let team = api.team_by_key_or_id(team_key)?;
        let (label_ids, warnings) =
            resolve_linear_create_label_ids(api, &team.id, &tracker.config.create_labels())?;
        let issue = api.create_issue(&CreateLinearIssueRequest {
            team_id: team.id,
            title: item.title.clone(),
            description: item.prompt.clone(),
            label_ids,
        })?;
        Ok((linear_issue_source(&tracker.id, &issue)?, warnings))
    })
}

pub fn create_jira_issue_from_backlog_item(
    base: &Utf8Path,
    backlog_id: Uuid,
    tracker: &ResolvedTrackerConnector,
    api: &dyn JiraApi,
) -> Result<TrackerIssueLink> {
    create_provider_issue_from_backlog_item(base, backlog_id, tracker, |item| {
        let site_url = jira_site_url(&tracker.config, &tracker.id)?;
        let request = jira_create_issue_request(item, &tracker.config, &tracker.id)?;
        let issue = api.create_issue(&request)?;
        Ok((
            jira_issue_source(&tracker.id, site_url, &issue)?,
            Vec::new(),
        ))
    })
}

fn tracker_issue_link_from_source(
    source: TrackerItemSource,
    warnings: Vec<String>,
) -> TrackerIssueLink {
    TrackerIssueLink {
        provider: source.provider,
        remote_id: source.remote_id,
        remote_key: source.remote_key,
        url: source.url,
        linked_at: OffsetDateTime::now_utc(),
        warnings,
    }
}

fn create_provider_issue_from_backlog_item(
    base: &Utf8Path,
    backlog_id: Uuid,
    tracker: &ResolvedTrackerConnector,
    create_issue: impl FnOnce(&ConnectorBacklogItem) -> Result<(TrackerItemSource, Vec<String>)>,
) -> Result<TrackerIssueLink> {
    let mut items = load_backlog_for_sync(base)?;
    let item = items
        .iter_mut()
        .find(|item| item.id == backlog_id)
        .ok_or_else(|| anyhow!("backlog item {backlog_id} was not found"))?;
    if let Some(source) = item.tracker_source() {
        return Ok(tracker_issue_link_from_source(source, Vec::new()));
    }

    let (source, warnings) = create_issue(item)?;
    item.labels = source.labels.clone();
    item.source = Some(source.clone());
    save_backlog_for_sync(base, items)?;

    let link = tracker_issue_link_from_source(source, warnings.clone());
    let mut state = load_connector_state(base, &tracker.id)?;
    state.created_item_links.insert(backlog_id, link.clone());
    state.warnings.extend(warnings);
    save_connector_state(base, &tracker.id, &state)?;
    Ok(link)
}
