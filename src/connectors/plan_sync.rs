use std::fs::{File, OpenOptions};

use anyhow::{Context, Result};
use camino::Utf8Path;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::artifacts::{
    ArtifactStore, PlanClassification, StepStatus, TaskKind, TaskMetadata, TaskTrackerPlanSync,
    task_root,
};
use crate::github::UpdateGitHubIssueRequest;
use crate::hashing::sha256_hex;
use crate::log_redaction::redact_secrets;
use crate::workflows::types::StepArtifactFormat;

use super::claim::{
    TrackerClaimApiRefs, TrackerClaimClients, jira_issue_ref, resolve_github_issue_target,
};
use super::config::{TrackerProvider, load_connector_config};
use super::jira::{UpdateJiraIssueRequest, jira_adf_from_markdown, jira_site_url};
use super::linear::UpdateLinearIssueRequest;
use super::state::update_connector_state;

const PLAN_SYNC_LOCK_FILE: &str = "tracker-plan-sync.lock";
const GITHUB_TITLE_LIMIT: usize = 256;
const LINEAR_TITLE_LIMIT: usize = 255;
const JIRA_TITLE_LIMIT: usize = 255;
const GITHUB_BODY_LIMIT: usize = 65_536;
const LINEAR_BODY_LIMIT: usize = 65_536;
const JIRA_BODY_LIMIT: usize = 30_000;
const PLAN_TRUNCATED_NOTICE: &str = "\n\n_Plan truncated to fit tracker size limit._";

struct PlanSyncLock {
    file: File,
}

impl Drop for PlanSyncLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

