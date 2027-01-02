use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, anyhow};
use camino::Utf8Path;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::artifacts::{
    ArtifactStore, PlanLabeling, TaskKind, TaskMetadata, TaskStatus, TaskTrackerPlanSync, task_root,
};
use crate::github::{
    CreateGitHubIssueRequest, GitHubLabel, GitHubTaskSource, github_tracker_item_source,
    infer_repo_from_origin, issue_source,
};
use crate::log_redaction::redact_secrets;

use super::backlog::{
    ConnectorBacklogItem, begin_issue_creation, link_created_issue, load_backlog_item,
};
use super::claim::{
    CreatedClaimTarget, TrackerClaimApiRefs, TrackerClaimClients, TrackerClaimReport,
    build_verified_claim_for_created_issue, claim_verified_remote_issue_with_refs, jira_issue_ref,
    resolve_github_issue_target,
};
use super::config::{
    ResolvedTrackerConnector, TrackerConnectorConfig, TrackerProvider, load_connector_config,
};
use super::jira::{
    JiraApi, RestJiraClient, jira_create_issue_request_with_content, jira_issue_source,
    jira_site_url,
};
use super::labels::resolve_remote_label_names;
use super::linear::{
    CreateLinearIssueRequest, LinearApi, RestLinearClient, UpdateLinearIssueRequest,
    linear_issue_source, resolve_linear_create_label_ids, resolve_linear_labels,
};
use super::plan_sync::{
    approved_plan_snapshot, compose_plan_sync_payload, fallback_local_issue_title,
    sync_approved_plan_to_remote_tracker_with_refs,
};
use super::source::{
    TrackerIssueLink, TrackerItemSource, TrackerStartedTaskLink, sanitize_tracker_label,
    sanitize_tracker_labels, sanitize_tracker_labels_with_colors,
};
use super::state::update_connector_state;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalTrackerIssueContent {
    pub title: String,
    pub body: String,
    pub extra_labels: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct InitialPlanSyncInfo {
    step_id: String,
    sequence: u32,
    content_digest: String,
    derived_title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PreparedLocalTrackerIssueContent {
    content: LocalTrackerIssueContent,
    body_is_markdown: bool,
    initial_plan_sync: Option<InitialPlanSyncInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalTrackerCreateOutcome {
    Skipped,
    AlreadyLinked {
        source: TrackerItemSource,
        warnings: Vec<String>,
    },
    Created {
        source: TrackerItemSource,
        claim: Option<TrackerClaimReport>,
        warnings: Vec<String>,
    },
}

impl LocalTrackerCreateOutcome {
    pub fn redacted_warnings(&self) -> Vec<String> {
        let mut all = Vec::new();
        match self {
            Self::Skipped => {}
            Self::AlreadyLinked { warnings, .. } => {
                all.extend(warnings.iter().map(|warning| redact_secrets(warning)));
            }
            Self::Created {
                claim, warnings, ..
            } => {
                all.extend(warnings.iter().map(|warning| redact_secrets(warning)));
                if let Some(report) = claim {
                    all.extend(
                        report
                            .warnings
                            .iter()
                            .map(|warning| redact_secrets(warning)),
                    );
                }
            }
        }
        all
    }
}

fn status_is_actively_running(status: TaskStatus) -> bool {
    matches!(
        status,
        TaskStatus::Queued
            | TaskStatus::WaitingForDependencies
            | TaskStatus::Running
            | TaskStatus::WaitingForUser
    )
}

pub fn task_eligible_for_auto_tracker_creation(metadata: &TaskMetadata) -> bool {
    metadata.workflow_id == crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
        && metadata.kind == TaskKind::Workflow
        && metadata.tracker_source.is_none()
        && metadata.github_source.is_none()
        && metadata.parent_subtask.is_none()
        && metadata
            .runtime_options
            .as_ref()
            .is_none_or(|options| !options.skip_tracker_creation && options.diagnostic.is_none())
}

pub fn local_tracker_issue_content(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
) -> LocalTrackerIssueContent {
    prepare_local_tracker_issue_content(store, metadata, TrackerProvider::GitHub).content
}

fn prepared_plan_issue_content(
    metadata: &TaskMetadata,
    provider: TrackerProvider,
    step_id: String,
    sequence: u32,
    difficulty_markdown: Option<&str>,
    plan_markdown: &str,
) -> PreparedLocalTrackerIssueContent {
    let composed = compose_plan_sync_payload(
        provider,
        true,
        &metadata.prompt,
        difficulty_markdown,
        plan_markdown,
    );
    let title = composed
        .derived_title
        .clone()
        .unwrap_or_else(|| fallback_local_issue_title(metadata, provider));
    PreparedLocalTrackerIssueContent {
        content: LocalTrackerIssueContent {
            title,
            body: composed.body,
            extra_labels: metadata.labels.clone(),
        },
        body_is_markdown: true,
        initial_plan_sync: Some(InitialPlanSyncInfo {
            step_id,
            sequence,
            content_digest: composed.content_digest,
            derived_title: composed.derived_title,
        }),
    }
}

fn prepare_local_tracker_issue_content(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    provider: TrackerProvider,
) -> PreparedLocalTrackerIssueContent {
    if let Some(snapshot) = approved_plan_snapshot(store, metadata) {
        return prepared_plan_issue_content(
            metadata,
            provider,
            snapshot.step_id,
            snapshot.sequence,
            snapshot.difficulty_markdown.as_deref(),
            &snapshot.plan_markdown,
        );
    }

    let imported_plan = metadata
        .latest_step_execution("plan")
        .filter(|execution| execution.interactive_import)
        .and_then(|execution| {
            let path = store.root().join(&execution.execution_dir).join("plan.md");
            std::fs::read_to_string(&path)
                .ok()
                .filter(|plan| !plan.trim().is_empty())
                .map(|plan| (execution.sequence, plan))
        });
    if let Some((sequence, plan)) = imported_plan {
        return prepared_plan_issue_content(
            metadata,
            provider,
            "plan".to_owned(),
            sequence,
            None,
            &plan,
        );
    }

    PreparedLocalTrackerIssueContent {
        content: LocalTrackerIssueContent {
            title: metadata.title.clone(),
            body: metadata.prompt.clone(),
            extra_labels: metadata.labels.clone(),
        },
        body_is_markdown: false,
        initial_plan_sync: None,
    }
}

pub(crate) fn compose_create_labels(
    tracker: &TrackerConnectorConfig,
    extra_labels: &[String],
    include_github_backlog_label: bool,
) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut labels = Vec::new();
    let mut push = |raw: &str| {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_lowercase()) {
            labels.push(trimmed.to_owned());
        }
    };
    for label in tracker.create_labels() {
        push(&label);
    }
    for label in extra_labels {
        push(label);
    }
    if tracker.provider == TrackerProvider::GitHub
        && include_github_backlog_label
        && let Some(backlog_label) = tracker.backlog_label.as_deref()
    {
        push(backlog_label);
    }
    labels
}

pub(crate) fn merge_labels_case_insensitively(target: &mut Vec<String>, extra: &[String]) {
    let mut seen: BTreeSet<String> = target.iter().map(|label| label.to_lowercase()).collect();
    for raw in extra {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if seen.insert(trimmed.to_lowercase()) {
            target.push(trimmed.to_owned());
        }
    }
}

pub fn create_tracker_issue_for_local_task(
    base: &Utf8Path,
    task_id: Uuid,
    clients: &TrackerClaimClients,
) -> Result<LocalTrackerCreateOutcome> {
    create_tracker_issue_for_local_task_with_refs(base, task_id, clients.as_refs())
}

pub(crate) fn create_tracker_issue_for_local_task_with_refs(
    base: &Utf8Path,
    task_id: Uuid,
    clients: TrackerClaimApiRefs<'_>,
) -> Result<LocalTrackerCreateOutcome> {
    if !task_root(base, task_id).try_exists()? {
        return Ok(LocalTrackerCreateOutcome::Skipped);
    }
    let store = ArtifactStore::find_from(base, task_id)?;
    let metadata = store.read_metadata()?;
    if let Some(source) = metadata.tracker_source() {
        return Ok(LocalTrackerCreateOutcome::AlreadyLinked {
            source,
            warnings: Vec::new(),
        });
    }
    if !task_eligible_for_auto_tracker_creation(&metadata) {
        return Ok(LocalTrackerCreateOutcome::Skipped);
    }
    let config = match load_connector_config(base) {
        Ok(config) => config,
        Err(error) => {
            let warning = redact_secrets(&format!(
                "Failed to load connector configuration for local task tracker creation: {error:#}"
            ));
            let _ = store.append_history_event("tracker_issue_create_failed", &warning, None);
            return Err(anyhow!(warning));
        }
    };
    let Some(tracker) = config.auto_create_tracker_config() else {
        return Ok(LocalTrackerCreateOutcome::Skipped);
    };

    let include_github_backlog_label =
        matches!(metadata.status, TaskStatus::Backlog | TaskStatus::Blocked);
    let prepared = prepare_local_tracker_issue_content(&store, &metadata, tracker.config.provider);
    let resolved_extra_labels = resolve_remote_label_names(base, &prepared.content.extra_labels);
    let create_labels = compose_create_labels(
        &tracker.config,
        &resolved_extra_labels,
        include_github_backlog_label,
    );

    let creation_lock = match begin_issue_creation(base, &tracker.id) {
        Ok(lock) => lock,
        Err(error) => {
            return Err(record_local_tracker_creation_failure(
                base,
                &tracker.id,
                &store,
                &error,
            ));
        }
    };

    let created = match create_remote_issue_for_content(
        base,
        &tracker,
        &prepared.content,
        prepared.body_is_markdown,
        &create_labels,
        clients,
    ) {
        Ok(created) => created,
        Err(error) => {
            drop(creation_lock);
            return Err(record_local_tracker_creation_failure(
                base,
                &tracker.id,
                &store,
                &error,
            ));
        }
    };

    let CreatedRemoteIssue {
        target: created_target,
        source,
        github: github_source,
        mut warnings,
    } = created;

    let mut already_linked_concurrently = false;
    let mut concurrent_existing_source = None;
    let mut linked_status = metadata.status;
    let mut late_plan_labels = Vec::new();
    let mut has_late_approved_plan = false;
    let link_result = store.mutate_current_metadata(|current| {
        if current.tracker_source.is_some() || current.github_source.is_some() {
            already_linked_concurrently = true;
            concurrent_existing_source = current.tracker_source().or_else(|| {
                current
                    .github_source
                    .as_ref()
                    .map(|gh| TrackerItemSource::from_github_task_source(None, gh))
            });
            return Ok(false);
        }
        current.tracker_source = Some(source.clone());
        current.github_source.clone_from(&github_source);
        if let Some(info) = &prepared.initial_plan_sync {
            current.tracker_plan_sync = Some(TaskTrackerPlanSync {
                connector_id: tracker.id.clone(),
                provider: source.provider,
                remote_id: source.remote_id.clone(),
                remote_key: source.remote_key.clone(),
                synced_step_id: info.step_id.clone(),
                synced_sequence: info.sequence,
                content_digest: info.content_digest.clone(),
                synced_title: info.derived_title.clone(),
                comment_id: None,
                comment_url: None,
                synced_at: OffsetDateTime::now_utc(),
            });
        }
        if let Some(options) = current.runtime_options.as_mut() {
            *options = options.clone().with_tracker_source(source.clone());
            if let Some(github) = github_source.clone() {
                *options = options.clone().with_github_source(github);
            }
        }
        merge_labels_case_insensitively(&mut current.labels, &source.labels);
        linked_status = current.status;
        if let Some(PlanLabeling::Labeled { labels }) = current
            .latest_step_execution("plan")
            .and_then(|execution| execution.labeling.as_ref())
        {
            late_plan_labels = labels.clone();
        }
        if let Some(late_snapshot) = approved_plan_snapshot(&store, current) {
            let late_payload = compose_plan_sync_payload(
                source.provider,
                true,
                &current.prompt,
                late_snapshot.difficulty_markdown.as_deref(),
                &late_snapshot.plan_markdown,
            );
            let already_embedded = current.tracker_plan_sync.as_ref().is_some_and(|sync| {
                sync.synced_step_id == late_snapshot.step_id
                    && sync.synced_sequence == late_snapshot.sequence
                    && sync.content_digest == late_payload.content_digest
            });
            if !already_embedded {
                has_late_approved_plan = true;
            }
        }
        current.touch();
        Ok(true)
    });
    drop(creation_lock);

    if let Err(error) = link_result {
        let removed_mid_create = !task_root(base, task_id).try_exists().unwrap_or(false);
        if removed_mid_create {
            let warning = redact_secrets(&format!(
                "Created {} issue {} ({}) but local task {task_id} was removed before linking; ignoring remote id so sync will not re-import it.",
                source.provider.id(),
                source.remote_key,
                source.url
            ));
            let _ = update_connector_state(base, &tracker.id, |state| {
                state.ignored_remote_ids.insert(source.remote_id.clone());
                state.warnings.push(warning.clone());
            });
            return Err(anyhow!(warning));
        }
        return Err(record_local_tracker_creation_failure(
            base,
            &tracker.id,
            &store,
            &error.context(format!(
                "created {} issue {} ({}) but failed to link local task {task_id}",
                source.provider.id(),
                source.remote_key,
                source.url
            )),
        ));
    }

    for warning in &mut warnings {
        *warning = redact_secrets(warning);
    }

    if already_linked_concurrently {
        let warning = redact_secrets(&format!(
            "Created {} issue {} ({}) but task {task_id} was already linked concurrently.",
            source.provider.id(),
            source.remote_key,
            source.url
        ));
        warnings.push(warning.clone());
        let _ = store.append_history_event("tracker_issue_created", &warning, None);
        let _ = update_connector_state(base, &tracker.id, |state| {
            state.warnings.push(warning);
        });
        return Ok(LocalTrackerCreateOutcome::AlreadyLinked {
            source: concurrent_existing_source.unwrap_or(source),
            warnings,
        });
    }

    let link = tracker_issue_link_from_source(source.clone(), warnings.clone());
    let record_started = !matches!(linked_status, TaskStatus::Backlog);
    if let Err(error) = update_connector_state(base, &tracker.id, |state| {
        state.created_item_links.insert(task_id, link.clone());
        if record_started {
            state.started_item_links.insert(
                source.remote_id.clone(),
                TrackerStartedTaskLink {
                    source: source.clone(),
                    task_id: Some(task_id),
                    started_at: OffsetDateTime::now_utc(),
                    failure: None,
                },
            );
        }
        state.warnings.extend_from_slice(&link.warnings);
    }) {
        warnings.push(redact_secrets(&format!(
            "Failed to persist tracker issue state for connector '{}': {error:#}",
            tracker.id
        )));
    }

    let created_message = redact_secrets(&format!(
        "Created {} issue {} ({})",
        source.provider.id(),
        source.remote_key,
        source.url
    ));
    if let Err(error) = store.append_history_event("tracker_issue_created", &created_message, None)
    {
        warnings.push(redact_secrets(&format!(
            "Failed to append tracker creation history event: {error:#}"
        )));
    }

    let claim_immediately =
        tracker.config.claim_on_start && status_is_actively_running(linked_status);
    let claim = if claim_immediately {
        match build_verified_claim_for_created_issue(
            base,
            &tracker.id,
            &tracker.config,
            &source,
            created_target,
            clients,
        ) {
            Ok(verified) => Some(claim_verified_remote_issue_with_refs(
                base, task_id, verified, clients,
            )),
            Err(error) => {
                let warning = redact_secrets(&format!(
                    "Failed to claim newly created {}: {error:#}",
                    source.source_chip()
                ));
                warnings.push(warning.clone());
                let _ = store.append_history_event("tracker_claim", &warning, None);
                let _ = update_connector_state(base, &tracker.id, |state| {
                    state.warnings.push(warning);
                });
                None
            }
        }
    } else {
        None
    };

    if !late_plan_labels.is_empty() {
        let sync_warnings = sync_applied_labels_to_remote_tracker_with_refs(
            base,
            task_id,
            &late_plan_labels,
            clients,
        );
        warnings.extend(sync_warnings);
    }

    if has_late_approved_plan {
        let sync_warnings = sync_approved_plan_to_remote_tracker_with_refs(base, task_id, clients);
        warnings.extend(sync_warnings);
    }

    let final_source = store
        .read_metadata()
        .ok()
        .and_then(|meta| meta.tracker_source)
        .unwrap_or(source);

    Ok(LocalTrackerCreateOutcome::Created {
        source: final_source,
        claim,
        warnings,
    })
}

pub fn sync_applied_labels_to_remote_tracker(
    base: &Utf8Path,
    task_id: Uuid,
    labels: &[String],
    clients: &TrackerClaimClients,
) -> Vec<String> {
    sync_applied_labels_to_remote_tracker_with_refs(base, task_id, labels, clients.as_refs())
}

pub(crate) fn sync_applied_labels_to_remote_tracker_with_refs(
    base: &Utf8Path,
    task_id: Uuid,
    labels: &[String],
    clients: TrackerClaimApiRefs<'_>,
) -> Vec<String> {
    if labels.is_empty() {
        return Vec::new();
    }
    let store = match ArtifactStore::find_from(base, task_id) {
        Ok(store) => store,
        Err(_) => return Vec::new(),
    };
    let metadata = match store.read_metadata() {
        Ok(metadata) => metadata,
        Err(_) => return Vec::new(),
    };
    let Some(source) = metadata.tracker_source() else {
        return Vec::new();
    };
    let connector_id = source.connector_state_id();
    let config = match load_connector_config(base) {
        Ok(config) => config,
        Err(error) => {
            return record_label_sync_warnings(
                base,
                &connector_id,
                &store,
                vec![format!(
                    "Failed to load connector config while syncing labels for {}: {error:#}",
                    source.source_chip()
                )],
            );
        }
    };
    let Some(tracker) = config.trackers.get(&connector_id) else {
        return Vec::new();
    };
    if !tracker.enabled || tracker.provider != source.provider {
        return Vec::new();
    }

    let mut seen_existing: BTreeSet<String> = source
        .original_labels
        .iter()
        .map(|label| label.trim().to_lowercase())
        .collect();
    let remote_labels = resolve_remote_label_names(base, labels);
    let mut delta = Vec::new();
    for raw in &remote_labels {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && seen_existing.insert(trimmed.to_lowercase()) {
            delta.push(trimmed.to_owned());
        }
    }
    if delta.is_empty() {
        return Vec::new();
    }

    let mut warnings = Vec::new();
    let mut pushed_original_labels: Vec<String> = Vec::new();
    let mut returned_github_labels: Vec<GitHubLabel> = Vec::new();

    match source.provider {
        TrackerProvider::GitHub => {
            let result = (|| -> Result<Vec<GitHubLabel>> {
                let (repo, issue_number) = resolve_github_issue_target(
                    base,
                    tracker,
                    &source,
                    metadata.github_source.as_ref(),
                )?;
                let api = clients.github_api()?;
                crate::github::ensure_github_labels_with_configured_colors(
                    base,
                    api.as_api(),
                    &repo,
                    &delta,
                );
                api.as_api().add_issue_labels(&repo, issue_number, &delta)
            })();
            match result {
                Ok(updated_labels) => {
                    returned_github_labels = updated_labels;
                    pushed_original_labels.clone_from(&delta);
                }
                Err(error) => {
                    warnings.push(format!(
                        "Failed to sync labels to {}: {error:#}",
                        source.source_chip()
                    ));
                }
            }
        }
        TrackerProvider::Linear => {
            let result = (|| -> Result<(Vec<String>, Vec<String>)> {
                let api = clients.linear_api()?;
                let api = api.as_api();
                let team_id = match tracker.team_id.as_deref().or(tracker.team.as_deref()) {
                    Some(team_key) => api.team_by_key_or_id(team_key)?.id,
                    None => api
                        .get_issue(&source.remote_id)?
                        .team_id
                        .ok_or_else(|| {
                            anyhow!(
                                "Linear connector '{connector_id}' has no team configured for label sync"
                            )
                        })?,
                };
                let (label_ids, resolved_names, resolve_warnings) =
                    resolve_linear_labels(api, &team_id, &delta)?;
                if label_ids.is_empty() {
                    return Ok((Vec::new(), resolve_warnings));
                }
                let updated = api.update_issue(&UpdateLinearIssueRequest {
                    issue_id: source.remote_id.clone(),
                    state_id: None,
                    assignee_id: None,
                    added_label_ids: label_ids,
                    ..Default::default()
                })?;
                let mut synced: Vec<String> =
                    updated.labels.into_iter().map(|label| label.name).collect();
                merge_labels_case_insensitively(&mut synced, &resolved_names);
                Ok((synced, resolve_warnings))
            })();
            match result {
                Ok((synced, resolve_warnings)) => {
                    warnings.extend(resolve_warnings);
                    pushed_original_labels = synced;
                }
                Err(error) => {
                    warnings.push(format!(
                        "Failed to sync labels to {}: {error:#}",
                        source.source_chip()
                    ));
                }
            }
        }
        TrackerProvider::Jira => {
            let result = (|| -> Result<()> {
                let site_url = jira_site_url(tracker, &connector_id)?;
                let issue_ref = jira_issue_ref(&source)?;
                let api = clients.jira_api(base, site_url)?;
                api.as_api().add_issue_labels(&issue_ref, &delta)
            })();
            match result {
                Ok(()) => {
                    pushed_original_labels.clone_from(&delta);
                }
                Err(error) => {
                    warnings.push(format!(
                        "Failed to sync labels to {}: {error:#}",
                        source.source_chip()
                    ));
                }
            }
        }
    }

    if !pushed_original_labels.is_empty() || !returned_github_labels.is_empty() {
        let fallback = match source.provider {
            TrackerProvider::GitHub => "github-label",
            TrackerProvider::Linear => "linear-label",
            TrackerProvider::Jira => "jira-label",
        };
        if let Err(error) = store.mutate_current_metadata(|current| {
            let Some(tracker_source) = current.tracker_source.as_mut() else {
                return Ok(false);
            };
            if tracker_source.provider != source.provider
                || tracker_source.remote_id != source.remote_id
            {
                return Ok(false);
            }
            if tracker_source.provider == TrackerProvider::GitHub {
                let mut combined_pairs: Vec<(String, Option<String>)> = Vec::new();
                let mut seen = BTreeSet::new();
                for name in &tracker_source.original_labels {
                    if seen.insert(name.to_lowercase()) {
                        let sanitized = sanitize_tracker_label(name, fallback);
                        let color = tracker_source.label_colors.get(&sanitized).cloned();
                        combined_pairs.push((name.clone(), color));
                    }
                }
                for label in &returned_github_labels {
                    if seen.insert(label.name.to_lowercase()) {
                        combined_pairs.push((label.name.clone(), label.color.clone()));
                    } else if let Some(color) = &label.color
                        && let Some((_, existing_color)) = combined_pairs
                            .iter_mut()
                            .find(|(name, _)| name.eq_ignore_ascii_case(&label.name))
                        && existing_color.is_none()
                    {
                        *existing_color = Some(color.clone());
                    }
                }
                for name in &pushed_original_labels {
                    if seen.insert(name.to_lowercase()) {
                        combined_pairs.push((name.clone(), None));
                    }
                }
                tracker_source.original_labels = combined_pairs
                    .iter()
                    .map(|(name, _)| name.clone())
                    .collect();
                if let Ok((sanitized, colors)) = sanitize_tracker_labels_with_colors(
                    combined_pairs
                        .iter()
                        .map(|(name, color)| (name.as_str(), color.as_deref())),
                    fallback,
                ) {
                    tracker_source.labels = sanitized;
                    let mut merged_colors: BTreeMap<String, String> =
                        tracker_source.label_colors.clone();
                    for (k, v) in colors {
                        merged_colors.insert(k, v);
                    }
                    tracker_source.label_colors = merged_colors;
                }
                if let Some(github) = current.github_source.as_mut() {
                    github
                        .original_labels
                        .clone_from(&tracker_source.original_labels);
                    github.labels.clone_from(&tracker_source.labels);
                    github.label_colors.clone_from(&tracker_source.label_colors);
                }
            } else {
                merge_labels_case_insensitively(
                    &mut tracker_source.original_labels,
                    &pushed_original_labels,
                );
                if let Ok(sanitized) =
                    sanitize_tracker_labels(&tracker_source.original_labels, fallback)
                {
                    tracker_source.labels = sanitized;
                }
            }
            if let Some(options) = current.runtime_options.as_mut() {
                *options = options.clone().with_tracker_source(tracker_source.clone());
                if let Some(github) = current.github_source.clone() {
                    *options = options.clone().with_github_source(github);
                }
            }
            current.touch();
            Ok(true)
        }) {
            warnings.push(format!(
                "Failed to persist synced remote labels on task {task_id}: {error:#}"
            ));
        }
    }

    if warnings.is_empty() {
        Vec::new()
    } else {
        record_label_sync_warnings(base, &connector_id, &store, warnings)
    }
}

struct CreatedRemoteIssue {
    target: CreatedClaimTarget,
    source: TrackerItemSource,
    github: Option<GitHubTaskSource>,
    warnings: Vec<String>,
}

fn create_remote_issue_for_content(
    base: &Utf8Path,
    tracker: &ResolvedTrackerConnector,
    content: &LocalTrackerIssueContent,
    body_is_markdown: bool,
    create_labels: &[String],
    clients: TrackerClaimApiRefs<'_>,
) -> Result<CreatedRemoteIssue> {
    match tracker.config.provider {
        TrackerProvider::GitHub => {
            let repo = match &tracker.config.repo {
                Some(repo) => repo.clone(),
                None => infer_repo_from_origin(base)?,
            };
            let api = clients.github_api()?;
            crate::github::ensure_github_labels_with_configured_colors(
                base,
                api.as_api(),
                &repo,
                create_labels,
            );
            let issue = api.as_api().create_issue(
                &repo,
                &CreateGitHubIssueRequest {
                    title: content.title.clone(),
                    body: content.body.clone(),
                    labels: create_labels.to_vec(),
                },
            )?;
            let github = issue_source(&repo, &issue)?;
            let mut source = github_tracker_item_source(
                Some(tracker.id.clone()),
                &github,
                &issue,
                Some(&tracker.config),
            );
            source.locally_created = true;
            Ok(CreatedRemoteIssue {
                target: CreatedClaimTarget::GitHub { repo, issue },
                source,
                github: Some(github),
                warnings: Vec::new(),
            })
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
            let (label_ids, warnings) =
                resolve_linear_create_label_ids(api, &team.id, create_labels)?;
            let mut issue = api.create_issue(&CreateLinearIssueRequest {
                team_id: team.id.clone(),
                title: content.title.clone(),
                description: content.body.clone(),
                label_ids,
            })?;
            if issue.team_id.is_none() {
                issue.team_id = Some(team.id);
            }
            let mut source = linear_issue_source(&tracker.id, &issue)?;
            source.locally_created = true;
            Ok(CreatedRemoteIssue {
                target: CreatedClaimTarget::Linear { issue },
                source,
                github: None,
                warnings,
            })
        }
        TrackerProvider::Jira => {
            let site_url = jira_site_url(&tracker.config, &tracker.id)?;
            let api = clients.jira_api(base, site_url)?;
            let request = jira_create_issue_request_with_content(
                &content.title,
                &content.body,
                body_is_markdown,
                create_labels,
                &tracker.config,
                &tracker.id,
            )?;
            let issue = api.as_api().create_issue(&request)?;
            let issue_ref = if !issue.key.trim().is_empty() {
                issue.key.clone()
            } else {
                issue.id.clone()
            };
            let mut source = jira_issue_source(&tracker.id, site_url, &issue)?;
            source.locally_created = true;
            Ok(CreatedRemoteIssue {
                target: CreatedClaimTarget::Jira { issue_ref, issue },
                source,
                github: None,
                warnings: Vec::new(),
            })
        }
    }
}

fn record_local_tracker_creation_failure(
    base: &Utf8Path,
    connector_id: &str,
    store: &ArtifactStore,
    error: &anyhow::Error,
) -> anyhow::Error {
    let warning = redact_secrets(&format!(
        "Failed to create remote tracker issue for connector '{connector_id}': {error:#}"
    ));
    let _ = store.append_history_event("tracker_issue_create_failed", &warning, None);
    let _ = update_connector_state(base, connector_id, |state| {
        state.warnings.push(warning.clone());
    });
    anyhow!(warning)
}

fn record_label_sync_warnings(
    base: &Utf8Path,
    connector_id: &str,
    store: &ArtifactStore,
    warnings: Vec<String>,
) -> Vec<String> {
    let redacted: Vec<String> = warnings
        .into_iter()
        .map(|warning| redact_secrets(&warning))
        .collect();
    if redacted.is_empty() {
        return redacted;
    }
    let joined = redacted.join("; ");
    let _ = store.append_history_event("tracker_label_sync_warning", &joined, None);
    let _ = update_connector_state(base, connector_id, |state| {
        state.warnings.extend(redacted.iter().cloned());
    });
    redacted
}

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
    if let Some(source) = load_backlog_item(base, backlog_id)?.tracker_source() {
        return Ok(tracker_issue_link_from_source(source, Vec::new()));
    }
    match tracker.config.provider {
        TrackerProvider::GitHub => {
            let api = crate::github::real_github_api()?;
            let link = crate::github::create_issue_from_backlog_item_with_tracker(
                base,
                backlog_id,
                &tracker.id,
                &tracker.config,
                api.as_ref(),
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
        let resolved_extra_labels = resolve_remote_label_names(base, &item.labels);
        let create_labels = compose_create_labels(&tracker.config, &resolved_extra_labels, false);
        let (label_ids, warnings) = resolve_linear_create_label_ids(api, &team.id, &create_labels)?;
        let issue = api.create_issue(&CreateLinearIssueRequest {
            team_id: team.id,
            title: item.title.clone(),
            description: item.prompt.clone(),
            label_ids,
        })?;
        let mut source = linear_issue_source(&tracker.id, &issue)?;
        source.locally_created = true;
        Ok((source, warnings))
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
        let resolved_extra_labels = resolve_remote_label_names(base, &item.labels);
        let create_labels = compose_create_labels(&tracker.config, &resolved_extra_labels, false);
        let request = jira_create_issue_request_with_content(
            &item.title,
            &item.prompt,
            false,
            &create_labels,
            &tracker.config,
            &tracker.id,
        )?;
        let issue = api.create_issue(&request)?;
        let mut source = jira_issue_source(&tracker.id, site_url, &issue)?;
        source.locally_created = true;
        Ok((source, Vec::new()))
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
    let item = load_backlog_item(base, backlog_id)?;
    if let Some(source) = item.tracker_source() {
        return Ok(tracker_issue_link_from_source(source, Vec::new()));
    }

    let _creation = begin_issue_creation(base, &tracker.id)?;
    let (source, warnings) = create_issue(&item)?;
    link_created_issue(base, &item, &source, None)?;

    let link = tracker_issue_link_from_source(source, warnings);
    record_created_issue(base, &tracker.id, backlog_id, &link)?;
    Ok(link)
}

pub(crate) fn record_created_issue(
    base: &Utf8Path,
    connector_id: &str,
    backlog_id: Uuid,
    link: &TrackerIssueLink,
) -> Result<()> {
    update_connector_state(base, connector_id, |state| {
        state.created_item_links.insert(backlog_id, link.clone());
        state.warnings.extend_from_slice(&link.warnings);
    })
}
