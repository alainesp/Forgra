use anyhow::{Context, Result, anyhow, bail};
use camino::Utf8Path;

use super::candidate::{AutomationCandidate, TrackerLabelFilter};
use super::types::AutomationRuleConfig;
use super::validation::tracker_connector_id;
use crate::connectors::{
    JiraIssue, LinearIssue, SharedJiraApi, SharedLinearApi, TrackerConnectorConfig,
    TrackerItemSource, TrackerProvider, jira_description_plain_text, jira_issue_source,
    jira_site_url, jira_sync_jql, linear_issue_source, load_connector_config, real_jira_api,
    real_linear_api, sanitize_tracker_labels,
};
use crate::github::{GitHubIssue, SharedGitHubApi, infer_repo_from_origin, real_github_api};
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
            .map(|issue| github_issue_candidate(connector_id, issue))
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

fn github_issue_candidate(connector_id: &str, issue: GitHubIssue) -> Result<AutomationCandidate> {
    let original_labels = issue
        .labels
        .into_iter()
        .map(|label| label.name)
        .collect::<Vec<_>>();
    let labels = sanitize_tracker_labels(&original_labels, "github-label")?;
    Ok(AutomationCandidate::TrackerIssue {
        source: TrackerItemSource {
            connector_id: Some(connector_id.to_owned()),
            provider: TrackerProvider::GitHub,
            remote_id: issue.id.to_string(),
            remote_key: issue.number.to_string(),
            url: issue.html_url,
            original_labels,
            labels,
        },
        title: issue.title,
        body: issue.body,
    })
}

fn linear_issue_candidate(connector_id: &str, issue: LinearIssue) -> Result<AutomationCandidate> {
    Ok(AutomationCandidate::TrackerIssue {
        source: linear_issue_source(connector_id, &issue)?,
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
        CreateGitHubIssueRequest, CreateGitHubPullRequestRequest, GitHubApi, GitHubLabel,
        GitHubPullRequest, GitHubRepo, GitHubRepository,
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

    #[tokio::test]
    async fn partial_preparation_runs_earlier_and_unrelated_launches_then_retries_the_failed_key() {
        use crate::automation::launch::prepare_automation_launch;
        use crate::automation::test_support::{configure, fake_ask, interval_rule};
        use crate::automation::{AutomationOperator, load_automation_state};
        let (_temp, root) = crate::test_support::temp_git_repo();
        save_tracker(
            &root,
            "github-main",
            TrackerConnectorConfig {
                repo: Some(GitHubRepo::parse("owner/repo").unwrap()),
                ..tracker_config(TrackerProvider::GitHub)
            },
        );
        let rule = tracker_rule(" github-main ", &[" Ready "]);
        let other = interval_rule("other");
        configure(&root, 4, &[rule, other]);
        let operator =
            AutomationOperator::new(root.clone()).with_github_api(Arc::new(FakeGitHubApi {
                issues: (1..=3)
                    .map(|id| github_issue(id, id, "Issue", &["READY"], false))
                    .collect(),
            }));
        let now = time::macros::datetime!(2026-01-05 12:00 UTC);
        let (adapters, fake) = fake_ask(4);
        let report = operator
            .run_cycle_with(now, adapters.clone(), |base, state, request| {
                if request.fire_key.ends_with(":github:2") {
                    bail!("cannot prepare issue B");
                }
                prepare_automation_launch(base, state, request)
            })
            .await
            .unwrap();

        assert_eq!(report.launched, 2, "{report:?}");
        let mut calls = fake.calls();
        calls.sort();
        assert_eq!(calls, ["ask", "ask", "plan", "plan"]);
        assert_eq!(
            report.launched_tasks[0].fire_key,
            "tracker_issue:nightly:github-main:github:1"
        );
        assert_eq!(report.launched_tasks[1].rule_id, "other");
        assert_eq!(report.errors.len(), 1);
        assert_eq!(
            report.errors[0].fire_key.as_deref(),
            Some("tracker_issue:nightly:github-main:github:2")
        );
        assert!(report.queue.is_some());
        let state = load_automation_state(&root).unwrap();
        assert_eq!(state.rules["nightly"].fired_keys.len(), 1);
        assert_eq!(
            state.rules["nightly"].last_error.as_deref(),
            Some("cannot prepare issue B")
        );

        let retry = operator
            .run_cycle_with(now, adapters, prepare_automation_launch)
            .await
            .unwrap();
        assert_eq!(retry.launched, 2, "{retry:?}");
        assert!(retry.errors.is_empty());
        assert_eq!(fake.calls().len(), 8);
        let state = load_automation_state(&root).unwrap();
        assert_eq!(state.rules["nightly"].fired_keys.len(), 3);
        assert!(state.rules["nightly"].last_error.is_none());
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
        let source = candidates[0].tracker_source().unwrap();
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
            title,
            body,
        } = &candidates[0]
        else {
            panic!("expected tracker issue")
        };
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
                })
                .collect(),
            pull_request: pull_request.then(|| serde_json::json!({})),
        }
    }

    struct FakeLinearApi {
        requested_teams: Mutex<Vec<String>>,
        issues: Vec<LinearIssue>,
    }

    impl LinearApi for FakeLinearApi {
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
                })
                .collect(),
        }
    }

    struct FakeJiraApi {
        queries: Mutex<Vec<String>>,
        issues: Vec<JiraIssue>,
    }

    impl JiraApi for FakeJiraApi {
        fn search_issues(&self, jql: &str) -> Result<Vec<JiraIssue>> {
            self.queries.lock().unwrap().push(jql.to_owned());
            Ok(self.issues.clone())
        }

        fn create_issue(&self, _request: &CreateJiraIssueRequest) -> Result<JiraIssue> {
            bail!("not used")
        }
    }
}
