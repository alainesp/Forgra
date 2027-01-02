use std::sync::Arc;

use anyhow::{Result, anyhow, bail};
use camino::Utf8Path;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::artifacts::{ArtifactStore, TaskTrackerClaim, task_metadata_path, write_json};
use crate::github::{
    GitHubApi, GitHubIssue, GitHubRepo, GitHubTaskSource, GitHubUser, SharedGitHubApi,
    github_issue_remote_status, infer_repo_from_origin, parse_github_issue_url, real_github_api,
};
use crate::log_redaction::redact_secrets;

use super::config::{TrackerConnectorConfig, TrackerProvider, load_connector_config};
use super::jira::{
    JiraApi, JiraIssue, JiraTransition, JiraUser, SharedJiraApi, jira_site_url, real_jira_api,
};
use super::linear::{
    LinearApi, LinearIssue, LinearTeamWorkflowState, LinearUser, SharedLinearApi,
    UpdateLinearIssueRequest, real_linear_api,
};
use super::source::{TrackerClaimLink, TrackerItemSource};
use super::state::update_connector_state;

#[derive(Clone, Default)]
pub struct TrackerClaimClients {
    pub github: Option<SharedGitHubApi>,
    pub linear: Option<SharedLinearApi>,
    pub jira: Option<SharedJiraApi>,
}

impl std::fmt::Debug for TrackerClaimClients {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TrackerClaimClients")
            .field("github", &self.github.is_some())
            .field("linear", &self.linear.is_some())
            .field("jira", &self.jira.is_some())
            .finish()
    }
}

impl TrackerClaimClients {
    pub fn with_github(mut self, api: SharedGitHubApi) -> Self {
        self.github = Some(api);
        self
    }

    pub fn with_linear(mut self, api: SharedLinearApi) -> Self {
        self.linear = Some(api);
        self
    }

    pub fn with_jira(mut self, api: SharedJiraApi) -> Self {
        self.jira = Some(api);
        self
    }

    pub(crate) fn as_refs(&self) -> TrackerClaimApiRefs<'_> {
        TrackerClaimApiRefs {
            github: self.github.as_deref(),
            linear: self.linear.as_deref(),
            jira: self.jira.as_deref(),
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct TrackerClaimApiRefs<'a> {
    pub(crate) github: Option<&'a dyn GitHubApi>,
    pub(crate) linear: Option<&'a dyn LinearApi>,
    pub(crate) jira: Option<&'a dyn JiraApi>,
}

pub(super) enum ResolvedApi<'a, T: ?Sized> {
    Borrowed(&'a T),
    Owned(Arc<T>),
}

impl<T: ?Sized> ResolvedApi<'_, T> {
    pub(super) fn as_api(&self) -> &T {
        match self {
            Self::Borrowed(api) => api,
            Self::Owned(api) => api.as_ref(),
        }
    }
}

impl<'a> TrackerClaimApiRefs<'a> {
    pub(super) fn github_api(&self) -> Result<ResolvedApi<'a, dyn GitHubApi + 'a>> {
        match self.github {
            Some(api) => Ok(ResolvedApi::Borrowed(api)),
            None => Ok(ResolvedApi::Owned(real_github_api()?)),
        }
    }

    pub(super) fn linear_api(&self) -> Result<ResolvedApi<'a, dyn LinearApi + 'a>> {
        match self.linear {
            Some(api) => Ok(ResolvedApi::Borrowed(api)),
            None => Ok(ResolvedApi::Owned(real_linear_api()?)),
        }
    }

