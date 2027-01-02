use anyhow::{Context, Result, anyhow, bail};
use camino::Utf8Path;

use super::candidate::{AutomationCandidate, TrackerLabelFilter};
use super::types::AutomationRuleConfig;
use super::validation::tracker_connector_id;
use crate::connectors::{
    JiraIssue, LinearIssue, SharedJiraApi, SharedLinearApi, TrackerClaimClients,
    TrackerConnectorConfig, TrackerProvider, jira_description_plain_text, jira_issue_source,
    jira_site_url, jira_sync_jql, linear_issue_source, load_connector_config, real_jira_api,
    real_linear_api,
};
use crate::github::{
    GitHubIssue, GitHubRepo, SharedGitHubApi, github_tracker_item_source, infer_repo_from_origin,
    issue_source, real_github_api,
};
use crate::launch_manifest::LaunchStorageError;

#[derive(Clone, Default)]
pub(super) struct AutomationTrackerClients {
    github_api: Option<SharedGitHubApi>,
    linear_api: Option<SharedLinearApi>,
    jira_api: Option<SharedJiraApi>,
}

impl AutomationTrackerClients {
    pub(super) fn with_github_api(mut self, api: SharedGitHubApi) -> Self {
        self.github_api = Some(api);
        self
    }

    pub(super) fn with_linear_api(mut self, api: SharedLinearApi) -> Self {
        self.linear_api = Some(api);
        self
    }

    pub(super) fn with_jira_api(mut self, api: SharedJiraApi) -> Self {
        self.jira_api = Some(api);
        self
    }

    pub(super) fn github_api(&self) -> Option<SharedGitHubApi> {
        self.github_api.clone()
    }

    pub(super) fn claim_clients(&self) -> TrackerClaimClients {
        TrackerClaimClients {
            github: self.github_api.clone(),
            linear: self.linear_api.clone(),
            jira: self.jira_api.clone(),
        }
    }

    pub(super) fn list_candidates(
        &self,
        base: &Utf8Path,
        rule: &AutomationRuleConfig,
        connector_id: &str,
    ) -> Result<Vec<AutomationCandidate>> {
        let connector_id = tracker_connector_id(&rule.id, connector_id)?;
        let connector_id = connector_id.as_str();
        let filter = TrackerLabelFilter::from_rule(rule).context("expected tracker_issue rule")?;
        let config = load_connector_config(base).map_err(LaunchStorageError::classify)?;
        let tracker = config.trackers.get(connector_id).ok_or_else(|| {
            anyhow!(
                "tracker_issue connector '{connector_id}' for rule '{}' is not configured",
                rule.id
            )
        })?;
        if !tracker.enabled {
            bail!(
                "tracker_issue connector '{connector_id}' for rule '{}' is disabled",
                rule.id
            );
        }
        let mut candidates = match tracker.provider {
            TrackerProvider::GitHub => self.github_candidates(base, connector_id, tracker),
            TrackerProvider::Linear => self.linear_candidates(connector_id, tracker),
            TrackerProvider::Jira => self.jira_candidates(base, connector_id, tracker),
        }?;
        candidates.retain(|candidate| {
            candidate
                .tracker_source()
                .is_some_and(|source| filter.matches(source))
        });
        Ok(candidates)
    }

    fn github_candidates(
        &self,
        base: &Utf8Path,
        connector_id: &str,
        tracker: &TrackerConnectorConfig,
    ) -> Result<Vec<AutomationCandidate>> {
        let api = self
            .github_api
            .clone()
            .map(Ok)
            .unwrap_or_else(real_github_api)?;
        let repo = tracker
            .repo
            .clone()
            .map(Ok)
            .unwrap_or_else(|| infer_repo_from_origin(base))?;
        api.list_open_issues(&repo)
            .with_context(|| format!("listing GitHub issues for {}", repo.slug()))?
            .into_iter()
            .filter(|issue| issue.pull_request.is_none())
            .map(|issue| github_issue_candidate(connector_id, tracker, &repo, issue))
            .collect()
    }

