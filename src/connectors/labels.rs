use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, anyhow};
use camino::Utf8Path;

use crate::github::infer_repo_from_origin;
use crate::labels::sanitize_label_description;
use crate::runtime_config::tui_document::{
    self, ColorValue, DEFAULT_LABEL_DEFINITIONS, LabelUpdateResult, ValidatedLabelDefinition,
    label_definitions_to_json,
};

use super::claim::{TrackerClaimApiRefs, TrackerClaimClients};
use super::config::{ConnectorConfig, ResolvedTrackerConnector, TrackerProvider};
use super::jira::{jira_site_url, jira_sync_jql};
use super::source::{parse_hex_rgb, sanitize_tracker_label_strict};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemoteTrackerLabel {
    pub(crate) name: String,
    pub(crate) color: Option<String>,
    pub(crate) description: Option<String>,
    pub(crate) team_scoped: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LabelSyncOutcome {
    SkippedNoDefaultTracker,
    SkippedEmptyRemote,
    SkippedConcurrentEdit,
    Synced {
        connector_id: String,
        provider: TrackerProvider,
        labels: Vec<ValidatedLabelDefinition>,
        changed: bool,
    },
}

pub(crate) fn sync_default_tracker_label_definitions(
    base: &Utf8Path,
    clients: &TrackerClaimClients,
) -> Result<LabelSyncOutcome> {
    sync_default_tracker_label_definitions_with_refs(base, clients.as_refs())
}

pub(crate) fn sync_default_tracker_label_definitions_with_refs(
    base: &Utf8Path,
    clients: TrackerClaimApiRefs<'_>,
) -> Result<LabelSyncOutcome> {
    let (existing_doc, expected_raw_labels) = tui_document::read_raw_labels_snapshot(base)?;
    let connector_wire = existing_doc
        .as_ref()
        .map(|doc| doc.connectors.clone())
        .unwrap_or_default();
    let connector_config = ConnectorConfig::from(connector_wire).normalized()?;
    let Some(tracker) = connector_config
        .default_tracker_config()
        .filter(|tracker| tracker.config.enabled)
    else {
        return Ok(LabelSyncOutcome::SkippedNoDefaultTracker);
    };

    let remote_labels = fetch_remote_tracker_labels(base, &tracker, clients)?;
    let existing_labels = existing_doc
        .as_ref()
        .and_then(|doc| doc.labels.as_deref())
        .unwrap_or(&[]);
    let labels = normalize_remote_tracker_labels(&tracker, remote_labels, existing_labels);
    if labels.is_empty() {
        return Ok(LabelSyncOutcome::SkippedEmptyRemote);
    }

    let json_labels = label_definitions_to_json(&labels);
    match tui_document::update_labels_if_unchanged(base, expected_raw_labels.as_ref(), json_labels)?
    {
        LabelUpdateResult::SkippedConcurrentEdit => Ok(LabelSyncOutcome::SkippedConcurrentEdit),
        LabelUpdateResult::Updated => Ok(LabelSyncOutcome::Synced {
            connector_id: tracker.id,
            provider: tracker.config.provider,
            labels,
            changed: true,
        }),
        LabelUpdateResult::Unchanged => Ok(LabelSyncOutcome::Synced {
            connector_id: tracker.id,
            provider: tracker.config.provider,
            labels,
            changed: false,
        }),
    }
}

fn fetch_remote_tracker_labels(
    base: &Utf8Path,
    tracker: &ResolvedTrackerConnector,
    clients: TrackerClaimApiRefs<'_>,
) -> Result<Vec<RemoteTrackerLabel>> {
    match tracker.config.provider {
        TrackerProvider::GitHub => {
            let repo = match &tracker.config.repo {
                Some(repo) => repo.clone(),
                None => infer_repo_from_origin(base)?,
            };
            let api = clients.github_api()?;
            let raw = api.as_api().list_repository_labels(&repo)?;
            Ok(raw
                .into_iter()
                .map(|label| RemoteTrackerLabel {
                    name: label.name,
                    color: label.color,
                    description: label.description,
                    team_scoped: true,
                })
                .collect())
        }
        TrackerProvider::Linear => {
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
            let api = clients.linear_api()?;
            let api = api.as_api();
            let team = api.team_by_key_or_id(team_key)?;
            let raw = api.list_issue_labels(&team.id)?;
            Ok(raw
                .into_iter()
                .filter(|label| !label.is_group)
                .map(|label| RemoteTrackerLabel {
                    name: label.name,
                    color: label.color,
                    description: label.description,
                    team_scoped: label.team_id.is_some(),
                })
                .collect())
        }
        TrackerProvider::Jira => {
            let site_url = jira_site_url(&tracker.config, &tracker.id)?;
            let sync_jql = jira_sync_jql(&tracker.config, &tracker.id)?;
            let api = clients.jira_api(base, site_url)?;
            let issues = api.as_api().search_issues(sync_jql)?;
            let mut seen = BTreeSet::new();
            let mut labels = Vec::new();
            for issue in issues {
                for raw_label in issue.fields.labels {
                    if raw_label.chars().any(char::is_control) {
                        continue;
                    }
                    let trimmed = raw_label.trim();
                    if !trimmed.is_empty() && seen.insert(trimmed.to_lowercase()) {
                        labels.push(RemoteTrackerLabel {
                            name: trimmed.to_owned(),
                            color: None,
                            description: None,
                            team_scoped: true,
                        });
                    }
                }
            }
            Ok(labels)
        }
    }
}

struct NormalizedCandidate {
    team_scoped: bool,
    exact_match: bool,
    definition: ValidatedLabelDefinition,
}

fn normalize_remote_tracker_labels(
    tracker: &ResolvedTrackerConnector,
    remote_labels: Vec<RemoteTrackerLabel>,
    existing_labels: &[ValidatedLabelDefinition],
) -> Vec<ValidatedLabelDefinition> {
    let excluded = workflow_control_label_keys(tracker);
    let mut by_key: BTreeMap<String, NormalizedCandidate> = BTreeMap::new();

    for raw in remote_labels {
        if raw.name.chars().any(char::is_control) {
            continue;
        }
        let raw_trimmed = raw.name.trim();
        if raw_trimmed.is_empty() || excluded.contains(&raw_trimmed.to_lowercase()) {
            continue;
        }
        let Some(sanitized) = sanitize_tracker_label_strict(raw_trimmed) else {
            continue;
        };
        let key = sanitized.to_ascii_lowercase();
        if excluded.contains(&key) {
            continue;
        }

        let exact_match = raw_trimmed.eq_ignore_ascii_case(&sanitized);
        let candidate_priority = (raw.team_scoped, exact_match);
        if let Some(existing) = by_key.get(&key)
            && candidate_priority <= (existing.team_scoped, existing.exact_match)
        {
            continue;
        }

        let remote_name = (raw_trimmed != sanitized).then(|| raw_trimmed.to_owned());
        let description = raw
            .description
            .as_deref()
            .and_then(sanitize_label_description);
        let color = resolve_synced_label_color(raw.color.as_deref(), &sanitized, existing_labels);

        by_key.insert(
            key,
            NormalizedCandidate {
                team_scoped: raw.team_scoped,
                exact_match,
                definition: ValidatedLabelDefinition {
                    name: sanitized,
                    color,
                    remote_name,
                    description,
                },
            },
        );
    }

    let mut definitions: Vec<ValidatedLabelDefinition> = by_key
        .into_values()
        .map(|candidate| candidate.definition)
        .collect();
    definitions.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    definitions
}

fn workflow_control_label_keys(tracker: &ResolvedTrackerConnector) -> BTreeSet<String> {
    let mut excluded = BTreeSet::new();
    for control in [
        tracker.config.auto_start_label.as_deref(),
        tracker.config.backlog_label.as_deref(),
        tracker.config.in_progress_label.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        let trimmed = control.trim();
        if !trimmed.is_empty() {
            excluded.insert(trimmed.to_lowercase());
            if let Some(sanitized) = sanitize_tracker_label_strict(trimmed) {
                excluded.insert(sanitized.to_ascii_lowercase());
            }
        }
    }
    excluded
}

fn resolve_synced_label_color(
    raw_hex: Option<&str>,
    name: &str,
    existing_labels: &[ValidatedLabelDefinition],
) -> ColorValue {
    if let Some((r, g, b)) = raw_hex.and_then(parse_hex_rgb) {
        return ColorValue::Rgb(r, g, b);
    }
    if let Some(existing) = existing_labels
        .iter()
        .find(|label| label.name.eq_ignore_ascii_case(name))
    {
        return existing.color;
    }
    if let Some((_, default_color)) = DEFAULT_LABEL_DEFINITIONS
        .iter()
        .find(|(default_name, _)| default_name.eq_ignore_ascii_case(name))
    {
        return *default_color;
    }
    ColorValue::Gray
}

pub(crate) fn resolve_remote_label_names(base: &Utf8Path, labels: &[String]) -> Vec<String> {
    let definitions = tui_document::read_strict(base)
        .ok()
        .flatten()
        .and_then(|doc| doc.labels)
        .unwrap_or_default();
    resolve_remote_label_names_with_definitions(&definitions, labels)
}

fn resolve_remote_label_names_with_definitions(
    definitions: &[ValidatedLabelDefinition],
    labels: &[String],
) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut resolved = Vec::new();
    for raw in labels {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mapped = definitions
            .iter()
            .find(|definition| definition.name.eq_ignore_ascii_case(trimmed))
            .map(|definition| {
                definition
                    .remote_name
                    .as_deref()
                    .unwrap_or(definition.name.as_str())
            })
            .unwrap_or(trimmed);
        if seen.insert(mapped.to_lowercase()) {
            resolved.push(mapped.to_owned());
        }
    }
    resolved
}