    pub(super) fn jira_api(
        &self,
        base: &Utf8Path,
        site_url: &str,
    ) -> Result<ResolvedApi<'a, dyn JiraApi + 'a>> {
        match self.jira {
            Some(api) => Ok(ResolvedApi::Borrowed(api)),
            None => Ok(ResolvedApi::Owned(real_jira_api(base, site_url)?)),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteIssueSnapshot {
    pub remote_status: Option<String>,
    pub remote_assignees: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum BacklogCheckOutcome {
    /// Originating connector is disabled, missing, mismatched, or has claim_on_start = false.
    Skipped { reason: String },
    /// Verified eligible to start and claim.
    Eligible(Box<VerifiedTrackerClaim>),
    /// Confirmed not in backlog and/or assigned to someone else.
    Ineligible {
        reason: String,
        snapshot: RemoteIssueSnapshot,
    },
}

#[derive(Debug, Clone)]
pub struct VerifiedTrackerClaim {
    pub connector_id: String,
    pub tracker: TrackerConnectorConfig,
    pub source: TrackerItemSource,
    pub(crate) target: VerifiedTrackerClaimTarget,
}

#[derive(Debug, Clone)]
pub(crate) enum VerifiedTrackerClaimTarget {
    GitHub {
        repo: GitHubRepo,
        issue_number: u64,
        issue: GitHubIssue,
        me: GitHubUser,
    },
    Linear {
        issue: LinearIssue,
        viewer: LinearUser,
    },
    Jira {
        issue_ref: String,
        issue: JiraIssue,
        myself: JiraUser,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackerClaimReport {
    pub status_set: Option<String>,
    pub assigned_to: Option<String>,
    pub warnings: Vec<String>,
}

pub fn verify_tracker_issue_in_backlog(
    base: &Utf8Path,
    source: &TrackerItemSource,
    github_source: Option<&GitHubTaskSource>,
    clients: &TrackerClaimClients,
) -> Result<BacklogCheckOutcome> {
    let connector_id = source.connector_state_id();
    let config = load_connector_config(base)?;
    let Some(tracker) = config.trackers.get(&connector_id) else {
        return Ok(BacklogCheckOutcome::Skipped {
            reason: format!("tracker connector '{connector_id}' is not configured"),
        });
    };
    verify_tracker_issue_with_config(
        base,
        &connector_id,
        tracker,
        source,
        github_source,
        clients.as_refs(),
    )
}

pub(crate) fn verify_tracker_issue_with_config(
    base: &Utf8Path,
    connector_id: &str,
    tracker: &TrackerConnectorConfig,
    source: &TrackerItemSource,
    github_source: Option<&GitHubTaskSource>,
    clients: TrackerClaimApiRefs<'_>,
) -> Result<BacklogCheckOutcome> {
    if tracker.provider != source.provider {
        return Ok(BacklogCheckOutcome::Skipped {
            reason: format!(
                "tracker connector '{connector_id}' provider '{}' does not match '{}'",
                tracker.provider.id(),
                source.provider.id()
            ),
        });
    }
    if !tracker.enabled {
        return Ok(BacklogCheckOutcome::Skipped {
            reason: format!("tracker connector '{connector_id}' is disabled"),
        });
    }
    if !tracker.claim_on_start {
        return Ok(BacklogCheckOutcome::Skipped {
            reason: format!("claim_on_start is disabled for connector '{connector_id}'"),
        });
    }

    match source.provider {
        TrackerProvider::GitHub => {
            verify_github_issue(base, connector_id, tracker, source, github_source, clients)
        }
        TrackerProvider::Linear => verify_linear_issue(connector_id, tracker, source, clients),
        TrackerProvider::Jira => verify_jira_issue(base, connector_id, tracker, source, clients),
    }
}

fn verify_github_issue(
    base: &Utf8Path,
    connector_id: &str,
    tracker: &TrackerConnectorConfig,
    source: &TrackerItemSource,
    github_source: Option<&GitHubTaskSource>,
    clients: TrackerClaimApiRefs<'_>,
) -> Result<BacklogCheckOutcome> {
    let (repo, issue_number) = resolve_github_issue_target(base, tracker, source, github_source)?;
    let api = clients.github_api()?;
    let api = api.as_api();
    let me = api.authenticated_user()?;
    let my_login = me.login.trim();
    if my_login.is_empty() {
        bail!("GitHub authenticated user response did not include a login");
    }
    let issue = api.get_issue(&repo, issue_number)?;

    let effective_assignees = issue.effective_assignees();
    let snapshot = RemoteIssueSnapshot {
        remote_status: github_issue_remote_status(&issue, Some(tracker)),
        remote_assignees: effective_assignees.clone(),
    };

    let mut problems = Vec::new();
    if issue.pull_request.is_some() {
        problems.push("is a pull request, not a backlog issue".to_owned());
    } else if !issue
        .state
        .as_deref()
        .is_some_and(|state| state.trim().eq_ignore_ascii_case("open"))
    {
        let state = issue
            .state
            .as_deref()
            .map(str::trim)
            .filter(|state| !state.is_empty())
            .unwrap_or("unknown");
        problems.push(format!("is '{state}' (not open)"));
    }

    if let Some(in_progress) = tracker.in_progress_label.as_deref()
        && issue
            .labels
            .iter()
            .any(|label| label.name.trim().eq_ignore_ascii_case(in_progress))
    {
        problems.push(format!("already has in-progress label '{in_progress}'"));
    }
    if let Some(backlog) = tracker.backlog_label.as_deref()
        && !issue
            .labels
            .iter()
            .any(|label| label.name.trim().eq_ignore_ascii_case(backlog))
    {
        problems.push(format!("does not have backlog label '{backlog}'"));
    }

    let has_other_assignee = effective_assignees
        .iter()
        .any(|assignee| !assignee.eq_ignore_ascii_case(my_login));
    if has_other_assignee {
        problems.push(format!(
            "is assigned to {}",
            format_assignee_list(&effective_assignees, true)
        ));
    }

    if !problems.is_empty() {
        return Ok(BacklogCheckOutcome::Ineligible {
            reason: format!(
                "GitHub issue {}#{} {}.",
                repo.slug(),
                issue_number,
                problems.join(" and ")
            ),
            snapshot,
        });
    }

    Ok(BacklogCheckOutcome::Eligible(Box::new(
        VerifiedTrackerClaim {
            connector_id: connector_id.to_owned(),
            tracker: tracker.clone(),
            source: source.clone(),
            target: VerifiedTrackerClaimTarget::GitHub {
                repo,
                issue_number,
                issue,
                me,
            },
        },
    )))
}

pub(super) fn resolve_github_issue_target(
    base: &Utf8Path,
    tracker: &TrackerConnectorConfig,
    source: &TrackerItemSource,
    github_source: Option<&GitHubTaskSource>,
) -> Result<(GitHubRepo, u64)> {
    if let Some(github) = github_source {
        return Ok((github.repo.clone(), github.issue_number));
    }
    if let Some(parsed) = parse_github_issue_url(&source.url) {
        return Ok(parsed);
    }
    let repo = match &tracker.repo {
        Some(repo) => repo.clone(),
        None => infer_repo_from_origin(base)?,
    };
    let issue_number = source
        .remote_key
        .trim()
        .strip_prefix('#')
        .unwrap_or(source.remote_key.trim())
        .parse::<u64>()
        .ok()
        .filter(|&number| number > 0)
        .ok_or_else(|| {
            anyhow!(
                "GitHub tracker source has invalid issue number '{}'",
                source.remote_key
            )
        })?;
    Ok((repo, issue_number))
}

fn verify_linear_issue(
    connector_id: &str,
    tracker: &TrackerConnectorConfig,
    source: &TrackerItemSource,
    clients: TrackerClaimApiRefs<'_>,
) -> Result<BacklogCheckOutcome> {
    let remote_id = source.remote_id.trim();
    if remote_id.is_empty() {
        bail!("Linear tracker source is missing a remote issue id");
    }
    let api = clients.linear_api()?;
    let api = api.as_api();
    let viewer = api.viewer()?;
    let viewer_id = viewer.id.trim();
    if viewer_id.is_empty() {
        bail!("Linear viewer response did not include a user id");
    }
    let issue = api.get_issue(remote_id)?;

    let remote_status = issue
        .state
        .as_ref()
        .map(|state| state.name.trim().to_owned())
        .filter(|name| !name.is_empty());
    let remote_assignees = issue
        .assignee
        .as_ref()
        .map(LinearUser::display_label)
        .filter(|label| !label.is_empty())
        .into_iter()
        .collect();
    let snapshot = RemoteIssueSnapshot {
        remote_status,
        remote_assignees,
    };

    let status_ok = match &issue.state {
        Some(state) => {
            if tracker.backlog_statuses.is_empty() {
                matches!(
                    state.state_type.trim().to_ascii_lowercase().as_str(),
                    "backlog" | "unstarted"
                )
            } else {
                tracker.backlog_statuses.iter().any(|allowed| {
                    allowed.eq_ignore_ascii_case(state.name.trim())
                        || allowed.eq_ignore_ascii_case(state.state_type.trim())
                })
            }
        }
        None => false,
    };
    let assignee_ok = issue
        .assignee
        .as_ref()
        .is_none_or(|assignee| assignee.id.trim() == viewer_id);

    if !status_ok || !assignee_ok {
        let key = if !issue.identifier.trim().is_empty() {
            issue.identifier.trim()
        } else {
            source.remote_key.trim()
        };
        let mut problems = Vec::new();
        if !status_ok {
            let status_desc = issue
                .state
                .as_ref()
                .map(|state| format!("'{}'", state.name.trim()))
                .unwrap_or_else(|| "in an unknown status".to_owned());
            problems.push(format!("is {status_desc} (not in backlog)"));
        }
        if !assignee_ok {
            let assignee = issue
                .assignee
                .as_ref()
                .map(LinearUser::display_label)
                .unwrap_or_else(|| "another user".to_owned());
            problems.push(format!("is assigned to {assignee}"));
        }
        return Ok(BacklogCheckOutcome::Ineligible {
            reason: format!("Linear issue {key} {}.", problems.join(" and ")),
            snapshot,
        });
    }

    Ok(BacklogCheckOutcome::Eligible(Box::new(
        VerifiedTrackerClaim {
            connector_id: connector_id.to_owned(),
            tracker: tracker.clone(),
            source: source.clone(),
            target: VerifiedTrackerClaimTarget::Linear { issue, viewer },
        },
    )))
}

pub(super) fn jira_issue_ref(source: &TrackerItemSource) -> Result<String> {
    let issue_ref = if !source.remote_key.trim().is_empty() {
        source.remote_key.trim().to_owned()
    } else {
        source.remote_id.trim().to_owned()
    };
    if issue_ref.is_empty() || matches!(issue_ref.as_str(), "." | "..") {
        bail!("Jira tracker source is missing a valid issue key or id");
    }
    Ok(issue_ref)
}

fn verify_jira_issue(
    base: &Utf8Path,
    connector_id: &str,
    tracker: &TrackerConnectorConfig,
    source: &TrackerItemSource,
    clients: TrackerClaimApiRefs<'_>,
) -> Result<BacklogCheckOutcome> {
    let site_url = jira_site_url(tracker, connector_id)?;
    let issue_ref = jira_issue_ref(source)?;
    let api = clients.jira_api(base, site_url)?;
    let api = api.as_api();
    let myself = api.myself()?;
    let my_account_id = myself.account_id.trim();
    if my_account_id.is_empty() {
        bail!("Jira myself response did not include an accountId");
    }
    let issue = api.get_issue(&issue_ref)?;

    let remote_status = issue
        .fields
        .status
        .as_ref()
        .map(|status| status.name.trim().to_owned())
        .filter(|name| !name.is_empty());
    let remote_assignees = issue
        .fields
        .assignee
        .as_ref()
        .map(JiraUser::display_label)
        .filter(|label| !label.is_empty())
        .into_iter()
        .collect();
    let snapshot = RemoteIssueSnapshot {
        remote_status,
        remote_assignees,
    };

    let status_ok = match &issue.fields.status {
        Some(status) => {
            if tracker.backlog_statuses.is_empty() {
                status
                    .status_category
                    .as_ref()
                    .is_some_and(|category| category.key.trim().eq_ignore_ascii_case("new"))
            } else {
                tracker
                    .backlog_statuses
                    .iter()
                    .any(|allowed| allowed.eq_ignore_ascii_case(status.name.trim()))
            }
        }
        None => false,
    };
    let assignee_ok = issue
        .fields
        .assignee
        .as_ref()
        .is_none_or(|assignee| assignee.account_id.trim() == my_account_id);

    if !status_ok || !assignee_ok {
        let key = if !issue.key.trim().is_empty() {
            issue.key.trim()
        } else {
            issue_ref.as_str()
        };
        let mut problems = Vec::new();
        if !status_ok {
            let status_desc = issue
                .fields
                .status
                .as_ref()
                .map(|status| format!("'{}'", status.name.trim()))
                .unwrap_or_else(|| "in an unknown status".to_owned());
            problems.push(format!("is {status_desc} (not in backlog)"));
        }
        if !assignee_ok {
            let assignee = issue
                .fields
                .assignee
                .as_ref()
                .map(JiraUser::display_label)
                .unwrap_or_else(|| "another user".to_owned());
            problems.push(format!("is assigned to {assignee}"));
        }
        return Ok(BacklogCheckOutcome::Ineligible {
            reason: format!("Jira issue {key} {}.", problems.join(" and ")),
            snapshot,
        });
    }

    Ok(BacklogCheckOutcome::Eligible(Box::new(
        VerifiedTrackerClaim {
            connector_id: connector_id.to_owned(),
            tracker: tracker.clone(),
            source: source.clone(),
            target: VerifiedTrackerClaimTarget::Jira {
                issue_ref,
                issue,
                myself,
            },
        },
    )))
}

pub(super) enum CreatedClaimTarget {
    GitHub {
        repo: GitHubRepo,
        issue: GitHubIssue,
    },
    Linear {
        issue: LinearIssue,
    },
    Jira {
        issue_ref: String,
        issue: JiraIssue,
    },
}

pub(super) fn build_verified_claim_for_created_issue(
    base: &Utf8Path,
    connector_id: &str,
    tracker: &TrackerConnectorConfig,
    source: &TrackerItemSource,
    created: CreatedClaimTarget,
    clients: TrackerClaimApiRefs<'_>,
) -> Result<VerifiedTrackerClaim> {
    let target = match created {
        CreatedClaimTarget::GitHub { repo, issue } => {
            let api = clients.github_api()?;
            let me = api.as_api().authenticated_user()?;
            if me.login.trim().is_empty() {
                bail!("GitHub authenticated user response did not include a login");
            }
            let issue_number = issue.number;
            VerifiedTrackerClaimTarget::GitHub {
                repo,
                issue_number,
                issue,
                me,
            }
        }
        CreatedClaimTarget::Linear { issue } => {
            let api = clients.linear_api()?;
            let viewer = api.as_api().viewer()?;
            if viewer.id.trim().is_empty() {
                bail!("Linear viewer response did not include a user id");
            }
            VerifiedTrackerClaimTarget::Linear { issue, viewer }
        }
        CreatedClaimTarget::Jira { issue_ref, issue } => {
            let site_url = jira_site_url(tracker, connector_id)?;
            let api = clients.jira_api(base, site_url)?;
            let myself = api.as_api().myself()?;
            if myself.account_id.trim().is_empty() {
                bail!("Jira myself response did not include an accountId");
            }
            VerifiedTrackerClaimTarget::Jira {
                issue_ref,
                issue,
                myself,
            }
        }
    };
    Ok(VerifiedTrackerClaim {
        connector_id: connector_id.to_owned(),
        tracker: tracker.clone(),
        source: source.clone(),
        target,
    })
}

/// Claim a newly created remote tracker issue for a task without enforcing
/// backlog-status eligibility (e.g. when the user starts a local Backlog item
/// right after Forgra created its remote issue).
pub fn claim_newly_created_tracker_issue(
    base: &Utf8Path,
    task_id: Uuid,
    clients: &TrackerClaimClients,
) -> Result<Option<TrackerClaimReport>> {
    let store = ArtifactStore::find_from(base, task_id)?;
    let metadata = store.read_metadata()?;
    if metadata.tracker_claim.is_some() {
        return Ok(None);
    }
    let Some(source) = metadata.tracker_source() else {
        return Ok(None);
    };
    let connector_id = source.connector_state_id();
    let config = load_connector_config(base)?;
    let Some(tracker) = config.trackers.get(&connector_id) else {
        return Ok(None);
    };
    if !tracker.enabled || !tracker.claim_on_start || tracker.provider != source.provider {
        return Ok(None);
    }
    let refs = clients.as_refs();
    let created = match source.provider {
        TrackerProvider::GitHub => {
            let (repo, issue_number) = resolve_github_issue_target(
                base,
                tracker,
                &source,
                metadata.github_source.as_ref(),
            )?;
            let api = refs.github_api()?;
            let issue = api.as_api().get_issue(&repo, issue_number)?;
            CreatedClaimTarget::GitHub { repo, issue }
        }
        TrackerProvider::Linear => {
            let api = refs.linear_api()?;
            let issue = api.as_api().get_issue(&source.remote_id)?;
            CreatedClaimTarget::Linear { issue }
        }
        TrackerProvider::Jira => {
            let site_url = jira_site_url(tracker, &connector_id)?;
            let issue_ref = jira_issue_ref(&source)?;
            let api = refs.jira_api(base, site_url)?;
            let issue = api.as_api().get_issue(&issue_ref)?;
            CreatedClaimTarget::Jira { issue_ref, issue }
        }
    };
    let verified = build_verified_claim_for_created_issue(
        base,
        &connector_id,
        tracker,
        &source,
        created,
        refs,
    )?;
    Ok(Some(claim_verified_remote_issue_with_refs(
        base, task_id, verified, refs,
    )))
}

pub fn claim_verified_remote_issue(
    base: &Utf8Path,
    task_id: Uuid,
    verified: VerifiedTrackerClaim,
    clients: &TrackerClaimClients,
) -> TrackerClaimReport {
    claim_verified_remote_issue_with_refs(base, task_id, verified, clients.as_refs())
}

pub(crate) fn claim_verified_remote_issue_with_refs(
    base: &Utf8Path,
    task_id: Uuid,
    verified: VerifiedTrackerClaim,
    clients: TrackerClaimApiRefs<'_>,
) -> TrackerClaimReport {
    let VerifiedTrackerClaim {
        connector_id,
        tracker,
        source,
        target,
    } = verified;

    let (mut report, remote_status_fallback) = match target {
        VerifiedTrackerClaimTarget::GitHub {
            repo,
            issue_number,
            issue,
            me,
        } => claim_github_issue(base, &tracker, &repo, issue_number, &issue, &me, clients),
        VerifiedTrackerClaimTarget::Linear { issue, viewer } => (
            claim_linear_issue(&connector_id, &tracker, &issue, &viewer, clients),
            None,
        ),
        VerifiedTrackerClaimTarget::Jira {
            issue_ref,
            issue,
            myself,
        } => {
            let effective_ref = if !issue.key.trim().is_empty() {
                issue.key.trim()
            } else {
                issue_ref.as_str()
            };
            (
                claim_jira_issue(
                    base,
                    &connector_id,
                    &tracker,
                    effective_ref,
                    &issue,
                    &myself,
                    clients,
                ),
                None,
            )
        }
    };

    for warning in &mut report.warnings {
        *warning = redact_secrets(warning);
    }

    let claimed_at = OffsetDateTime::now_utc();
    let claim = TaskTrackerClaim {
        connector_id: connector_id.clone(),
        provider: source.provider,
        remote_id: source.remote_id.clone(),
        remote_key: source.remote_key.clone(),
        url: source.url.clone(),
        status_set: report.status_set.clone(),
        assigned_to: report.assigned_to.clone(),
        claimed_at,
        warnings: report.warnings.clone(),
    };

    match ArtifactStore::find_from(base, task_id) {
        Ok(store) => {
            if let Err(error) = store.mutate_current_metadata(|current| {
                current.tracker_claim = Some(claim.clone());
                if let Some(tracker_source) = current.tracker_source.as_mut() {
                    if let Some(status) = report
                        .status_set
                        .as_ref()
                        .or(remote_status_fallback.as_ref())
                    {
                        tracker_source.remote_status = Some(status.clone());
                    }
                    if let Some(assignee) = &report.assigned_to {
                        tracker_source.remote_assignees = vec![assignee.clone()];
                    }
                }
                current.touch();
                Ok(true)
            }) {
                report.warnings.push(redact_secrets(&format!(
                    "Failed to record tracker claim in task metadata: {error:#}"
                )));
            }

            let history_message = format_claim_history_message(&source, &report);
            if let Err(error) = store.append_history_event("tracker_claim", &history_message, None)
            {
                report.warnings.push(redact_secrets(&format!(
                    "Failed to append tracker claim history event: {error:#}"
                )));
            }
        }
        Err(error) => {
            report.warnings.push(redact_secrets(&format!(
                "Failed to open task store {task_id} to record tracker claim: {error:#}"
            )));
        }
    }

    let link = TrackerClaimLink {
        provider: source.provider,
        task_id,
        remote_id: source.remote_id,
        remote_key: source.remote_key,
        url: source.url,
        status_set: report.status_set.clone(),
        assigned_to: report.assigned_to.clone(),
        claimed_at,
        warnings: report.warnings.clone(),
    };
    if let Err(error) = update_connector_state(base, &connector_id, |state| {
        if !link.warnings.is_empty() {
            state.warnings.extend_from_slice(&link.warnings);
        }
        state.claimed_item_links.insert(task_id, link);
    }) {
        report.warnings.push(redact_secrets(&format!(
            "Failed to persist tracker claim state for connector '{connector_id}': {error:#}"
        )));
    }

    report
}

fn claim_github_issue(
    base: &Utf8Path,
    tracker: &TrackerConnectorConfig,
    repo: &GitHubRepo,
    issue_number: u64,
    issue: &GitHubIssue,
    me: &GitHubUser,
    clients: TrackerClaimApiRefs<'_>,
) -> (TrackerClaimReport, Option<String>) {
    let mut report = TrackerClaimReport::default();
    let api = match clients.github_api() {
        Ok(api) => api,
        Err(error) => {
            report.warnings.push(format!(
                "Failed to initialize GitHub client while claiming {}#{issue_number}: {error:#}",
                repo.slug()
            ));
            return (report, None);
        }
    };
    let api = api.as_api();

    let my_login = me.login.trim().to_owned();
    if issue
        .effective_assignees()
        .iter()
        .any(|assignee| assignee.eq_ignore_ascii_case(&my_login))
    {
        report.assigned_to = Some(my_login);
    } else if !my_login.is_empty() {
        match api.add_issue_assignees(repo, issue_number, std::slice::from_ref(&my_login)) {
            Ok(_) => report.assigned_to = Some(my_login),
            Err(error) => report.warnings.push(format!(
                "Failed to assign GitHub issue {}#{issue_number} to @{my_login}: {error:#}",
                repo.slug()
            )),
        }
    }

    if let Some(in_progress) = tracker.in_progress_label.as_deref() {
        if issue
            .labels
            .iter()
            .any(|label| label.name.trim().eq_ignore_ascii_case(in_progress))
        {
            report.status_set = Some(in_progress.to_owned());
        } else {
            let labels = [in_progress.to_owned()];
            crate::github::ensure_github_labels_with_configured_colors(base, api, repo, &labels);
            match api.add_issue_labels(repo, issue_number, &labels) {
                Ok(_) => report.status_set = Some(in_progress.to_owned()),
                Err(error) => report.warnings.push(format!(
                    "Failed to add label '{in_progress}' to GitHub issue {}#{issue_number}: {error:#}",
                    repo.slug()
                )),
            }
        }
    }

    let mut backlog_label_removed = false;
    if let Some(backlog) = tracker.backlog_label.as_deref()
        && tracker
            .in_progress_label
            .as_deref()
            .is_none_or(|in_progress| !in_progress.eq_ignore_ascii_case(backlog))
        && let Some(existing) = issue
            .labels
            .iter()
            .find(|label| label.name.trim().eq_ignore_ascii_case(backlog))
    {
        match api.remove_issue_label(repo, issue_number, &existing.name) {
            Ok(()) => backlog_label_removed = true,
            Err(error) => report.warnings.push(format!(
                "Failed to remove backlog label '{}' from GitHub issue {}#{issue_number}: {error:#}",
                existing.name,
                repo.slug()
            )),
        }
    }

    let remote_status_fallback =
        (report.status_set.is_none() && backlog_label_removed).then(|| {
            issue
                .state
                .as_deref()
                .map(str::trim)
                .filter(|state| !state.is_empty())
                .unwrap_or("open")
                .to_owned()
        });
    (report, remote_status_fallback)
}

fn claim_linear_issue(
    connector_id: &str,
    tracker: &TrackerConnectorConfig,
    issue: &LinearIssue,
    viewer: &LinearUser,
    clients: TrackerClaimApiRefs<'_>,
) -> TrackerClaimReport {
    let mut report = TrackerClaimReport::default();
    let api = match clients.linear_api() {
        Ok(api) => api,
        Err(error) => {
            report.warnings.push(format!(
                "Failed to initialize Linear client while claiming {}: {error:#}",
                issue.identifier
            ));
            return report;
        }
    };
    let api = api.as_api();

    let team_id = match issue.team_id.clone() {
        Some(team_id) => Some(team_id),
        None => match tracker.team_id.as_deref().or(tracker.team.as_deref()) {
            Some(team_key) => match api.team_by_key_or_id(team_key) {
                Ok(team) => Some(team.id),
                Err(error) => {
                    report.warnings.push(format!(
                        "Failed to resolve Linear team for connector '{connector_id}' while claiming {}: {error:#}",
                        issue.identifier
                    ));
                    None
                }
            },
            None => {
                report.warnings.push(format!(
                    "Linear connector '{connector_id}' has no team configured to resolve workflow states for {}",
                    issue.identifier
                ));
                None
            }
        },
    };

    let target_state = if let Some(team_id) = team_id {
        match api.list_team_workflow_states(&team_id) {
            Ok(states) => {
                let selected =
                    select_linear_in_progress_state(&states, tracker.in_progress_status.as_deref())
                        .cloned();
                if selected.is_none() {
                    let expected = tracker
                        .in_progress_status
                        .as_deref()
                        .map(|name| format!("workflow state '{name}'"))
                        .unwrap_or_else(|| "a 'started' workflow state".to_owned());
                    report.warnings.push(format!(
                        "Could not find {expected} for Linear issue {}",
                        issue.identifier
                    ));
                }
                selected
            }
            Err(error) => {
                report.warnings.push(format!(
                    "Failed to list Linear workflow states while claiming {}: {error:#}",
                    issue.identifier
                ));
                None
            }
        }
    } else {
        None
    };

    let already_assigned = issue
        .assignee
        .as_ref()
        .is_some_and(|assignee| assignee.id.trim() == viewer.id.trim());
    let state_id = match &target_state {
        Some(target)
            if issue
                .state
                .as_ref()
                .is_some_and(|state| state.id == target.id) =>
        {
            report.status_set = Some(target.name.clone());
            None
        }
        Some(target) => Some(target.id.clone()),
        None => None,
    };
    let assignee_id = if already_assigned {
        report.assigned_to = Some(viewer.display_label());
        None
    } else {
        Some(viewer.id.clone())
    };

    if state_id.is_some() || assignee_id.is_some() {
        let request = UpdateLinearIssueRequest {
            issue_id: issue.id.clone(),
            state_id: state_id.clone(),
            assignee_id: assignee_id.clone(),
            added_label_ids: Vec::new(),
            ..Default::default()
        };
        match api.update_issue(&request) {
            Ok(updated) => {
                if state_id.is_some() {
                    report.status_set = updated
                        .state
                        .as_ref()
                        .map(|state| state.name.clone())
                        .or_else(|| target_state.as_ref().map(|state| state.name.clone()));
                }
                if assignee_id.is_some() {
                    report.assigned_to = updated
                        .assignee
                        .as_ref()
                        .map(LinearUser::display_label)
                        .or_else(|| Some(viewer.display_label()));
                }
            }
            Err(error) => {
                report.warnings.push(format!(
                    "Failed to update Linear issue {}: {error:#}",
                    issue.identifier
                ));
            }
        }
    }

    report
}

fn claim_jira_issue(
    base: &Utf8Path,
    connector_id: &str,
    tracker: &TrackerConnectorConfig,
    issue_ref: &str,
    issue: &JiraIssue,
    myself: &JiraUser,
    clients: TrackerClaimApiRefs<'_>,
) -> TrackerClaimReport {
    let mut report = TrackerClaimReport::default();
    let api = match jira_site_url(tracker, connector_id)
        .and_then(|site_url| clients.jira_api(base, site_url))
    {
        Ok(api) => api,
        Err(error) => {
            report.warnings.push(format!(
                "Failed to initialize Jira client while claiming {issue_ref}: {error:#}"
            ));
            return report;
        }
    };
    let api = api.as_api();

    match api.list_transitions(issue_ref) {
        Ok(transitions) => {
            if let Some(chosen) = select_jira_in_progress_transition(
                &transitions,
                tracker.in_progress_status.as_deref(),
            ) {
                if issue.fields.status.as_ref().is_some_and(|status| {
                    status
                        .name
                        .trim()
                        .eq_ignore_ascii_case(chosen.to.name.trim())
                }) {
                    report.status_set = Some(chosen.to.name.clone());
                } else {
                    match api.transition_issue(issue_ref, &chosen.id) {
                        Ok(()) => report.status_set = Some(chosen.to.name.clone()),
                        Err(error) => report.warnings.push(format!(
                            "Failed to transition Jira issue {issue_ref} to '{}': {error:#}",
                            chosen.to.name
                        )),
                    }
                }
            } else {
                let expected = tracker
                    .in_progress_status
                    .as_deref()
                    .map(|name| format!("transition to '{name}'"))
                    .unwrap_or_else(|| "an 'In Progress' transition".to_owned());
                report.warnings.push(format!(
                    "No {expected} is available for Jira issue {issue_ref}"
                ));
            }
        }
        Err(error) => {
            report.warnings.push(format!(
                "Failed to list Jira transitions for {issue_ref}: {error:#}"
            ));
        }
    }

    if issue
        .fields
        .assignee
        .as_ref()
        .is_some_and(|assignee| assignee.account_id.trim() == myself.account_id.trim())
    {
        report.assigned_to = Some(myself.display_label());
    } else {
        match api.assign_issue(issue_ref, &myself.account_id) {
            Ok(()) => report.assigned_to = Some(myself.display_label()),
            Err(error) => report.warnings.push(format!(
                "Failed to assign Jira issue {issue_ref} to {}: {error:#}",
                myself.display_label()
            )),
        }
    }

    report
}

pub(crate) fn select_linear_in_progress_state<'a>(
    states: &'a [LinearTeamWorkflowState],
    custom_status: Option<&str>,
) -> Option<&'a LinearTeamWorkflowState> {
    if let Some(custom) = custom_status
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return states
            .iter()
            .find(|state| state.name.trim().eq_ignore_ascii_case(custom));
    }
    let started: Vec<&LinearTeamWorkflowState> = states
        .iter()
        .filter(|state| state.state_type.trim().eq_ignore_ascii_case("started"))
        .collect();
    if let Some(in_progress) = started
        .iter()
        .copied()
        .find(|state| state.name.trim().eq_ignore_ascii_case("in progress"))
    {
        return Some(in_progress);
    }
    started.into_iter().min_by(|left, right| {
        let left_pos = left
            .position
            .filter(|value| !value.is_nan())
            .unwrap_or(f64::INFINITY);
        let right_pos = right
            .position
            .filter(|value| !value.is_nan())
            .unwrap_or(f64::INFINITY);
        left_pos
            .total_cmp(&right_pos)
            .then_with(|| {
                left.name
                    .to_ascii_lowercase()
                    .cmp(&right.name.to_ascii_lowercase())
            })
            .then_with(|| left.name.cmp(&right.name))
            .then_with(|| left.id.cmp(&right.id))
    })
}

pub(crate) fn select_jira_in_progress_transition<'a>(
    transitions: &'a [JiraTransition],
    custom_status: Option<&str>,
) -> Option<&'a JiraTransition> {
    if let Some(custom) = custom_status
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return transitions
            .iter()
            .find(|transition| transition.to.name.trim().eq_ignore_ascii_case(custom))
            .or_else(|| {
                transitions
                    .iter()
                    .find(|transition| transition.name.trim().eq_ignore_ascii_case(custom))
            });
    }
    transitions
        .iter()
        .find(|transition| {
            transition
                .to
                .name
                .trim()
                .eq_ignore_ascii_case("in progress")
        })
        .or_else(|| {
            transitions.iter().find(|transition| {
                transition
                    .to
                    .status_category
                    .as_ref()
                    .is_some_and(|category| {
                        category.key.trim().eq_ignore_ascii_case("indeterminate")
                    })
            })
        })
        .or_else(|| {
            transitions
                .iter()
                .find(|transition| transition.name.trim().eq_ignore_ascii_case("in progress"))
        })
}

