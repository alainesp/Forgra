use std::env;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use camino::Utf8Path;
use reqwest::blocking::Client as HttpClient;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue, USER_AGENT};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::bounded_http::{self, HttpRetryPolicy};
use crate::remote_tracker_prompt::{RemoteIssuePrompt, remote_issue_prompt};

use super::backlog::RemoteTrackerIssue;
use super::config::TrackerProvider;
use super::source::{TrackerItemSource, sanitize_tracker_labels};
use super::{PROVIDER_PAGE_SIZE, ProviderPagination};

const DEFAULT_LINEAR_API_URL: &str = "https://api.linear.app/graphql";

pub trait LinearApi: Send + Sync {
    fn team_by_key_or_id(&self, key_or_id: &str) -> Result<LinearTeam>;
    fn list_open_issues(&self, team_id: &str) -> Result<Vec<LinearIssue>>;
    fn list_issue_labels(&self, team_id: &str) -> Result<Vec<LinearIssueLabel>>;
    fn create_issue(&self, request: &CreateLinearIssueRequest) -> Result<LinearIssue>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinearTeam {
    pub id: String,
    #[serde(default)]
    pub key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinearIssueLabel {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinearIssue {
    pub id: String,
    pub identifier: String,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub labels: Vec<LinearIssueLabel>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateLinearIssueRequest {
    pub team_id: String,
    pub title: String,
    pub description: String,
    pub label_ids: Vec<String>,
}

#[derive(Clone)]
pub struct RestLinearClient {
    pub(super) client: HttpClient,
    pub(super) endpoint: String,
}

impl RestLinearClient {
    pub fn from_env() -> Result<Self> {
        let token = linear_token_from_env().ok_or_else(|| {
            anyhow!("FORGRA_LINEAR_TOKEN or LINEAR_API_KEY is required for Linear API access")
        })?;
        Self::new(token)
    }

    pub fn new(token: String) -> Result<Self> {
        let mut headers = HeaderMap::new();
        headers.insert(USER_AGENT, HeaderValue::from_static("forgra"));
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(
            AUTHORIZATION,
            HeaderValue::from_str(token.trim()).context("building Linear authorization header")?,
        );
        let client = bounded_http::blocking_client_builder()
            .default_headers(headers)
            .build()
            .context("building Linear GraphQL client")?;
        Ok(Self {
            client,
            endpoint: DEFAULT_LINEAR_API_URL.to_owned(),
        })
    }

    fn graphql<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: Value,
        retry_policy: HttpRetryPolicy,
    ) -> Result<T> {
        #[derive(Deserialize)]
        struct GraphQlResponse<T> {
            data: Option<T>,
            #[serde(default)]
            errors: Vec<GraphQlError>,
        }
        #[derive(Deserialize)]
        struct GraphQlError {
            message: String,
        }

        let text = bounded_http::send_text(
            || {
                self.client
                    .post(&self.endpoint)
                    .json(&json!({ "query": query, "variables": variables.clone() }))
            },
            "Linear GraphQL API",
            retry_policy,
        )?;
        let parsed: GraphQlResponse<T> =
            serde_json::from_str(&text).context("parsing Linear GraphQL response")?;
        if !parsed.errors.is_empty() {
            let messages = parsed
                .errors
                .into_iter()
                .map(|error| error.message)
                .collect::<Vec<_>>()
                .join("; ");
            bail!("Linear GraphQL API returned errors: {messages}");
        }
        parsed
            .data
            .ok_or_else(|| anyhow!("Linear GraphQL API response did not include data"))
    }
}

impl LinearApi for RestLinearClient {
    fn team_by_key_or_id(&self, key_or_id: &str) -> Result<LinearTeam> {
        #[derive(Deserialize)]
        struct TeamsData {
            teams: LinearConnection<LinearTeam>,
        }
        let mut after: Option<String> = None;
        let mut pagination = ProviderPagination::new("Linear team listing");
        loop {
            let data: TeamsData = self.graphql(
                r#"
                query Teams($first: Int!, $after: String) {
                  teams(first: $first, after: $after) {
                    nodes { id key }
                    pageInfo { hasNextPage endCursor }
                  }
                }
                "#,
                json!({ "first": PROVIDER_PAGE_SIZE, "after": after }),
                HttpRetryPolicy::Idempotent,
            )?;
            let page_info = data.teams.page_info;
            let nodes = data.teams.nodes;
            pagination.record_page(nodes.len())?;
            if let Some(team) = nodes.into_iter().find(|team| {
                team.id.eq_ignore_ascii_case(key_or_id)
                    || team
                        .key
                        .as_deref()
                        .is_some_and(|key| key.eq_ignore_ascii_case(key_or_id))
            }) {
                return Ok(team);
            }
            let Some(cursor) = next_linear_page(&mut pagination, page_info)? else {
                break;
            };
            after = Some(cursor);
        }
        bail!("Linear team '{key_or_id}' was not found");
    }

    fn list_open_issues(&self, team_id: &str) -> Result<Vec<LinearIssue>> {
        #[derive(Deserialize)]
        struct TeamData {
            team: Option<LinearTeamIssues>,
        }
        #[derive(Deserialize)]
        struct LinearTeamIssues {
            issues: LinearConnection<RawLinearIssue>,
        }
        let mut issues = Vec::new();
        let mut after: Option<String> = None;
        let mut pagination = ProviderPagination::new("Linear issue listing");
        loop {
            let data: TeamData = self.graphql(
                r#"
                query TeamIssues($teamId: String!, $first: Int!, $after: String) {
                  team(id: $teamId) {
                    issues(
                      first: $first
                      after: $after
                      orderBy: updatedAt
                      filter: { state: { type: { nin: ["completed", "canceled", "cancelled"] } } }
                    ) {
                      nodes {
                        id
                        identifier
                        title
                        description
                        url
                        labels { nodes { id name } }
                      }
                      pageInfo { hasNextPage endCursor }
                    }
                  }
                }
                "#,
                json!({ "teamId": team_id, "first": PROVIDER_PAGE_SIZE, "after": after }),
                HttpRetryPolicy::Idempotent,
            )?;
            let team = data
                .team
                .ok_or_else(|| anyhow!("Linear team '{team_id}' was not found"))?;
            let page_info = team.issues.page_info;
            let nodes = team.issues.nodes;
            pagination.record_page(nodes.len())?;
            issues.extend(nodes.into_iter().map(LinearIssue::from));
            let Some(cursor) = next_linear_page(&mut pagination, page_info)? else {
                break;
            };
            after = Some(cursor);
        }
        Ok(issues)
    }

    fn list_issue_labels(&self, team_id: &str) -> Result<Vec<LinearIssueLabel>> {
        #[derive(Deserialize)]
        struct LabelsData {
            #[serde(rename = "issueLabels")]
            issue_labels: LinearConnection<LinearIssueLabel>,
        }
        let mut labels = Vec::new();
        let mut after: Option<String> = None;
        let mut pagination = ProviderPagination::new("Linear label listing");
        loop {
            let data: LabelsData = self.graphql(
                r#"
                query IssueLabels($teamId: String!, $first: Int!, $after: String) {
                  issueLabels(
                    first: $first
                    after: $after
                    filter: { team: { id: { eq: $teamId } } }
                  ) {
                    nodes { id name }
                    pageInfo { hasNextPage endCursor }
                  }
                }
                "#,
                json!({ "teamId": team_id, "first": PROVIDER_PAGE_SIZE, "after": after }),
                HttpRetryPolicy::Idempotent,
            )?;
            let page_info = data.issue_labels.page_info;
            let nodes = data.issue_labels.nodes;
            pagination.record_page(nodes.len())?;
            labels.extend(nodes);
            let Some(cursor) = next_linear_page(&mut pagination, page_info)? else {
                break;
            };
            after = Some(cursor);
        }
        Ok(labels)
    }

    fn create_issue(&self, request: &CreateLinearIssueRequest) -> Result<LinearIssue> {
        #[derive(Deserialize)]
        struct CreateIssueData {
            #[serde(rename = "issueCreate")]
            issue_create: CreateIssuePayload,
        }
        #[derive(Deserialize)]
        struct CreateIssuePayload {
            success: bool,
            issue: Option<RawLinearIssue>,
        }
        let data: CreateIssueData = self.graphql(
            r#"
            mutation IssueCreate($input: IssueCreateInput!) {
              issueCreate(input: $input) {
                success
                issue {
                  id
                  identifier
                  title
                  description
                  url
                  labels { nodes { id name } }
                }
              }
            }
            "#,
            json!({
                "input": {
                    "teamId": request.team_id,
                    "title": request.title,
                    "description": request.description,
                    "labelIds": request.label_ids,
                }
            }),
            HttpRetryPolicy::Mutation,
        )?;
        if !data.issue_create.success {
            bail!("Linear issueCreate returned success=false");
        }
        data.issue_create
            .issue
            .map(LinearIssue::from)
            .ok_or_else(|| anyhow!("Linear issueCreate did not return an issue"))
    }
}

#[derive(Debug, Deserialize)]
struct LinearConnection<T> {
    nodes: Vec<T>,
    #[serde(rename = "pageInfo")]
    page_info: LinearPageInfo,
}

#[derive(Debug, Deserialize)]
struct LinearPageInfo {
    #[serde(rename = "hasNextPage")]
    has_next_page: bool,
    #[serde(rename = "endCursor")]
    end_cursor: Option<String>,
}

fn next_linear_page(
    pagination: &mut ProviderPagination<'_>,
    page_info: LinearPageInfo,
) -> Result<Option<String>> {
    if !page_info.has_next_page {
        return Ok(None);
    }
    pagination
        .next_cursor("endCursor", page_info.end_cursor)
        .map(Some)
}

#[derive(Debug, Clone, Deserialize)]
struct RawLinearIssue {
    id: String,
    identifier: String,
    title: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    labels: Option<LinearLabelsConnection>,
}

#[derive(Debug, Clone, Deserialize)]
struct LinearLabelsConnection {
    #[serde(default)]
    nodes: Vec<LinearIssueLabel>,
}

impl From<RawLinearIssue> for LinearIssue {
    fn from(issue: RawLinearIssue) -> Self {
        Self {
            id: issue.id,
            identifier: issue.identifier,
            title: issue.title,
            description: issue.description,
            url: issue.url,
            labels: issue.labels.map(|labels| labels.nodes).unwrap_or_default(),
        }
    }
}

pub type SharedLinearApi = Arc<dyn LinearApi>;

pub fn real_linear_api() -> Result<SharedLinearApi> {
    Ok(Arc::new(RestLinearClient::from_env()?))
}

pub fn linear_token_from_env() -> Option<String> {
    ["FORGRA_LINEAR_TOKEN", "LINEAR_API_KEY"]
        .iter()
        .find_map(|name| {
            env::var(name)
                .ok()
                .map(|token| token.trim().to_owned())
                .filter(|token| !token.is_empty())
        })
}

pub(crate) fn linear_issue_source(
    connector_id: &str,
    issue: &LinearIssue,
) -> Result<TrackerItemSource> {
    let original_labels = issue
        .labels
        .iter()
        .map(|label| label.name.clone())
        .collect::<Vec<_>>();
    let labels = sanitize_tracker_labels(&original_labels, "linear-label")?;
    Ok(TrackerItemSource {
        connector_id: Some(connector_id.to_owned()),
        provider: TrackerProvider::Linear,
        remote_id: issue.id.clone(),
        remote_key: issue.identifier.clone(),
        url: issue.url.clone().unwrap_or_default(),
        original_labels,
        labels,
        label_colors: std::collections::BTreeMap::new(),
    })
}

pub(super) fn linear_remote_issue(
    owner_root: &Utf8Path,
    connector_id: &str,
    issue: &LinearIssue,
) -> Result<RemoteTrackerIssue> {
    Ok(RemoteTrackerIssue {
        title: issue.title.clone(),
        prompt: linear_issue_prompt(owner_root, issue)?,
        source: linear_issue_source(connector_id, issue)?,
        github: None,
    })
}

pub(super) fn linear_issue_prompt(owner_root: &Utf8Path, issue: &LinearIssue) -> Result<String> {
    let labels = issue
        .labels
        .iter()
        .map(|label| label.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    remote_issue_prompt(
        owner_root,
        RemoteIssuePrompt {
            provider: "Linear",
            remote_id: &issue.id,
            remote_key: Some(&issue.identifier),
            title: &issue.title,
            body: issue.description.as_deref(),
            labels: (!labels.is_empty()).then_some(labels.as_str()),
            url: issue.url.as_deref().filter(|url| !url.trim().is_empty()),
        },
    )
}

pub(super) fn resolve_linear_create_label_ids(
    api: &dyn LinearApi,
    team_id: &str,
    names: &[String],
) -> Result<(Vec<String>, Vec<String>)> {
    if names.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let labels = api.list_issue_labels(team_id)?;
    let mut ids = Vec::new();
    let mut warnings = Vec::new();
    for name in names {
        if let Some(label) = labels
            .iter()
            .find(|label| label.name.eq_ignore_ascii_case(name))
        {
            ids.push(label.id.clone());
        } else {
            warnings.push(format!("Linear label '{name}' was not found"));
        }
    }
    Ok((ids, warnings))
}