    fn linear_candidates(
        &self,
        connector_id: &str,
        tracker: &TrackerConnectorConfig,
    ) -> Result<Vec<AutomationCandidate>> {
        let team_key = tracker
            .team_id
            .as_deref()
            .or(tracker.team.as_deref())
            .ok_or_else(|| {
                anyhow!("Linear tracker connector '{connector_id}' requires team or team_id")
            })?;
        let api = self
            .linear_api
            .clone()
            .map(Ok)
            .unwrap_or_else(real_linear_api)?;
        let team = api.team_by_key_or_id(team_key)?;
        api.list_open_issues(&team.id)?
            .into_iter()
            .map(|issue| linear_issue_candidate(connector_id, issue))
            .collect()
    }

    fn jira_candidates(
        &self,
        base: &Utf8Path,
        connector_id: &str,
        tracker: &TrackerConnectorConfig,
    ) -> Result<Vec<AutomationCandidate>> {
        let site_url = jira_site_url(tracker, connector_id)?;
        let api = self
            .jira_api
            .clone()
            .map(Ok)
            .unwrap_or_else(|| real_jira_api(base, site_url))?;
        api.search_issues(jira_sync_jql(tracker, connector_id)?)?
            .into_iter()
            .map(|issue| jira_issue_candidate(connector_id, site_url, issue))
            .collect()
    }
}

fn github_issue_candidate(
    connector_id: &str,
    tracker: &TrackerConnectorConfig,
    repo: &GitHubRepo,
    issue: GitHubIssue,
) -> Result<AutomationCandidate> {
    let github = issue_source(repo, &issue)?;
    let source = github_tracker_item_source(
        Some(connector_id.to_owned()),
        &github,
        &issue,
        Some(tracker),
    );
    Ok(AutomationCandidate::TrackerIssue {
        source,
        github: Some(github),
        title: issue.title,
        body: issue.body,
    })
}

fn linear_issue_candidate(connector_id: &str, issue: LinearIssue) -> Result<AutomationCandidate> {
    Ok(AutomationCandidate::TrackerIssue {
        source: linear_issue_source(connector_id, &issue)?,
        github: None,
        title: issue.title,
        body: issue.description,
    })
}