pub fn update_backlog_item_remote_snapshot(
    base: &Utf8Path,
    task_id: Uuid,
    snapshot: &RemoteIssueSnapshot,
) -> Result<bool> {
    ArtifactStore::with_locked_backlog_task(base, task_id, |root, mut metadata| {
        let Some(source) = metadata.tracker_source.as_mut() else {
            return Ok(false);
        };
        if source.remote_status == snapshot.remote_status
            && source.remote_assignees == snapshot.remote_assignees
        {
            return Ok(false);
        }
        source.remote_status.clone_from(&snapshot.remote_status);
        source
            .remote_assignees
            .clone_from(&snapshot.remote_assignees);
        metadata.touch();
        write_json(task_metadata_path(root), &metadata)?;
        Ok(true)
    })
}

fn format_assignee_list(assignees: &[String], prefix_at: bool) -> String {
    assignees
        .iter()
        .map(|name| {
            let trimmed = name.trim();
            if prefix_at && !trimmed.starts_with('@') {
                format!("@{trimmed}")
            } else {
                trimmed.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_claim_history_message(source: &TrackerItemSource, report: &TrackerClaimReport) -> String {
    let mut parts = Vec::new();
    if let Some(status) = &report.status_set {
        parts.push(format!("status={status}"));
    }
    if let Some(assignee) = &report.assigned_to {
        parts.push(format!("assignee={assignee}"));
    }
    let summary = if parts.is_empty() {
        "no remote changes applied".to_owned()
    } else {
        parts.join(", ")
    };
    if report.warnings.is_empty() {
        format!("Claimed {} ({summary})", source.source_chip())
    } else {
        format!(
            "Claimed {} ({summary}) with warnings: {}",
            source.source_chip(),
            report.warnings.join("; ")
        )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    use anyhow::bail;

    use super::*;
    use crate::artifacts::{TaskKind, TaskMetadata, TaskStatus};
    use crate::connectors::{
        ConnectorConfig, CreateJiraIssueRequest, CreateLinearIssueRequest, JiraIssueFields,
        JiraStatus, JiraStatusCategory, LinearIssueLabel, LinearTeam, LinearWorkflowState,
        load_connector_state, save_connector_config,
    };
    use crate::github::{
        CreateGitHubIssueRequest, CreateGitHubPullRequestRequest, GitHubIssueComment, GitHubLabel,
        GitHubPullRequest, GitHubPullRequestAttachmentOutcome,
        GitHubPullRequestWithAttachmentsRequest, GitHubRepository,
    };
    use crate::test_support::temp_utf8_dir;

    #[derive(Default)]
    struct MockGitHub {
        user: Mutex<Option<GitHubUser>>,
        issue: Mutex<Option<GitHubIssue>>,
        assigned: Mutex<Vec<(GitHubRepo, u64, Vec<String>)>>,
        created_labels: Mutex<Vec<(GitHubRepo, String, String)>>,
        added_labels: Mutex<Vec<(GitHubRepo, u64, Vec<String>)>>,
        removed_labels: Mutex<Vec<(GitHubRepo, u64, String)>>,
        call_order: Mutex<Vec<String>>,
        assign_err: Option<String>,
        create_label_err: Option<String>,
        add_label_err: Option<String>,
        remove_label_err: Option<String>,
    }

    impl GitHubApi for MockGitHub {
        fn authenticated_user(&self) -> Result<GitHubUser> {
            Ok(self.user.lock().unwrap().clone().unwrap_or(GitHubUser {
                login: "alice".to_owned(),
            }))
        }

        fn get_issue(&self, _repo: &GitHubRepo, _issue_number: u64) -> Result<GitHubIssue> {
            self.issue
                .lock()
                .unwrap()
                .clone()
                .ok_or_else(|| anyhow!("missing issue"))
        }

        fn add_issue_assignees(
            &self,
            repo: &GitHubRepo,
            issue_number: u64,
            assignees: &[String],
        ) -> Result<GitHubIssue> {
            if let Some(err) = &self.assign_err {
                bail!("{err}");
            }
            self.assigned
                .lock()
                .unwrap()
                .push((repo.clone(), issue_number, assignees.to_vec()));
            self.get_issue(repo, issue_number)
        }

        fn add_issue_labels(
            &self,
            repo: &GitHubRepo,
            issue_number: u64,
            labels: &[String],
        ) -> Result<Vec<GitHubLabel>> {
            self.call_order
                .lock()
                .unwrap()
                .push("add_issue_labels".to_owned());
            if let Some(err) = &self.add_label_err {
                bail!("{err}");
            }
            self.added_labels
                .lock()
                .unwrap()
                .push((repo.clone(), issue_number, labels.to_vec()));
            Ok(labels
                .iter()
                .cloned()
                .map(|name| GitHubLabel {
                    name,
                    color: None,
                    description: None,
                })
                .collect())
        }

        fn create_label(&self, repo: &GitHubRepo, name: &str, color_hex: &str) -> Result<()> {
            self.call_order
                .lock()
                .unwrap()
                .push(format!("create_label:{name}:{color_hex}"));
            self.created_labels.lock().unwrap().push((
                repo.clone(),
                name.to_owned(),
                color_hex.to_owned(),
            ));
            if let Some(err) = &self.create_label_err {
                bail!("{err}");
            }
            Ok(())
        }

        fn remove_issue_label(
            &self,
            repo: &GitHubRepo,
            issue_number: u64,
            label: &str,
        ) -> Result<()> {
            if let Some(err) = &self.remove_label_err {
                bail!("{err}");
            }
            self.removed_labels.lock().unwrap().push((
                repo.clone(),
                issue_number,
                label.to_owned(),
            ));
            Ok(())
        }

        fn list_repository_labels(&self, _repo: &GitHubRepo) -> Result<Vec<GitHubLabel>> {
            Ok(Vec::new())
        }

        fn list_open_issues(&self, _repo: &GitHubRepo) -> Result<Vec<GitHubIssue>> {
            Ok(Vec::new())
        }
        fn create_issue(
            &self,
            _repo: &GitHubRepo,
            _request: &CreateGitHubIssueRequest,
        ) -> Result<GitHubIssue> {
            bail!("unused")
        }
        fn update_issue(
            &self,
            _repo: &GitHubRepo,
            _issue_number: u64,
            _request: &crate::github::UpdateGitHubIssueRequest,
        ) -> Result<GitHubIssue> {
            bail!("unused")
        }
        fn repository(&self, _repo: &GitHubRepo) -> Result<GitHubRepository> {
            bail!("unused")
        }
        fn list_open_pull_requests_for_branch(
            &self,
            _repo: &GitHubRepo,
            _branch: &str,
        ) -> Result<Vec<GitHubPullRequest>> {
            bail!("unused")
        }
        fn create_pull_request(
            &self,
            _repo: &GitHubRepo,
            _request: &CreateGitHubPullRequestRequest,
        ) -> Result<GitHubPullRequest> {
            bail!("unused")
        }
        fn update_pull_request(
            &self,
            _repo: &GitHubRepo,
            _number: u64,
            _request: &CreateGitHubPullRequestRequest,
        ) -> Result<GitHubPullRequest> {
            bail!("unused")
        }
        fn close_issue(&self, _repo: &GitHubRepo, _issue_number: u64) -> Result<GitHubIssue> {
            bail!("unused")
        }
        fn create_issue_comment(
            &self,
            _repo: &GitHubRepo,
            _issue_number: u64,
            _body: &str,
        ) -> Result<GitHubIssueComment> {
            bail!("unused")
        }
        fn update_issue_comment(
            &self,
            _repo: &GitHubRepo,
            _comment_id: u64,
            _body: &str,
        ) -> Result<Option<GitHubIssueComment>> {
            bail!("unused")
        }
        fn get_pull_request_body(
            &self,
            _repo: &GitHubRepo,
            _number: u64,
        ) -> Result<Option<String>> {
            bail!("unused")
        }
        fn create_pull_request_with_attachments(
            &self,
            _repo: &GitHubRepo,
            _request: &GitHubPullRequestWithAttachmentsRequest,
        ) -> Result<GitHubPullRequestAttachmentOutcome> {
            bail!("unused")
        }
        fn update_pull_request_with_attachments(
            &self,
            _repo: &GitHubRepo,
            _number: u64,
            _request: &GitHubPullRequestWithAttachmentsRequest,
        ) -> Result<GitHubPullRequestAttachmentOutcome> {
            bail!("unused")
        }
    }

    #[derive(Default)]
    struct MockLinear {
        viewer: Mutex<Option<LinearUser>>,
        issue: Mutex<Option<LinearIssue>>,
        states: Mutex<Vec<LinearTeamWorkflowState>>,
        states_err: Option<String>,
        updates: Mutex<Vec<UpdateLinearIssueRequest>>,
        update_err: Option<String>,
    }

    impl LinearApi for MockLinear {
        fn viewer(&self) -> Result<LinearUser> {
            Ok(self.viewer.lock().unwrap().clone().unwrap_or(LinearUser {
                id: "u-alice".to_owned(),
                name: Some("Alice".to_owned()),
                email: None,
            }))
        }

        fn get_issue(&self, _issue_id: &str) -> Result<LinearIssue> {
            self.issue
                .lock()
                .unwrap()
                .clone()
                .ok_or_else(|| anyhow!("missing issue"))
        }

        fn list_team_workflow_states(
            &self,
            _team_id: &str,
        ) -> Result<Vec<LinearTeamWorkflowState>> {
            if let Some(err) = &self.states_err {
                bail!("{err}");
            }
            Ok(self.states.lock().unwrap().clone())
        }

        fn update_issue(&self, request: &UpdateLinearIssueRequest) -> Result<LinearIssue> {
            if let Some(err) = &self.update_err {
                bail!("{err}");
            }
            self.updates.lock().unwrap().push(request.clone());
            let mut issue = self.get_issue(&request.issue_id)?;
            if let Some(state_id) = &request.state_id {
                let state = self
                    .states
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|s| &s.id == state_id)
                    .cloned();
                issue.state = Some(LinearWorkflowState {
                    id: state_id.clone(),
                    name: state
                        .as_ref()
                        .map(|s| s.name.clone())
                        .unwrap_or_else(|| "In Progress".to_owned()),
                    state_type: state
                        .as_ref()
                        .map(|s| s.state_type.clone())
                        .unwrap_or_else(|| "started".to_owned()),
                });
            }
            if request.assignee_id.is_some() {
                issue.assignee = Some(self.viewer()?);
            }
            Ok(issue)
        }

        fn team_by_key_or_id(&self, _key_or_id: &str) -> Result<LinearTeam> {
            Ok(LinearTeam {
                id: "team-1".to_owned(),
                key: Some("ENG".to_owned()),
            })
        }
        fn list_open_issues(&self, _team_id: &str) -> Result<Vec<LinearIssue>> {
            Ok(Vec::new())
        }
        fn list_issue_labels(&self, _team_id: &str) -> Result<Vec<LinearIssueLabel>> {
            Ok(Vec::new())
        }
        fn create_issue(&self, _request: &CreateLinearIssueRequest) -> Result<LinearIssue> {
            bail!("unused")
        }
        fn create_comment(
            &self,
            _issue_id: &str,
            _body: &str,
        ) -> Result<super::super::linear::LinearComment> {
            bail!("unused")
        }
        fn update_comment(
            &self,
            _comment_id: &str,
            _body: &str,
        ) -> Result<Option<super::super::linear::LinearComment>> {
            bail!("unused")
        }
    }

    #[derive(Default)]
    struct MockJira {
        myself: Mutex<Option<JiraUser>>,
        issue: Mutex<Option<JiraIssue>>,
        transitions: Mutex<Vec<JiraTransition>>,
        transitioned: Mutex<Vec<(String, String)>>,
        assigned: Mutex<Vec<(String, String)>>,
        transition_err: Option<String>,
        assign_err: Option<String>,
    }

    impl JiraApi for MockJira {
        fn myself(&self) -> Result<JiraUser> {
            Ok(self.myself.lock().unwrap().clone().unwrap_or(JiraUser {
                account_id: "acct-alice".to_owned(),
                display_name: Some("Alice".to_owned()),
                email_address: None,
            }))
        }

        fn get_issue(&self, _issue_id_or_key: &str) -> Result<JiraIssue> {
            self.issue
                .lock()
                .unwrap()
                .clone()
                .ok_or_else(|| anyhow!("missing issue"))
        }

        fn list_transitions(&self, _issue_id_or_key: &str) -> Result<Vec<JiraTransition>> {
            Ok(self.transitions.lock().unwrap().clone())
        }

        fn transition_issue(&self, issue_id_or_key: &str, transition_id: &str) -> Result<()> {
            if let Some(err) = &self.transition_err {
                bail!("{err}");
            }
            self.transitioned
                .lock()
                .unwrap()
                .push((issue_id_or_key.to_owned(), transition_id.to_owned()));
            Ok(())
        }

        fn assign_issue(&self, issue_id_or_key: &str, account_id: &str) -> Result<()> {
            if let Some(err) = &self.assign_err {
                bail!("{err}");
            }
            self.assigned
                .lock()
                .unwrap()
                .push((issue_id_or_key.to_owned(), account_id.to_owned()));
            Ok(())
        }

        fn search_issues(&self, _jql: &str) -> Result<Vec<JiraIssue>> {
            Ok(Vec::new())
        }
        fn create_issue(&self, _request: &CreateJiraIssueRequest) -> Result<JiraIssue> {
            bail!("unused")
        }
        fn update_issue(
            &self,
            _issue_id_or_key: &str,
            _request: &super::super::jira::UpdateJiraIssueRequest,
        ) -> Result<()> {
            bail!("unused")
        }
        fn create_comment(
            &self,
            _issue_id_or_key: &str,
            _body: &serde_json::Value,
        ) -> Result<super::super::jira::JiraComment> {
            bail!("unused")
        }
        fn update_comment(
            &self,
            _issue_id_or_key: &str,
            _comment_id: &str,
            _body: &serde_json::Value,
        ) -> Result<Option<super::super::jira::JiraComment>> {
            bail!("unused")
        }
        fn add_issue_labels(&self, _issue_id_or_key: &str, _labels: &[String]) -> Result<()> {
            bail!("unused")
        }
    }

    fn base_tracker(provider: TrackerProvider) -> TrackerConnectorConfig {
        TrackerConnectorConfig {
            enabled: true,
            provider,
            sync_interval_minutes: 15,
            default_workflow_id: "ask".to_owned(),
            auto_start_label: None,
            claim_on_start: true,
            create_for_local_tasks: true,
            backlog_statuses: Vec::new(),
            in_progress_status: None,
            backlog_label: None,
            in_progress_label: None,
            repo: (provider == TrackerProvider::GitHub)
                .then(|| GitHubRepo::parse("owner/repo").unwrap()),
            team: (provider == TrackerProvider::Linear).then(|| "ENG".to_owned()),
            team_id: None,
            default_issue_create_labels: Vec::new(),
            default_create_labels: Vec::new(),
            site_url: (provider == TrackerProvider::Jira)
                .then(|| "https://example.atlassian.net".to_owned()),
            project_key: (provider == TrackerProvider::Jira).then(|| "FGR".to_owned()),
            sync_jql: None,
            issue_type: None,
            create_fields: BTreeMap::new(),
        }
    }

    fn save_tracker(root: &Utf8Path, id: &str, tracker: TrackerConnectorConfig) {
        let mut config = ConnectorConfig::default();
        config.trackers.insert(id.to_owned(), tracker);
        save_connector_config(root, &config).unwrap();
    }

    fn create_task_for_claim(root: &Utf8Path, source: TrackerItemSource) -> Uuid {
        let mut metadata =
            TaskMetadata::new("ask", root.to_path_buf(), None, TaskKind::Workflow, 1);
        metadata.status = TaskStatus::Queued;
        metadata.tracker_source = Some(source);
        let id = metadata.id;
        ArtifactStore::create(root, &metadata).unwrap();
        id
    }

    #[test]
    fn verify_skips_disabled_missing_or_opted_out_connectors() {
        let (_temp, root) = temp_utf8_dir();
        let source = TrackerItemSource {
            connector_id: Some("github".to_owned()),
            provider: TrackerProvider::GitHub,
            remote_id: "1".to_owned(),
            remote_key: "1".to_owned(),
            url: "https://github.com/owner/repo/issues/1".to_owned(),
            original_labels: Vec::new(),
            labels: Vec::new(),
            label_colors: BTreeMap::new(),
            remote_status: None,
            remote_assignees: Vec::new(),
            locally_created: false,
        };
        // Missing connector -> Skipped without touching API.
        let outcome =
            verify_tracker_issue_in_backlog(&root, &source, None, &TrackerClaimClients::default())
                .unwrap();
        assert!(matches!(outcome, BacklogCheckOutcome::Skipped { .. }));

        // Disabled connector -> Skipped.
        let mut disabled = base_tracker(TrackerProvider::GitHub);
        disabled.enabled = false;
        save_tracker(&root, "github", disabled);
        let outcome =
            verify_tracker_issue_in_backlog(&root, &source, None, &TrackerClaimClients::default())
                .unwrap();
        assert!(matches!(outcome, BacklogCheckOutcome::Skipped { .. }));

        // Opted-out claim_on_start = false -> Skipped.
        let mut opted_out = base_tracker(TrackerProvider::GitHub);
        opted_out.claim_on_start = false;
        save_tracker(&root, "github", opted_out);
        let outcome =
            verify_tracker_issue_in_backlog(&root, &source, None, &TrackerClaimClients::default())
                .unwrap();
        assert!(matches!(outcome, BacklogCheckOutcome::Skipped { .. }));
    }

    #[test]
    fn github_eligibility_and_claim_labels_partial_failure_and_persistence() {
        let (_temp, root) = temp_utf8_dir();
        let mut tracker = base_tracker(TrackerProvider::GitHub);
        tracker.backlog_label = Some("Backlog".to_owned());
        tracker.in_progress_label = Some("In Progress".to_owned());
        save_tracker(&root, "github", tracker);

        let source = TrackerItemSource {
            connector_id: Some("github".to_owned()),
            provider: TrackerProvider::GitHub,
            remote_id: "42".to_owned(),
            remote_key: "42".to_owned(),
            url: "https://github.com/owner/repo/issues/42".to_owned(),
            original_labels: vec!["backlog".to_owned()],
            labels: vec!["backlog".to_owned()],
            label_colors: BTreeMap::new(),
            remote_status: None,
            remote_assignees: Vec::new(),
            locally_created: false,
        };

        let make_issue = |state: &str, labels: &[&str], assignees: &[&str], pr: bool| GitHubIssue {
            id: 42,
            number: 42,
            title: "Task".to_owned(),
            body: None,
            html_url: "https://github.com/owner/repo/issues/42".to_owned(),
            labels: labels
                .iter()
                .map(|name| GitHubLabel {
                    name: (*name).to_owned(),
                    color: None,
                    description: None,
                })
                .collect(),
            pull_request: pr.then(|| serde_json::json!({})),
            state: Some(state.to_owned()),
            assignee: assignees.first().map(|login| GitHubUser {
                login: (*login).to_owned(),
            }),
            assignees: assignees
                .iter()
                .map(|login| GitHubUser {
                    login: (*login).to_owned(),
                })
                .collect(),
        };

        let gh = Arc::new(MockGitHub::default());
        let clients = TrackerClaimClients::default().with_github(gh.clone());

        // Ineligible: closed, PR, co-assigned with teammate, missing backlog_label, has in_progress_label.
        for (issue, expected_substr) in [
            (make_issue("closed", &["backlog"], &[], false), "closed"),
            (make_issue("open", &["backlog"], &[], true), "pull request"),
            (
                make_issue("open", &["backlog"], &["alice", "bob"], false),
                "@bob",
            ),
            (
                make_issue("open", &[], &[], false),
                "does not have backlog label",
            ),
            (
                make_issue("open", &["backlog", "in progress"], &[], false),
                "already has in-progress label",
            ),
        ] {
            *gh.issue.lock().unwrap() = Some(issue);
            let outcome = verify_tracker_issue_in_backlog(&root, &source, None, &clients).unwrap();
            match outcome {
                BacklogCheckOutcome::Ineligible { reason, .. } => {
                    assert!(reason.contains(expected_substr), "{reason}");
                }
                other => panic!("expected ineligible ({expected_substr}), got {other:?}"),
            }
        }

        // Eligible: open, has backlog label (case-insensitive), assigned only to self ("ALICE").
        *gh.issue.lock().unwrap() = Some(make_issue("open", &["backlog"], &["ALICE"], false));
        let verified =
            match verify_tracker_issue_in_backlog(&root, &source, None, &clients).unwrap() {
                BacklogCheckOutcome::Eligible(v) => *v,
                other => panic!("expected eligible, got {other:?}"),
            };
        let task_id = create_task_for_claim(&root, source.clone());
        let report = claim_verified_remote_issue(&root, task_id, verified, &clients);
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert_eq!(report.assigned_to.as_deref(), Some("alice"));
        assert_eq!(report.status_set.as_deref(), Some("In Progress"));
        // Already assigned to self -> no redundant assign call.
        assert!(gh.assigned.lock().unwrap().is_empty());
        assert_eq!(
            gh.added_labels.lock().unwrap()[0].2,
            vec!["In Progress".to_owned()]
        );
        // Removes using the exact existing label name ("backlog").
        assert_eq!(gh.removed_labels.lock().unwrap()[0].2, "backlog");

        // Durable task metadata, history, and connector state verified + preserved across runtime writes.
        let store = ArtifactStore::open(&root, task_id).unwrap();
        let mut stale_meta = store.read_metadata().unwrap();
        assert_eq!(
            stale_meta
                .tracker_claim
                .as_ref()
                .and_then(|c| c.status_set.as_deref()),
            Some("In Progress")
        );
        assert_eq!(
            stale_meta
                .tracker_source
                .as_ref()
                .and_then(|s| s.remote_status.as_deref()),
            Some("In Progress")
        );
        assert_eq!(
            stale_meta
                .tracker_source
                .as_ref()
                .map(|s| s.remote_assignees.clone()),
            Some(vec!["alice".to_owned()])
        );
        // Simulate concurrent runner write without tracker_claim: must preserve claim!
        stale_meta.tracker_claim = None;
        stale_meta.tracker_source.as_mut().unwrap().remote_status = None;
        store
            .write_runtime_metadata_preserving_user_fields(&mut stale_meta)
            .unwrap();
        let reloaded = store.read_metadata().unwrap();
        assert!(reloaded.tracker_claim.is_some());
        assert_eq!(
            reloaded
                .tracker_source
                .as_ref()
                .and_then(|s| s.remote_status.as_deref()),
            Some("In Progress")
        );

        let state = load_connector_state(&root, "github").unwrap();
        assert_eq!(
            state.claimed_item_links[&task_id].status_set.as_deref(),
            Some("In Progress")
        );
        assert!(store.root().join("history/event-0001.json").exists());

        // Partial failure (remove fails, assign fails) collects redacted warnings without blocking.
        let gh_partial = Arc::new(MockGitHub {
            issue: Mutex::new(Some(make_issue("open", &["backlog"], &[], false))),
            assign_err: Some("forbidden ghp_secret123456789012345678901234567890".to_owned()),
            remove_label_err: Some("permission denied".to_owned()),
            ..MockGitHub::default()
        });
        let partial_clients = TrackerClaimClients::default().with_github(gh_partial.clone());
        let verified = match verify_tracker_issue_in_backlog(&root, &source, None, &partial_clients)
            .unwrap()
        {
            BacklogCheckOutcome::Eligible(v) => *v,
            other => panic!("expected eligible, got {other:?}"),
        };
        let task_id2 = create_task_for_claim(&root, source.clone());
        let report = claim_verified_remote_issue(&root, task_id2, verified, &partial_clients);
        assert_eq!(report.status_set.as_deref(), Some("In Progress"));
        assert_eq!(report.assigned_to, None);
        assert_eq!(report.warnings.len(), 2, "{:?}", report.warnings);
        assert!(
            report
                .warnings
                .iter()
                .all(|w| !w.contains("ghp_secret123456789012345678901234567890")),
            "secrets in claim warnings must be redacted: {:?}",
            report.warnings
        );

        // Removing backlog_label without in_progress_label clears stale backlog remote_status to "open".
        let mut backlog_only_tracker = base_tracker(TrackerProvider::GitHub);
        backlog_only_tracker.backlog_label = Some("Backlog".to_owned());
        save_tracker(&root, "github", backlog_only_tracker);
        let gh_backlog_only = Arc::new(MockGitHub {
            issue: Mutex::new(Some(make_issue("open", &["backlog"], &[], false))),
            ..MockGitHub::default()
        });
        let backlog_only_clients =
            TrackerClaimClients::default().with_github(gh_backlog_only.clone());
        let verified =
            match verify_tracker_issue_in_backlog(&root, &source, None, &backlog_only_clients)
                .unwrap()
            {
                BacklogCheckOutcome::Eligible(v) => *v,
                other => panic!("expected eligible, got {other:?}"),
            };
        let mut source_with_backlog = source.clone();
        source_with_backlog.remote_status = Some("backlog".to_owned());
        let task_id3 = create_task_for_claim(&root, source_with_backlog);
        let report = claim_verified_remote_issue(&root, task_id3, verified, &backlog_only_clients);
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert_eq!(report.status_set, None);
        assert_eq!(report.assigned_to.as_deref(), Some("alice"));
        let meta3 = ArtifactStore::open(&root, task_id3)
            .unwrap()
            .read_metadata()
            .unwrap();
        assert_eq!(
            meta3
                .tracker_source
                .as_ref()
                .and_then(|s| s.remote_status.as_deref()),
            Some("open")
        );

        // Same backlog_label == in_progress_label (case-insensitive) must NOT remove the label.
        let mut same_label_tracker = base_tracker(TrackerProvider::GitHub);
        same_label_tracker.backlog_label = Some("work".to_owned());
        same_label_tracker.in_progress_label = Some("WORK".to_owned());
        let gh_same = Arc::new(MockGitHub {
            issue: Mutex::new(Some(make_issue("open", &["work"], &[], false))),
            ..MockGitHub::default()
        });
        let (same_report, _) = claim_github_issue(
            &root,
            &same_label_tracker,
            &GitHubRepo::parse("owner/repo").unwrap(),
            42,
            &make_issue("open", &["work"], &[], false),
            &GitHubUser {
                login: "alice".to_owned(),
            },
            TrackerClaimApiRefs {
                github: Some(gh_same.as_ref()),
                ..TrackerClaimApiRefs::default()
            },
        );
        assert!(
            same_report.warnings.is_empty(),
            "{:?}",
            same_report.warnings
        );
        assert!(gh_same.removed_labels.lock().unwrap().is_empty());

        // Blank authenticated GitHub login is rejected at verification boundary.
        let gh_blank = Arc::new(MockGitHub {
            user: Mutex::new(Some(GitHubUser {
                login: "   ".to_owned(),
            })),
            issue: Mutex::new(Some(make_issue("open", &["backlog"], &[], false))),
            ..MockGitHub::default()
        });
        assert!(
            verify_tracker_issue_in_backlog(
                &root,
                &source,
                None,
                &TrackerClaimClients::default().with_github(gh_blank),
            )
            .is_err()
        );
    }

    #[test]
    fn linear_eligibility_state_selection_and_assign_only_fallback() {
        let (_temp, root) = temp_utf8_dir();
        save_tracker(&root, "linear", base_tracker(TrackerProvider::Linear));
        let source = TrackerItemSource {
            connector_id: Some("linear".to_owned()),
            provider: TrackerProvider::Linear,
            remote_id: "lin-1".to_owned(),
            remote_key: "ENG-10".to_owned(),
            url: "https://linear.app/acme/issue/ENG-10".to_owned(),
            original_labels: Vec::new(),
            labels: Vec::new(),
            label_colors: BTreeMap::new(),
            remote_status: None,
            remote_assignees: Vec::new(),
            locally_created: false,
        };

        let linear = Arc::new(MockLinear {
            states: Mutex::new(vec![
                LinearTeamWorkflowState {
                    id: "s-review".to_owned(),
                    name: "In Review".to_owned(),
                    state_type: "started".to_owned(),
                    position: Some(1.0),
                },
                LinearTeamWorkflowState {
                    id: "s-prog".to_owned(),
                    name: "In Progress".to_owned(),
                    state_type: "started".to_owned(),
                    position: Some(2.0),
                },
            ]),
            ..MockLinear::default()
        });
        let clients = TrackerClaimClients::default().with_linear(linear.clone());

        // Ineligible: started state & assigned to Bob.
        *linear.issue.lock().unwrap() = Some(LinearIssue {
            id: "lin-1".to_owned(),
            identifier: "ENG-10".to_owned(),
            title: "Task".to_owned(),
            description: None,
            url: None,
            labels: Vec::new(),
            state: Some(LinearWorkflowState {
                id: "s-prog".to_owned(),
                name: "In Progress".to_owned(),
                state_type: "started".to_owned(),
            }),
            assignee: Some(LinearUser {
                id: "u-bob".to_owned(),
                name: Some("Bob".to_owned()),
                email: None,
            }),
            team_id: Some("team-1".to_owned()),
        });
        match verify_tracker_issue_in_backlog(&root, &source, None, &clients).unwrap() {
            BacklogCheckOutcome::Ineligible { reason, snapshot } => {
                assert!(reason.contains("In Progress"), "{reason}");
                assert!(reason.contains("Bob"), "{reason}");
                assert_eq!(snapshot.remote_status.as_deref(), Some("In Progress"));
                assert_eq!(snapshot.remote_assignees, vec!["Bob"]);
            }
            other => panic!("expected ineligible, got {other:?}"),
        }

        // Eligible: unstarted + unassigned -> prefers "In Progress" over lower-position "In Review" in one update.
        *linear.issue.lock().unwrap() = Some(LinearIssue {
            id: "lin-1".to_owned(),
            identifier: "ENG-10".to_owned(),
            title: "Task".to_owned(),
            description: None,
            url: None,
            labels: Vec::new(),
            state: Some(LinearWorkflowState {
                id: "s-todo".to_owned(),
                name: "Todo".to_owned(),
                state_type: "unstarted".to_owned(),
            }),
            assignee: None,
            team_id: Some("team-1".to_owned()),
        });
        let verified =
            match verify_tracker_issue_in_backlog(&root, &source, None, &clients).unwrap() {
                BacklogCheckOutcome::Eligible(v) => *v,
                other => panic!("expected eligible, got {other:?}"),
            };
        let task_id = create_task_for_claim(&root, source.clone());
        let report = claim_verified_remote_issue(&root, task_id, verified, &clients);
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert_eq!(report.status_set.as_deref(), Some("In Progress"));
        assert_eq!(report.assigned_to.as_deref(), Some("Alice"));
        let updates = linear.updates.lock().unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].state_id.as_deref(), Some("s-prog"));
        assert_eq!(updates[0].assignee_id.as_deref(), Some("u-alice"));
        drop(updates);

        // Fallback to lowest position when "In Progress" is absent.
        let states = vec![
            LinearTeamWorkflowState {
                id: "s-late".to_owned(),
                name: "Doing".to_owned(),
                state_type: "started".to_owned(),
                position: Some(5.0),
            },
            LinearTeamWorkflowState {
                id: "s-early".to_owned(),
                name: "Active".to_owned(),
                state_type: "started".to_owned(),
                position: Some(1.0),
            },
        ];
        assert_eq!(
            select_linear_in_progress_state(&states, None).map(|s| s.id.as_str()),
            Some("s-early")
        );

        // When state list fails, Linear claim warns AND still assigns viewer.
        let linear_err = Arc::new(MockLinear {
            issue: Mutex::new(linear.issue.lock().unwrap().clone()),
            states_err: Some("states unavailable".to_owned()),
            ..MockLinear::default()
        });
        let err_clients = TrackerClaimClients::default().with_linear(linear_err.clone());
        let verified =
            match verify_tracker_issue_in_backlog(&root, &source, None, &err_clients).unwrap() {
                BacklogCheckOutcome::Eligible(v) => *v,
                other => panic!("expected eligible, got {other:?}"),
            };
        let task_id2 = create_task_for_claim(&root, source);
        let report = claim_verified_remote_issue(&root, task_id2, verified, &err_clients);
        assert_eq!(report.status_set, None);
        assert_eq!(report.assigned_to.as_deref(), Some("Alice"));
        assert_eq!(report.warnings.len(), 1);
        let updates = linear_err.updates.lock().unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].state_id, None);
        assert_eq!(updates[0].assignee_id.as_deref(), Some("u-alice"));
    }

    #[test]
    fn jira_eligibility_transition_precedence_and_independent_assignment() {
        let (_temp, root) = temp_utf8_dir();
        let mut tracker = base_tracker(TrackerProvider::Jira);
        tracker.backlog_statuses = vec!["Queued".to_owned()];
        save_tracker(&root, "jira", tracker);
        let source = TrackerItemSource {
            connector_id: Some("jira".to_owned()),
            provider: TrackerProvider::Jira,
            remote_id: "10010".to_owned(),
            remote_key: "FGR-10".to_owned(),
            url: "https://example.atlassian.net/browse/FGR-10".to_owned(),
            original_labels: Vec::new(),
            labels: Vec::new(),
            label_colors: BTreeMap::new(),
            remote_status: None,
            remote_assignees: Vec::new(),
            locally_created: false,
        };

        let transitions = vec![
            JiraTransition {
                id: "11".to_owned(),
                name: "Begin".to_owned(),
                to: JiraStatus {
                    name: "Working".to_owned(),
                    status_category: Some(JiraStatusCategory {
                        key: "indeterminate".to_owned(),
                        name: None,
                    }),
                },
            },
            JiraTransition {
                id: "21".to_owned(),
                name: "Start".to_owned(),
                to: JiraStatus {
                    name: "In Progress".to_owned(),
                    status_category: Some(JiraStatusCategory {
                        key: "indeterminate".to_owned(),
                        name: None,
                    }),
                },
            },
        ];
        assert_eq!(
            select_jira_in_progress_transition(&transitions, None).map(|t| t.id.as_str()),
            Some("21")
        );
        assert_eq!(
            select_jira_in_progress_transition(&transitions[..1], None).map(|t| t.id.as_str()),
            Some("11")
        );
        assert_eq!(
            select_jira_in_progress_transition(&transitions, Some("Begin")).map(|t| t.id.as_str()),
            Some("11")
        );

        let jira = Arc::new(MockJira {
            issue: Mutex::new(Some(JiraIssue {
                id: "10010".to_owned(),
                key: "FGR-10".to_owned(),
                fields: JiraIssueFields {
                    summary: "Task".to_owned(),
                    description: None,
                    labels: Vec::new(),
                    status: Some(JiraStatus {
                        name: "Queued".to_owned(),
                        status_category: Some(JiraStatusCategory {
                            key: "indeterminate".to_owned(),
                            name: None,
                        }),
                    }),
                    assignee: None,
                },
            })),
            transitions: Mutex::new(transitions),
            transition_err: Some("workflow rule blocked".to_owned()),
            ..MockJira::default()
        });
        let clients = TrackerClaimClients::default().with_jira(jira.clone());
        let verified =
            match verify_tracker_issue_in_backlog(&root, &source, None, &clients).unwrap() {
                BacklogCheckOutcome::Eligible(v) => *v,
                other => panic!("expected eligible via custom backlog_statuses, got {other:?}"),
            };
        let task_id = create_task_for_claim(&root, source.clone());
        let report = claim_verified_remote_issue(&root, task_id, verified, &clients);
        // Transition failed -> warning recorded, but assignment still succeeded independently!
        assert_eq!(report.status_set, None);
        assert_eq!(report.assigned_to.as_deref(), Some("Alice"));
        assert_eq!(report.warnings.len(), 1);
        assert_eq!(
            jira.assigned.lock().unwrap().as_slice(),
            &[("FGR-10".to_owned(), "acct-alice".to_owned())]
        );

        // Blank Jira myself accountId or moved issue key edge cases.
        let jira_blank = Arc::new(MockJira {
            myself: Mutex::new(Some(JiraUser {
                account_id: "  ".to_owned(),
                display_name: Some("Alice".to_owned()),
                email_address: None,
            })),
            issue: Mutex::new(jira.issue.lock().unwrap().clone()),
            ..MockJira::default()
        });
        assert!(
            verify_tracker_issue_in_backlog(
                &root,
                &source,
                None,
                &TrackerClaimClients::default().with_jira(jira_blank),
            )
            .is_err()
        );

        // Moved Jira issue (resolved key differs from source.remote_key) claims via canonical issue.key.
        let jira_moved = Arc::new(MockJira {
            issue: Mutex::new(Some(JiraIssue {
                id: "10010".to_owned(),
                key: "NEW-99".to_owned(),
                fields: JiraIssueFields {
                    summary: "Moved".to_owned(),
                    description: None,
                    labels: Vec::new(),
                    status: Some(JiraStatus {
                        name: "Queued".to_owned(),
                        status_category: Some(JiraStatusCategory {
                            key: "new".to_owned(),
                            name: None,
                        }),
                    }),
                    assignee: None,
                },
            })),
            transitions: Mutex::new(jira.transitions.lock().unwrap().clone()),
            ..MockJira::default()
        });
        let moved_clients = TrackerClaimClients::default().with_jira(jira_moved.clone());
        let verified =
            match verify_tracker_issue_in_backlog(&root, &source, None, &moved_clients).unwrap() {
                BacklogCheckOutcome::Eligible(v) => *v,
                other => panic!("expected eligible, got {other:?}"),
            };
        let task_id2 = create_task_for_claim(&root, source);
        let report = claim_verified_remote_issue(&root, task_id2, verified, &moved_clients);
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert_eq!(
            jira_moved.transitioned.lock().unwrap().as_slice(),
            &[("NEW-99".to_owned(), "21".to_owned())]
        );
        assert_eq!(
            jira_moved.assigned.lock().unwrap().as_slice(),
            &[("NEW-99".to_owned(), "acct-alice".to_owned())]
        );
    }

    #[test]
    fn github_claim_ensures_configured_in_progress_label_color_before_attaching() {
        let (_temp, root) = temp_utf8_dir();
        let mut tracker = base_tracker(TrackerProvider::GitHub);
        tracker.in_progress_label = Some("in-progress".to_owned());
        save_tracker(&root, "github", tracker);
        crate::runtime_config::tui_document::update_labels(
            &root,
            serde_json::json!([{"name": "in-progress", "color": "blue"}]),
        )
        .unwrap();

        let source = TrackerItemSource {
            connector_id: Some("github".to_owned()),
            provider: TrackerProvider::GitHub,
            remote_id: "42".to_owned(),
            remote_key: "42".to_owned(),
            url: "https://github.com/owner/repo/issues/42".to_owned(),
            original_labels: Vec::new(),
            labels: Vec::new(),
            label_colors: BTreeMap::new(),
            remote_status: None,
            remote_assignees: Vec::new(),
            locally_created: false,
        };
        let issue = GitHubIssue {
            id: 42,
            number: 42,
            title: "Task".to_owned(),
            body: None,
            html_url: "https://github.com/owner/repo/issues/42".to_owned(),
            labels: Vec::new(),
            pull_request: None,
            state: Some("open".to_owned()),
            assignee: None,
            assignees: Vec::new(),
        };

        let gh = Arc::new(MockGitHub {
            issue: Mutex::new(Some(issue.clone())),
            ..MockGitHub::default()
        });
        let clients = TrackerClaimClients::default().with_github(gh.clone());
        let verified =
            match verify_tracker_issue_in_backlog(&root, &source, None, &clients).unwrap() {
                BacklogCheckOutcome::Eligible(v) => *v,
                other => panic!("expected eligible, got {other:?}"),
            };
        let task_id = create_task_for_claim(&root, source.clone());
        let report = claim_verified_remote_issue(&root, task_id, verified, &clients);
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert_eq!(report.status_set.as_deref(), Some("in-progress"));
        assert_eq!(
            *gh.call_order.lock().unwrap(),
            vec![
                "create_label:in-progress:0969da".to_owned(),
                "add_issue_labels".to_owned(),
            ]
        );

        // Non-422 errors (403) during create_label are silently ignored without claim warnings.
        let gh_err = Arc::new(MockGitHub {
            issue: Mutex::new(Some(issue)),
            create_label_err: Some("HTTP 403 Forbidden".to_owned()),
            ..MockGitHub::default()
        });
        let err_clients = TrackerClaimClients::default().with_github(gh_err.clone());
        let verified =
            match verify_tracker_issue_in_backlog(&root, &source, None, &err_clients).unwrap() {
                BacklogCheckOutcome::Eligible(v) => *v,
                other => panic!("expected eligible, got {other:?}"),
            };
        let task_id2 = create_task_for_claim(&root, source);
        let report2 = claim_verified_remote_issue(&root, task_id2, verified, &err_clients);
        assert!(report2.warnings.is_empty(), "{:?}", report2.warnings);
        assert_eq!(report2.status_set.as_deref(), Some("in-progress"));
        assert_eq!(
            *gh_err.call_order.lock().unwrap(),
            vec![
                "create_label:in-progress:0969da".to_owned(),
                "add_issue_labels".to_owned(),
            ]
        );
    }
}