fn acquire_plan_sync_lock(store: &ArtifactStore) -> Result<PlanSyncLock> {
    let path = store.root().join(PLAN_SYNC_LOCK_FILE);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .with_context(|| format!("opening tracker plan sync lock {path}"))?;
    file.lock()
        .with_context(|| format!("locking tracker plan sync {path}"))?;
    Ok(PlanSyncLock { file })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ApprovedPlanSnapshot {
    pub(crate) step_id: String,
    pub(crate) sequence: u32,
    pub(crate) plan_markdown: String,
    pub(crate) difficulty_markdown: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ComposedPlanSyncPayload {
    pub(crate) derived_title: Option<String>,
    pub(crate) body: String,
    pub(crate) content_digest: String,
}

pub fn difficulty_explanation_markdown(
    classification: Option<&PlanClassification>,
) -> Option<String> {
    let classification = classification?;
    match classification {
        PlanClassification::Scored(_) if classification.tier().is_some() => {
            classification.details(false)
        }
        PlanClassification::Classified { difficulty, reason }
            if classification.tier().is_some() =>
        {
            Some(format!(
                "Difficulty: {}/10\n\n{}",
                difficulty.range_label(false),
                reason.trim()
            ))
        }
        _ => None,
    }
}

pub(crate) fn approved_plan_snapshot(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
) -> Option<ApprovedPlanSnapshot> {
    if metadata.workflow_id != crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
        || metadata.kind != TaskKind::Workflow
        || metadata.parent_subtask.is_some()
    {
        return None;
    }

    let selected = if let Some(replan_step) = metadata.step("replan")
        && replan_step.status == StepStatus::Completed
        && replan_step.pending_question.is_none()
        && let Some(execution) = metadata.latest_step_execution("replan")
        && execution.attempt == replan_step.attempts
    {
        Some(("replan", execution.sequence))
    } else if let Some(plan_step) = metadata.step("plan")
        && plan_step.status == StepStatus::Completed
        && plan_step.pending_question.is_none()
        && let Some(execution) = metadata.latest_step_execution("plan")
        && execution.attempt == plan_step.attempts
    {
        Some(("plan", execution.sequence))
    } else {
        None
    };

    let (step_id, sequence) = selected?;
    let artifact_path = store
        .latest_execution_from(metadata, step_id)
        .ok()?
        .output_path(StepArtifactFormat::Markdown);
    let plan_markdown = std::fs::read_to_string(&artifact_path).ok()?;
    if plan_markdown.trim().is_empty() {
        return None;
    }

    let difficulty_markdown = difficulty_explanation_markdown(
        metadata
            .latest_step_execution("plan")
            .and_then(|execution| execution.difficulty.as_ref()),
    );

    Some(ApprovedPlanSnapshot {
        step_id: step_id.to_owned(),
        sequence,
        plan_markdown,
        difficulty_markdown,
    })
}

pub(crate) fn provider_title_limit(provider: TrackerProvider) -> usize {
    match provider {
        TrackerProvider::GitHub => GITHUB_TITLE_LIMIT,
        TrackerProvider::Linear => LINEAR_TITLE_LIMIT,
        TrackerProvider::Jira => JIRA_TITLE_LIMIT,
    }
}

fn provider_body_limit(provider: TrackerProvider) -> usize {
    match provider {
        TrackerProvider::GitHub => GITHUB_BODY_LIMIT,
        TrackerProvider::Linear => LINEAR_BODY_LIMIT,
        TrackerProvider::Jira => JIRA_BODY_LIMIT,
    }
}

pub(crate) fn truncate_title_for_provider(title: &str, provider: TrackerProvider) -> String {
    let limit = provider_title_limit(provider);
    let trimmed = title.trim();
    if trimmed.chars().count() <= limit {
        return trimmed.to_owned();
    }
    let keep = limit.saturating_sub(1);
    let prefix: String = trimmed.chars().take(keep).collect();
    let prefix = prefix.trim_end();
    format!("{prefix}…")
}

pub(crate) fn derive_plan_title_for_provider(
    plan_markdown: &str,
    provider: TrackerProvider,
) -> Option<String> {
    let raw = crate::task_titles::plan_title_from_markdown(plan_markdown)?;
    let redacted = redact_secrets(&raw);
    let trimmed = redacted.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(truncate_title_for_provider(trimmed, provider))
}

fn truncate_body_preserving_prefix(prefix: &str, plan: &str, limit: usize) -> String {
    let prefix_chars = prefix.chars().count();
    let plan_chars = plan.chars().count();
    if prefix_chars.saturating_add(plan_chars) <= limit {
        return format!("{prefix}{plan}");
    }

    let notice_chars = PLAN_TRUNCATED_NOTICE.chars().count();
    if prefix_chars.saturating_add(notice_chars) <= limit {
        let plan_budget = limit - prefix_chars - notice_chars;
        let truncated_plan: String = plan.chars().take(plan_budget).collect();
        let truncated_plan = truncated_plan.trim_end();
        if truncated_plan.is_empty() {
            return format!("{prefix}{}", PLAN_TRUNCATED_NOTICE.trim_start());
        }
        return format!("{prefix}{truncated_plan}{PLAN_TRUNCATED_NOTICE}");
    }

    // Pathological case where even the prompt + difficulty prefix exceeds the
    // provider limit: bound the combined text to stay strictly within `limit`.
    let notice = PLAN_TRUNCATED_NOTICE.trim_start();
    let fallback_notice_chars = notice.chars().count();
    if limit <= fallback_notice_chars + 2 {
        return prefix.chars().take(limit).collect();
    }
    let keep = limit - fallback_notice_chars - 2;
    let truncated: String = prefix.chars().take(keep).collect();
    let truncated = truncated.trim_end();
    format!("{truncated}\n\n{notice}")
}

pub(crate) fn compose_plan_sync_payload(
    provider: TrackerProvider,
    locally_created: bool,
    prompt: &str,
    difficulty_markdown: Option<&str>,
    plan_markdown: &str,
) -> ComposedPlanSyncPayload {
    let derived_title = if locally_created {
        derive_plan_title_for_provider(plan_markdown, provider)
    } else {
        None
    };

    let redacted_prompt = redact_secrets(prompt.trim());
    let redacted_difficulty = difficulty_markdown
        .map(|text| redact_secrets(text.trim()))
        .filter(|text| !text.is_empty());
    let redacted_plan = redact_secrets(plan_markdown.trim());

    let mut prefix = String::new();
    if locally_created && !redacted_prompt.is_empty() {
        prefix.push_str(&redacted_prompt);
        prefix.push_str("\n\n");
    }
    if let Some(difficulty) = &redacted_difficulty {
        prefix.push_str("## Difficulty\n\n");
        prefix.push_str(difficulty);
        prefix.push_str("\n\n");
    }
    prefix.push_str("## Plan\n\n");

    let body =
        truncate_body_preserving_prefix(&prefix, &redacted_plan, provider_body_limit(provider));
    let mode_tag = if locally_created {
        "local_issue"
    } else {
        "remote_comment"
    };
    let digest_input = serde_json::json!({
        "mode": mode_tag,
        "title": derived_title,
        "body": body,
    });
    let content_digest = sha256_hex(digest_input.to_string().as_bytes());

    ComposedPlanSyncPayload {
        derived_title,
        body,
        content_digest,
    }
}

pub fn sync_approved_plan_to_remote_tracker(
    base: &Utf8Path,
    task_id: Uuid,
    clients: &TrackerClaimClients,
) -> Vec<String> {
    sync_approved_plan_to_remote_tracker_with_refs(base, task_id, clients.as_refs())
}

pub(crate) fn sync_approved_plan_to_remote_tracker_with_refs(
    base: &Utf8Path,
    task_id: Uuid,
    clients: TrackerClaimApiRefs<'_>,
) -> Vec<String> {
    if !task_root(base, task_id).try_exists().unwrap_or(false) {
        return Vec::new();
    }
    let store = match ArtifactStore::find_from(base, task_id) {
        Ok(store) => store,
        Err(_) => return Vec::new(),
    };
    let _sync_lock = match acquire_plan_sync_lock(&store) {
        Ok(lock) => lock,
        Err(error) => {
            let warning = redact_secrets(&format!(
                "Failed to lock tracker plan sync for task {task_id}: {error:#}"
            ));
            let _ = store.append_history_event("tracker_plan_sync_warning", &warning, None);
            return vec![warning];
        }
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
            return record_plan_sync_warnings(
                base,
                &connector_id,
                &store,
                vec![format!(
                    "Failed to load connector config while syncing plan for {}: {error:#}",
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

    let Some(snapshot) = approved_plan_snapshot(&store, &metadata) else {
        return Vec::new();
    };

    let composed = compose_plan_sync_payload(
        source.provider,
        source.locally_created,
        &metadata.prompt,
        snapshot.difficulty_markdown.as_deref(),
        &snapshot.plan_markdown,
    );

    let existing_same_target = metadata.tracker_plan_sync.as_ref().filter(|existing| {
        existing.provider == source.provider && existing.remote_id == source.remote_id
    });

    if let Some(existing) = existing_same_target {
        let replan_skipped = metadata
            .step("replan")
            .is_some_and(|step| step.status == StepStatus::Skipped);
        if snapshot.sequence < existing.synced_sequence && !replan_skipped {
            // Never roll back a newer synced Replan to an older Plan while a
            // retried Replan is still pending, running, waiting, or failed.
            return Vec::new();
        }
        if existing.content_digest == composed.content_digest {
            if existing.synced_step_id == snapshot.step_id
                && existing.synced_sequence == snapshot.sequence
            {
                return Vec::new();
            }
            // Content already matches remote verbatim (e.g. unchanged plan); update
            // the synced step/sequence marker without a redundant remote mutation.
            let updated = TaskTrackerPlanSync {
                connector_id: connector_id.clone(),
                provider: source.provider,
                remote_id: source.remote_id.clone(),
                remote_key: source.remote_key.clone(),
                synced_step_id: snapshot.step_id.clone(),
                synced_sequence: snapshot.sequence,
                content_digest: composed.content_digest.clone(),
                synced_title: composed
                    .derived_title
                    .clone()
                    .or_else(|| existing.synced_title.clone()),
                comment_id: existing.comment_id.clone(),
                comment_url: existing.comment_url.clone(),
                synced_at: OffsetDateTime::now_utc(),
            };
            let _ = persist_plan_sync_metadata(&store, &source, updated);
            return Vec::new();
        }
    }

    let mut warnings = Vec::new();
    let sync_result: Result<(Option<String>, Option<String>, String)> = if source.locally_created {
        let title_to_send = composed.derived_title.as_ref().and_then(|derived| {
            let already_synced_same_title = existing_same_target
                .and_then(|existing| existing.synced_title.as_deref())
                .is_some_and(|synced| synced == derived.as_str());
            (!already_synced_same_title).then(|| derived.clone())
        });
        let update_result = match source.provider {
            TrackerProvider::GitHub => (|| -> Result<()> {
                let (repo, issue_number) = resolve_github_issue_target(
                    base,
                    tracker,
                    &source,
                    metadata.github_source.as_ref(),
                )?;
                let api = clients.github_api()?;
                let _ = api.as_api().update_issue(
                    &repo,
                    issue_number,
                    &UpdateGitHubIssueRequest {
                        title: title_to_send.clone(),
                        body: Some(composed.body.clone()),
                    },
                )?;
                Ok(())
            })(),
            TrackerProvider::Linear => (|| -> Result<()> {
                let api = clients.linear_api()?;
                let _ = api.as_api().update_issue(&UpdateLinearIssueRequest {
                    issue_id: source.remote_id.clone(),
                    title: title_to_send.clone(),
                    description: Some(composed.body.clone()),
                    ..Default::default()
                })?;
                Ok(())
            })(),
            TrackerProvider::Jira => (|| -> Result<()> {
                let site_url = jira_site_url(tracker, &connector_id)?;
                let issue_ref = jira_issue_ref(&source)?;
                let api = clients.jira_api(base, site_url)?;
                let description = jira_adf_from_markdown(&composed.body);
                api.as_api().update_issue(
                    &issue_ref,
                    &UpdateJiraIssueRequest {
                        summary: title_to_send.clone(),
                        description: Some(description),
                    },
                )
            })(),
        };
        update_result.map(|()| {
            let message = if title_to_send.is_some() {
                format!(
                    "Updated {} title and description from approved {}",
                    source.source_chip(),
                    snapshot.step_id
                )
            } else {
                format!(
                    "Updated {} description from approved {}",
                    source.source_chip(),
                    snapshot.step_id
                )
            };
            (None, None, message)
        })
    } else {
        let existing_comment_id = existing_same_target
            .and_then(|existing| existing.comment_id.as_deref())
            .map(str::trim)
            .filter(|id| !id.is_empty());

        let comment_outcome: Result<(String, Option<String>, bool)> = match source.provider {
            TrackerProvider::GitHub => (|| -> Result<(String, Option<String>, bool)> {
                let (repo, issue_number) = resolve_github_issue_target(
                    base,
                    tracker,
                    &source,
                    metadata.github_source.as_ref(),
                )?;
                let api = clients.github_api()?;
                let api = api.as_api();
                if let Some(comment_id) = existing_comment_id
                    && let Ok(parsed_id) = comment_id.parse::<u64>()
                    && let Some(updated) =
                        api.update_issue_comment(&repo, parsed_id, &composed.body)?
                {
                    return Ok((updated.id.to_string(), Some(updated.html_url), true));
                }
                let created = api.create_issue_comment(&repo, issue_number, &composed.body)?;
                Ok((created.id.to_string(), Some(created.html_url), false))
            })(),
            TrackerProvider::Linear => (|| -> Result<(String, Option<String>, bool)> {
                let api = clients.linear_api()?;
                let api = api.as_api();
                if let Some(comment_id) = existing_comment_id
                    && let Some(updated) = api.update_comment(comment_id, &composed.body)?
                {
                    return Ok((updated.id, updated.url, true));
                }
                let created = api.create_comment(&source.remote_id, &composed.body)?;
                Ok((created.id, created.url, false))
            })(),
            TrackerProvider::Jira => (|| -> Result<(String, Option<String>, bool)> {
                let site_url = jira_site_url(tracker, &connector_id)?;
                let issue_ref = jira_issue_ref(&source)?;
                let api = clients.jira_api(base, site_url)?;
                let api = api.as_api();
                let adf_body = jira_adf_from_markdown(&composed.body);
                if let Some(comment_id) = existing_comment_id
                    && let Some(updated) = api.update_comment(&issue_ref, comment_id, &adf_body)?
                {
                    return Ok((updated.id, updated.self_url, true));
                }
                let created = api.create_comment(&issue_ref, &adf_body)?;
                Ok((created.id, created.self_url, false))
            })(),
        };

        comment_outcome.map(|(comment_id, comment_url, updated_in_place)| {
            let message = if updated_in_place {
                format!(
                    "Updated approved {} comment on {}",
                    snapshot.step_id,
                    source.source_chip()
                )
            } else {
                format!(
                    "Commented approved {} on {}",
                    snapshot.step_id,
                    source.source_chip()
                )
            };
            (Some(comment_id), comment_url, message)
        })
    };

    match sync_result {
        Ok((comment_id, comment_url, history_message)) => {
            let synced_title = if source.locally_created {
                composed.derived_title.clone().or_else(|| {
                    existing_same_target.and_then(|existing| existing.synced_title.clone())
                })
            } else {
                None
            };
            let record = TaskTrackerPlanSync {
                connector_id: connector_id.clone(),
                provider: source.provider,
                remote_id: source.remote_id.clone(),
                remote_key: source.remote_key.clone(),
                synced_step_id: snapshot.step_id,
                synced_sequence: snapshot.sequence,
                content_digest: composed.content_digest,
                synced_title,
                comment_id,
                comment_url,
                synced_at: OffsetDateTime::now_utc(),
            };
            if let Err(error) = persist_plan_sync_metadata(&store, &source, record) {
                warnings.push(format!(
                    "Failed to persist tracker plan sync state on task {task_id}: {error:#}"
                ));
            }
            if let Err(error) = store.append_history_event(
                "tracker_plan_synced",
                &redact_secrets(&history_message),
                None,
            ) {
                warnings.push(format!(
                    "Failed to append tracker plan sync history event: {error:#}"
                ));
            }
        }
        Err(error) => {
            warnings.push(format!(
                "Failed to sync approved {} to {}: {error:#}",
                snapshot.step_id,
                source.source_chip()
            ));
        }
    }

    if warnings.is_empty() {
        Vec::new()
    } else {
        record_plan_sync_warnings(base, &connector_id, &store, warnings)
    }
}

fn persist_plan_sync_metadata(
    store: &ArtifactStore,
    source: &super::source::TrackerItemSource,
    record: TaskTrackerPlanSync,
) -> Result<()> {
    store.mutate_current_metadata(|current| {
        let Some(current_source) = current.tracker_source.as_ref() else {
            return Ok(false);
        };
        if current_source.provider != source.provider
            || current_source.remote_id != source.remote_id
        {
            return Ok(false);
        }
        current.tracker_plan_sync = Some(record);
        current.touch();
        Ok(true)
    })?;
    Ok(())
}

fn record_plan_sync_warnings(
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
    let _ = store.append_history_event("tracker_plan_sync_warning", &joined, None);
    let _ = update_connector_state(base, connector_id, |state| {
        state.warnings.extend(redacted.iter().cloned());
    });
    redacted
}

pub(crate) fn fallback_local_issue_title(
    metadata: &TaskMetadata,
    provider: TrackerProvider,
) -> String {
    let raw =
        crate::task_titles::prompt_title_from_markdown(&metadata.prompt).unwrap_or_else(|| {
            if metadata.title.trim().is_empty() {
                "Untitled task".to_owned()
            } else {
                metadata.title.clone()
            }
        });
    let redacted = redact_secrets(&raw);
    let trimmed = redacted.trim();
    if trimmed.is_empty() {
        "Untitled task".to_owned()
    } else {
        truncate_title_for_provider(trimmed, provider)
    }
}

pub(crate) fn task_tracker_source_chip(base: &Utf8Path, task_id: Uuid) -> Option<String> {
    let store = ArtifactStore::find_from(base, task_id).ok()?;
    let metadata = store.read_metadata().ok()?;
    Some(metadata.tracker_source()?.source_chip())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifacts::{
        Assessment, Breakdown, Difficulty, MaterialRisk, Outcome, Prerequisite,
    };

    fn sample_assessment(with_risk: bool, with_breakdown: bool) -> Assessment {
        let raw_difficulty = 5;
        let (difficulty, tier, material_risks) = if with_risk {
            (7, Difficulty::High, vec![MaterialRisk::DataIntegrity])
        } else {
            (5, Difficulty::Medium, Vec::new())
        };
        Assessment {
            breakdown: with_breakdown.then(|| Breakdown::Split {
                subtasks: vec![
                    Outcome {
                        id: "1".to_owned(),
                        title: "First step".to_owned(),
                        scope: "Do first".to_owned(),
                        verification: "Run tests".to_owned(),
                        complexity: Difficulty::Low,
                        depends_on: Vec::new(),
                    },
                    Outcome {
                        id: "2".to_owned(),
                        title: "Second step".to_owned(),
                        scope: "Do second".to_owned(),
                        verification: "Run tests".to_owned(),
                        complexity: Difficulty::Medium,
                        depends_on: vec![Prerequisite {
                            id: "1".to_owned(),
                            reason: "Needs first".to_owned(),
                        }],
                    },
                ],
            }),
            difficulty,
            raw_difficulty,
            tier,
            architectural_interactions: 1,
            implementation_complexity: 1,
            defect_risk: 1,
            verification_difficulty: 1,
            material_risks,
            reason: "Touches persistent task metadata. Verify migration compatibility.".to_owned(),
        }
    }

    #[test]
    fn difficulty_explanation_markdown_handles_all_variants_and_omits_subtasks() {
        let scored = PlanClassification::Scored(sample_assessment(false, true));
        let rendered = difficulty_explanation_markdown(Some(&scored)).expect("scored details");
        assert!(rendered.starts_with("Difficulty: 5/10\n\n"));
        assert!(rendered.contains("Architectural interactions 1/3"));
        assert!(rendered.contains("Material risks: none"));
        assert!(rendered.contains("Touches persistent task metadata."));
        assert!(!rendered.contains("First step"));
        assert!(!rendered.contains("Second step"));

        let floored = PlanClassification::Scored(sample_assessment(true, true));
        let rendered_floored =
            difficulty_explanation_markdown(Some(&floored)).expect("floored details");
        assert!(rendered_floored.contains("Difficulty: 7/10"));
        assert!(rendered_floored.contains("Raw score 5/10 → 7/10 minimum"));
        assert!(rendered_floored.contains("Material risks: data integrity"));
        assert!(!rendered_floored.contains("First step"));

        let legacy = PlanClassification::Classified {
            difficulty: Difficulty::High,
            reason: "  Multiple modules change. Verify integration.  ".to_owned(),
        };
        assert_eq!(
            difficulty_explanation_markdown(Some(&legacy)).as_deref(),
            Some("Difficulty: 7–8/10\n\nMultiple modules change. Verify integration.")
        );

        assert_eq!(difficulty_explanation_markdown(None), None);
        assert_eq!(
            difficulty_explanation_markdown(Some(&PlanClassification::Pending)),
            None
        );
        assert_eq!(
            difficulty_explanation_markdown(Some(&PlanClassification::Submitted)),
            None
        );
        assert_eq!(
            difficulty_explanation_markdown(Some(&PlanClassification::Skipped {
                warning: "classifier failed".to_owned()
            })),
            None
        );

        let mut inconsistent = sample_assessment(false, false);
        inconsistent.difficulty = 9;
        assert_eq!(
            difficulty_explanation_markdown(Some(&PlanClassification::Scored(inconsistent))),
            None
        );
    }

    #[test]
    fn compose_payload_orders_sections_redacts_secrets_and_derives_title() {
        let secret = "ghp_123456789012345678901234567890123456";
        let prompt = format!("Investigate leak of {secret}.");
        let difficulty = format!("Difficulty: 7/10\n\nRisk around {secret}.");
        let plan = format!("# **Fix** `auth` for {secret}\n\nRotate {secret} cleanly.");

        let local = compose_plan_sync_payload(
            TrackerProvider::GitHub,
            true,
            &prompt,
            Some(&difficulty),
            &plan,
        );
        let title = local.derived_title.as_deref().expect("derived title");
        assert!(title.starts_with("Fix auth for "));
        assert!(!title.contains(secret));
        assert!(!local.body.contains(secret));
        let prompt_pos = local.body.find("Investigate leak of ").unwrap();
        let diff_pos = local.body.find("## Difficulty\n\n").unwrap();
        let plan_pos = local.body.find("## Plan\n\n").unwrap();
        assert!(prompt_pos < diff_pos && diff_pos < plan_pos);

        let remote = compose_plan_sync_payload(
            TrackerProvider::GitHub,
            false,
            &prompt,
            Some(&difficulty),
            &plan,
        );
        assert_eq!(remote.derived_title, None);
        assert!(!remote.body.contains("Investigate leak"));
        assert!(remote.body.starts_with("## Difficulty\n\n"));
        assert!(remote.body.contains("\n\n## Plan\n\n"));
        assert!(!remote.body.contains(secret));

        let no_diff = compose_plan_sync_payload(
            TrackerProvider::Linear,
            false,
            "Prompt text",
            None,
            "# Heading\n\nDetails",
        );
        assert!(!no_diff.body.contains("## Difficulty"));
        assert_eq!(no_diff.body, "## Plan\n\n# Heading\n\nDetails");
    }

    #[test]
    fn title_derivation_and_truncation_respect_provider_limits_and_missing_titles() {
        assert_eq!(
            derive_plan_title_for_provider("# \n\n   ", TrackerProvider::GitHub),
            None
        );
        assert_eq!(
            derive_plan_title_for_provider(
                "\nFirst **useful** `line` here\n\nSecond line",
                TrackerProvider::Linear
            )
            .as_deref(),
            Some("First useful line here")
        );

        let long_heading = format!("# {}", "é".repeat(300));
        let gh = derive_plan_title_for_provider(&long_heading, TrackerProvider::GitHub).unwrap();
        let lin = derive_plan_title_for_provider(&long_heading, TrackerProvider::Linear).unwrap();
        let jira = derive_plan_title_for_provider(&long_heading, TrackerProvider::Jira).unwrap();
        assert_eq!(gh.chars().count(), 256);
        assert!(gh.ends_with('…'));
        assert_eq!(lin.chars().count(), 255);
        assert!(lin.ends_with('…'));
        assert_eq!(jira.chars().count(), 255);
        assert!(jira.ends_with('…'));
    }

    #[test]
    fn oversized_plan_truncates_only_plan_body_and_preserves_prompt_and_difficulty() {
        let prompt = "Keep this exact user prompt.";
        let difficulty = "Difficulty: 6/10\n\nModerate refactor across two modules.";
        let huge_plan = format!("# Big Plan\n\n{}", "α".repeat(70_000));

        for (provider, limit) in [
            (TrackerProvider::GitHub, GITHUB_BODY_LIMIT),
            (TrackerProvider::Linear, LINEAR_BODY_LIMIT),
            (TrackerProvider::Jira, JIRA_BODY_LIMIT),
        ] {
            let payload =
                compose_plan_sync_payload(provider, true, prompt, Some(difficulty), &huge_plan);
            assert!(
                payload.body.chars().count() <= limit,
                "{provider:?} exceeded {limit}: {}",
                payload.body.chars().count()
            );
            assert!(payload.body.starts_with(prompt));
            assert!(
                payload
                    .body
                    .contains(&format!("## Difficulty\n\n{difficulty}"))
            );
            assert!(payload.body.contains("## Plan\n\n# Big Plan"));
            assert!(payload.body.ends_with(PLAN_TRUNCATED_NOTICE));
        }

        // Tight / pathological bounds always stay strictly within `limit`.
        let notice_len = PLAN_TRUNCATED_NOTICE.trim_start().chars().count();
        for limit in [
            0,
            10,
            notice_len,
            notice_len + 1,
            notice_len + 2,
            notice_len + 10,
        ] {
            let bounded =
                truncate_body_preserving_prefix("Prompt\n\n## Plan\n\n", &"x".repeat(200), limit);
            assert!(
                bounded.chars().count() <= limit,
                "bounded text exceeded {limit}: {bounded:?}"
            );
        }
        let zero_plan_budget = truncate_body_preserving_prefix(
            "## Plan\n\n",
            &"x".repeat(PLAN_TRUNCATED_NOTICE.chars().count() + 10),
            "## Plan\n\n".chars().count() + PLAN_TRUNCATED_NOTICE.chars().count(),
        );
        assert_eq!(
            zero_plan_budget,
            format!("## Plan\n\n{}", PLAN_TRUNCATED_NOTICE.trim_start())
        );
    }
}