fn jira_issue_candidate(
    connector_id: &str,
    site_url: &str,
    issue: JiraIssue,
) -> Result<AutomationCandidate> {
    let title = issue.title().to_owned();
    let body = issue
        .fields
        .description
        .as_ref()
        .map(jira_description_plain_text);
    Ok(AutomationCandidate::TrackerIssue {
        source: jira_issue_source(connector_id, site_url, &issue)?,
        github: None,
        title,
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::test_support::schedule_rule;
    use crate::automation::types::AutomationTriggerConfig;
    use crate::connectors::{
        ConnectorConfig, CreateJiraIssueRequest, CreateLinearIssueRequest, JiraApi,
        JiraIssueFields, LinearApi, LinearIssueLabel, LinearTeam, save_connector_config,
    };
    use crate::github::{
        CreateGitHubIssueRequest, CreateGitHubPullRequestRequest, GitHubApi, GitHubIssueComment,
        GitHubLabel, GitHubPullRequest, GitHubPullRequestAttachmentOutcome,
        GitHubPullRequestWithAttachmentsRequest, GitHubRepo, GitHubRepository,
    };
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    fn tracker_config(provider: TrackerProvider) -> TrackerConnectorConfig {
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
            repo: None,
            team: None,
            team_id: None,
            default_issue_create_labels: Vec::new(),
            default_create_labels: Vec::new(),
            site_url: None,
            project_key: None,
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

    fn tracker_rule(connector_id: &str, labels_any: &[&str]) -> AutomationRuleConfig {
        schedule_rule(
            AutomationTriggerConfig::TrackerIssue {
                connector_id: connector_id.to_owned(),
                labels_any: labels_any.iter().map(|label| (*label).to_owned()).collect(),
                labels_all: Vec::new(),
                labels_none: Vec::new(),
            },
            "{{issue.title}}",
        )
    }

    #[test]
    fn github_routing_excludes_pull_requests_and_filters_original_labels() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        save_tracker(
            &root,
            "github-main",
            TrackerConnectorConfig {
                repo: Some(GitHubRepo::parse("owner/repo").unwrap()),
                ..tracker_config(TrackerProvider::GitHub)
            },
        );
        let clients =
            AutomationTrackerClients::default().with_github_api(Arc::new(FakeGitHubApi {
                issues: vec![
                    github_issue(10, 42, "Issue", &["Needs Review"], false),
                    github_issue(11, 43, "Pull request", &["Needs Review"], true),
                    github_issue(12, 44, "Wrong label", &["Ready"], false),
                ],
            }));

        let candidates = clients
            .list_candidates(
                &root,
                &tracker_rule(" github-main ", &[" needs REVIEW "]),
                " github-main ",
            )
            .unwrap();

        assert_eq!(candidates.len(), 1);
        let source = candidates[0].tracker_source().unwrap();
        assert_eq!(source.remote_id, "10");
        assert_eq!(source.connector_id.as_deref(), Some("github-main"));
        let AutomationCandidate::TrackerIssue { github, .. } = &candidates[0] else {
            panic!("expected tracker issue candidate")
        };
        let github = github.as_ref().expect("github source populated");
        assert_eq!(github.repo, GitHubRepo::parse("owner/repo").unwrap());
        assert_eq!(github.issue_id, 10);
        assert_eq!(github.issue_number, 42);
        assert_eq!(github.issue_url, "https://github.com/owner/repo/issues/42");
        assert!(clients.github_api().is_some());
        assert_eq!(source.original_labels, ["Needs Review"]);
    }

    #[test]
    fn linear_routing_resolves_team_and_preserves_original_labels() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        save_tracker(
            &root,
            "linear-main",
            TrackerConnectorConfig {
                team: Some("ENG".to_owned()),
                ..tracker_config(TrackerProvider::Linear)
            },
        );
        let api = Arc::new(FakeLinearApi {
            requested_teams: Mutex::new(Vec::new()),
            issues: vec![linear_issue("issue-1", "ENG-1", &["Needs Review"])],
        });
        let clients = AutomationTrackerClients::default().with_linear_api(api.clone());

        let candidates = clients
            .list_candidates(
                &root,
                &tracker_rule("linear-main", &["Needs Review"]),
                "linear-main",
            )
            .unwrap();

        assert_eq!(api.requested_teams.lock().unwrap().as_slice(), ["ENG"]);
        let AutomationCandidate::TrackerIssue { source, github, .. } = &candidates[0] else {
            panic!("expected tracker issue")
        };
        assert!(github.is_none());
        assert_eq!(source.remote_key, "ENG-1");
        assert_eq!(source.original_labels, ["Needs Review"]);
    }

    #[test]
    fn jira_routing_uses_configured_query_and_converts_issue() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        save_tracker(
            &root,
            "jira-main",
            TrackerConnectorConfig {
                site_url: Some("https://example.atlassian.net".to_owned()),
                project_key: Some("FGR".to_owned()),
                sync_jql: Some("project = FGR".to_owned()),
                ..tracker_config(TrackerProvider::Jira)
            },
        );
        let api = Arc::new(FakeJiraApi {
            queries: Mutex::new(Vec::new()),
            issues: vec![JiraIssue {
                id: "10001".to_owned(),
                key: "FGR-1".to_owned(),
                fields: JiraIssueFields {
                    summary: "Fix Jira issue".to_owned(),
                    description: Some(crate::connectors::jira_adf_from_plain_text("Body")),
                    labels: vec!["Ready".to_owned()],
                    status: None,
                    assignee: None,
                },
            }],
        });
        let clients = AutomationTrackerClients::default().with_jira_api(api.clone());

        let candidates = clients
            .list_candidates(&root, &tracker_rule("jira-main", &["Ready"]), "jira-main")
            .unwrap();

        assert_eq!(api.queries.lock().unwrap().as_slice(), ["project = FGR"]);
        let AutomationCandidate::TrackerIssue {
            source,
            github,
            title,
            body,
        } = &candidates[0]
        else {
            panic!("expected tracker issue")
        };
        assert!(github.is_none());
        assert_eq!(source.remote_key, "FGR-1");
        assert_eq!(title, "Fix Jira issue");
        assert_eq!(body.as_deref(), Some("Body"));
    }

    #[test]
    fn missing_and_disabled_connectors_fail_before_client_lookup() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        save_tracker(
            &root,
            "linear-main",
            TrackerConnectorConfig {
                enabled: false,
                team: Some("ENG".to_owned()),
                ..tracker_config(TrackerProvider::Linear)
            },
        );
        let clients = AutomationTrackerClients::default();

        let disabled = clients
            .list_candidates(&root, &tracker_rule("linear-main", &[]), "linear-main")
            .unwrap_err();
        let missing = clients
            .list_candidates(&root, &tracker_rule("missing", &[]), "missing")
            .unwrap_err();

        assert!(format!("{disabled:#}").contains("is disabled"));
        assert!(format!("{missing:#}").contains("is not configured"));
    }

    struct FakeGitHubApi {
        issues: Vec<GitHubIssue>,
    }

    impl GitHubApi for FakeGitHubApi {
        fn authenticated_user(&self) -> Result<crate::github::GitHubUser> {
            Ok(crate::github::GitHubUser {
                login: "forgra-bot".to_owned(),
            })
        }

        fn get_issue(&self, _repo: &GitHubRepo, issue_number: u64) -> Result<GitHubIssue> {
            self.issues
                .iter()
                .find(|issue| issue.number == issue_number)
                .cloned()
                .ok_or_else(|| anyhow!("issue #{issue_number} not found"))
        }

        fn add_issue_assignees(
            &self,
            _repo: &GitHubRepo,
            _issue_number: u64,
            _assignees: &[String],
        ) -> Result<GitHubIssue> {
            bail!("not used")
        }

        fn add_issue_labels(
            &self,
            _repo: &GitHubRepo,
            _issue_number: u64,
            _labels: &[String],
        ) -> Result<Vec<GitHubLabel>> {
            bail!("not used")
        }

        fn create_label(&self, _repo: &GitHubRepo, _name: &str, _color_hex: &str) -> Result<()> {
            bail!("not used")
        }

        fn remove_issue_label(
            &self,
            _repo: &GitHubRepo,
            _issue_number: u64,
            _label: &str,
        ) -> Result<()> {
            bail!("not used")
        }

        fn list_repository_labels(&self, _repo: &GitHubRepo) -> Result<Vec<GitHubLabel>> {
            Ok(Vec::new())
        }

        fn list_open_issues(&self, _repo: &GitHubRepo) -> Result<Vec<GitHubIssue>> {
            Ok(self.issues.clone())
        }

        fn create_issue(
            &self,
            _repo: &GitHubRepo,
            _request: &CreateGitHubIssueRequest,
        ) -> Result<GitHubIssue> {
            bail!("not used")
        }

        fn update_issue(
            &self,
            _repo: &GitHubRepo,
            _issue_number: u64,
            _request: &crate::github::UpdateGitHubIssueRequest,
        ) -> Result<GitHubIssue> {
            bail!("not used")
        }

        fn repository(&self, _repo: &GitHubRepo) -> Result<GitHubRepository> {
            bail!("not used")
        }

        fn list_open_pull_requests_for_branch(
            &self,
            _repo: &GitHubRepo,
            _branch: &str,
        ) -> Result<Vec<GitHubPullRequest>> {
            bail!("not used")
        }

        fn create_pull_request(
            &self,
            _repo: &GitHubRepo,
            _request: &CreateGitHubPullRequestRequest,
        ) -> Result<GitHubPullRequest> {
            bail!("not used")
        }

        fn update_pull_request(
            &self,
            _repo: &GitHubRepo,
            _number: u64,
            _request: &CreateGitHubPullRequestRequest,
        ) -> Result<GitHubPullRequest> {
            bail!("not used")
        }

        fn get_pull_request_body(
            &self,
            _repo: &GitHubRepo,
            _number: u64,
        ) -> Result<Option<String>> {
            bail!("not used")
        }

        fn create_pull_request_with_attachments(
            &self,
            _repo: &GitHubRepo,
            _request: &GitHubPullRequestWithAttachmentsRequest,
        ) -> Result<GitHubPullRequestAttachmentOutcome> {
            bail!("not used")
        }

        fn update_pull_request_with_attachments(
            &self,
            _repo: &GitHubRepo,
            _number: u64,
            _request: &GitHubPullRequestWithAttachmentsRequest,
        ) -> Result<GitHubPullRequestAttachmentOutcome> {
            bail!("not used")
        }

        fn close_issue(&self, _repo: &GitHubRepo, _issue_number: u64) -> Result<GitHubIssue> {
            bail!("not used")
        }

        fn create_issue_comment(
            &self,
            _repo: &GitHubRepo,
            _issue_number: u64,
            _body: &str,
        ) -> Result<GitHubIssueComment> {
            bail!("not used")
        }

        fn update_issue_comment(
            &self,
            _repo: &GitHubRepo,
            _comment_id: u64,
            _body: &str,
        ) -> Result<Option<GitHubIssueComment>> {
            bail!("not used")
        }
    }

    fn github_issue(
        id: u64,
        number: u64,
        title: &str,
        labels: &[&str],
        pull_request: bool,
    ) -> GitHubIssue {
        GitHubIssue {
            id,
            number,
            title: title.to_owned(),
            body: Some("Body".to_owned()),
            html_url: format!("https://github.com/owner/repo/issues/{number}"),
            labels: labels
                .iter()
                .map(|label| GitHubLabel {
                    name: (*label).to_owned(),
                    color: None,
                    description: None,
                })
                .collect(),
            pull_request: pull_request.then(|| serde_json::json!({})),
            state: Some("open".to_owned()),
            assignee: None,
            assignees: Vec::new(),
        }
    }

    struct FakeLinearApi {
        requested_teams: Mutex<Vec<String>>,
        issues: Vec<LinearIssue>,
    }

    impl LinearApi for FakeLinearApi {
        fn viewer(&self) -> Result<crate::connectors::LinearUser> {
            Ok(crate::connectors::LinearUser {
                id: "viewer-1".to_owned(),
                name: Some("Alice".to_owned()),
                email: None,
            })
        }

        fn get_issue(&self, issue_id: &str) -> Result<LinearIssue> {
            self.issues
                .iter()
                .find(|issue| issue.id == issue_id)
                .cloned()
                .ok_or_else(|| anyhow!("issue '{issue_id}' not found"))
        }

        fn list_team_workflow_states(
            &self,
            _team_id: &str,
        ) -> Result<Vec<crate::connectors::LinearTeamWorkflowState>> {
            bail!("not used")
        }

        fn update_issue(
            &self,
            _request: &crate::connectors::UpdateLinearIssueRequest,
        ) -> Result<LinearIssue> {
            bail!("not used")
        }

        fn team_by_key_or_id(&self, key_or_id: &str) -> Result<LinearTeam> {
            self.requested_teams
                .lock()
                .unwrap()
                .push(key_or_id.to_owned());
            Ok(LinearTeam {
                id: "team-id".to_owned(),
                key: Some("ENG".to_owned()),
            })
        }

        fn list_open_issues(&self, _team_id: &str) -> Result<Vec<LinearIssue>> {
            Ok(self.issues.clone())
        }

        fn list_issue_labels(&self, _team_id: &str) -> Result<Vec<LinearIssueLabel>> {
            bail!("not used")
        }

        fn create_issue(&self, _request: &CreateLinearIssueRequest) -> Result<LinearIssue> {
            bail!("not used")
        }

        fn create_comment(
            &self,
            _issue_id: &str,
            _body: &str,
        ) -> Result<crate::connectors::LinearComment> {
            bail!("not used")
        }

        fn update_comment(
            &self,
            _comment_id: &str,
            _body: &str,
        ) -> Result<Option<crate::connectors::LinearComment>> {
            bail!("not used")
        }
    }

    fn linear_issue(id: &str, identifier: &str, labels: &[&str]) -> LinearIssue {
        LinearIssue {
            id: id.to_owned(),
            identifier: identifier.to_owned(),
            title: "Linear issue".to_owned(),
            description: Some("Body".to_owned()),
            url: Some(format!("https://linear.app/acme/issue/{identifier}")),
            labels: labels
                .iter()
                .enumerate()
                .map(|(index, label)| LinearIssueLabel {
                    id: format!("label-{index}"),
                    name: (*label).to_owned(),
                    color: None,
                    description: None,
                    is_group: false,
                    team_id: Some("team-id".to_owned()),
                })
                .collect(),
            state: None,
            assignee: None,
            team_id: Some("team-id".to_owned()),
        }
    }

    struct FakeJiraApi {
        queries: Mutex<Vec<String>>,
        issues: Vec<JiraIssue>,
    }

    impl JiraApi for FakeJiraApi {
        fn myself(&self) -> Result<crate::connectors::JiraUser> {
            Ok(crate::connectors::JiraUser {
                account_id: "acct-me".to_owned(),
                display_name: Some("Alice".to_owned()),
                email_address: None,
            })
        }

        fn get_issue(&self, issue_id_or_key: &str) -> Result<JiraIssue> {
            self.issues
                .iter()
                .find(|issue| issue.key == issue_id_or_key || issue.id == issue_id_or_key)
                .cloned()
                .ok_or_else(|| anyhow!("issue '{issue_id_or_key}' not found"))
        }

        fn list_transitions(
            &self,
            _issue_id_or_key: &str,
        ) -> Result<Vec<crate::connectors::JiraTransition>> {
            bail!("not used")
        }

        fn transition_issue(&self, _issue_id_or_key: &str, _transition_id: &str) -> Result<()> {
            bail!("not used")
        }

        fn assign_issue(&self, _issue_id_or_key: &str, _account_id: &str) -> Result<()> {
            bail!("not used")
        }

        fn search_issues(&self, jql: &str) -> Result<Vec<JiraIssue>> {
            self.queries.lock().unwrap().push(jql.to_owned());
            Ok(self.issues.clone())
        }

        fn create_issue(&self, _request: &CreateJiraIssueRequest) -> Result<JiraIssue> {
            bail!("not used")
        }

        fn update_issue(
            &self,
            _issue_id_or_key: &str,
            _request: &crate::connectors::UpdateJiraIssueRequest,
        ) -> Result<()> {
            bail!("not used")
        }

        fn create_comment(
            &self,
            _issue_id_or_key: &str,
            _body: &serde_json::Value,
        ) -> Result<crate::connectors::JiraComment> {
            bail!("not used")
        }

        fn update_comment(
            &self,
            _issue_id_or_key: &str,
            _comment_id: &str,
            _body: &serde_json::Value,
        ) -> Result<Option<crate::connectors::JiraComment>> {
            bail!("not used")
        }

        fn add_issue_labels(&self, _issue_id_or_key: &str, _labels: &[String]) -> Result<()> {
            bail!("not used")
        }
    }
}
