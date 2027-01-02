use std::env;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use camino::Utf8Path;
use reqwest::StatusCode;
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
    fn viewer(&self) -> Result<LinearUser>;
    fn get_issue(&self, issue_id: &str) -> Result<LinearIssue>;
    fn list_team_workflow_states(&self, team_id: &str) -> Result<Vec<LinearTeamWorkflowState>>;
    fn update_issue(&self, request: &UpdateLinearIssueRequest) -> Result<LinearIssue>;
    fn team_by_key_or_id(&self, key_or_id: &str) -> Result<LinearTeam>;
    fn list_open_issues(&self, team_id: &str) -> Result<Vec<LinearIssue>>;
    fn list_issue_labels(&self, team_id: &str) -> Result<Vec<LinearIssueLabel>>;
    fn create_issue(&self, request: &CreateLinearIssueRequest) -> Result<LinearIssue>;
    fn create_comment(&self, issue_id: &str, body: &str) -> Result<LinearComment>;
    fn update_comment(&self, comment_id: &str, body: &str) -> Result<Option<LinearComment>>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinearUser {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
}

impl LinearUser {
    pub fn display_label(&self) -> String {
        self.name
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .or_else(|| {
                self.email
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
            })
            .unwrap_or(self.id.trim())
            .to_owned()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinearWorkflowState {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub state_type: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinearTeamWorkflowState {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub state_type: String,
    #[serde(default)]
    pub position: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdateLinearIssueRequest {
    pub issue_id: String,
    pub state_id: Option<String>,
    pub assignee_id: Option<String>,
    pub added_label_ids: Vec<String>,
    pub title: Option<String>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinearComment {
    pub id: String,
    #[serde(default)]
    pub url: Option<String>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(
        default,
        rename = "isGroup",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub is_group: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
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
    #[serde(default)]
    pub state: Option<LinearWorkflowState>,
    #[serde(default)]
    pub assignee: Option<LinearUser>,
    #[serde(default)]
    pub team_id: Option<String>,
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
    fn viewer(&self) -> Result<LinearUser> {
        #[derive(Deserialize)]
        struct ViewerData {
            viewer: LinearUser,
        }
        let data: ViewerData = self.graphql(
            r#"
            query Viewer {
              viewer {
                id
                name
                email
              }
            }
            "#,
            json!({}),
            HttpRetryPolicy::Idempotent,
        )?;
        Ok(data.viewer)
    }

    fn get_issue(&self, issue_id: &str) -> Result<LinearIssue> {
        #[derive(Deserialize)]
        struct IssueData {
            issue: Option<RawLinearIssue>,
        }
        let data: IssueData = self.graphql(
            r#"
            query Issue($id: String!) {
              issue(id: $id) {
                id
                identifier
                title
                description
                url
                team { id }
                state { id name type }
                assignee { id name email }
                labels { nodes { id name } }
              }
            }
            "#,
            json!({ "id": issue_id }),
            HttpRetryPolicy::Idempotent,
        )?;
        data.issue
            .map(LinearIssue::from)
            .ok_or_else(|| anyhow!("Linear issue '{issue_id}' was not found"))
    }

    fn list_team_workflow_states(&self, team_id: &str) -> Result<Vec<LinearTeamWorkflowState>> {
        #[derive(Deserialize)]
        struct TeamStatesData {
            team: Option<LinearTeamStates>,
        }
        #[derive(Deserialize)]
        struct LinearTeamStates {
            states: LinearConnection<LinearTeamWorkflowState>,
        }
        let mut states = Vec::new();
        let mut after: Option<String> = None;
        let mut pagination = ProviderPagination::new("Linear workflow state listing");
        loop {
            let data: TeamStatesData = self.graphql(
                r#"
                query TeamWorkflowStates($teamId: String!, $first: Int!, $after: String) {
                  team(id: $teamId) {
                    states(first: $first, after: $after) {
                      nodes { id name type position }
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
            let page_info = team.states.page_info;
            let nodes = team.states.nodes;
            pagination.record_page(nodes.len())?;
            states.extend(nodes);
            let Some(cursor) = next_linear_page(&mut pagination, page_info)? else {
                break;
            };
            after = Some(cursor);
        }
        Ok(states)
    }

    fn update_issue(&self, request: &UpdateLinearIssueRequest) -> Result<LinearIssue> {
        #[derive(Deserialize)]
        struct UpdateIssueData {
            #[serde(rename = "issueUpdate")]
            issue_update: UpdateIssuePayload,
        }
        #[derive(Deserialize)]
        struct UpdateIssuePayload {
            success: bool,
            issue: Option<RawLinearIssue>,
        }
        let mut input = serde_json::Map::new();
        if let Some(state_id) = &request.state_id {
            input.insert("stateId".to_owned(), json!(state_id));
        }
        if let Some(assignee_id) = &request.assignee_id {
            input.insert("assigneeId".to_owned(), json!(assignee_id));
        }
        if !request.added_label_ids.is_empty() {
            input.insert("addedLabelIds".to_owned(), json!(request.added_label_ids));
        }
        if let Some(title) = &request.title {
            input.insert("title".to_owned(), json!(title));
        }
        if let Some(description) = &request.description {
            input.insert("description".to_owned(), json!(description));
        }
        let data: UpdateIssueData = self.graphql(
            r#"
            mutation IssueUpdate($id: String!, $input: IssueUpdateInput!) {
              issueUpdate(id: $id, input: $input) {
                success
                issue {
                  id
                  identifier
                  title
                  description
                  url
                  team { id }
                  state { id name type }
                  assignee { id name email }
                  labels { nodes { id name } }
                }
              }
            }
            "#,
            json!({
                "id": request.issue_id,
                "input": Value::Object(input),
            }),
            HttpRetryPolicy::Mutation,
        )?;
        if !data.issue_update.success {
            bail!("Linear issueUpdate returned success=false");
        }
        data.issue_update
            .issue
            .map(LinearIssue::from)
            .ok_or_else(|| anyhow!("Linear issueUpdate did not return an issue"))
    }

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
                        team { id }
                        state { id name type }
                        assignee { id name email }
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
            issue_labels: LinearConnection<RawLinearIssueLabel>,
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
                    filter: { or: [{ team: { id: { eq: $teamId } } }, { team: { null: true } }] }
                  ) {
                    nodes { id name color description isGroup team { id } }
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
            labels.extend(
                nodes
                    .into_iter()
                    .map(LinearIssueLabel::from)
                    .filter(|label| !label.is_group),
            );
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

    fn create_comment(&self, issue_id: &str, body: &str) -> Result<LinearComment> {
        #[derive(Deserialize)]
        struct CreateCommentData {
            #[serde(rename = "commentCreate")]
            comment_create: LinearCommentPayload,
        }
        #[derive(Deserialize)]
        struct LinearCommentPayload {
            success: bool,
            comment: Option<LinearComment>,
        }
        let data: CreateCommentData = self.graphql(
            r#"
            mutation CommentCreate($input: CommentCreateInput!) {
              commentCreate(input: $input) {
                success
                comment {
                  id
                  url
                }
              }
            }
            "#,
            json!({
                "input": {
                    "issueId": issue_id,
                    "body": body,
                }
            }),
            HttpRetryPolicy::Mutation,
        )?;
        if !data.comment_create.success {
            bail!("Linear commentCreate returned success=false");
        }
        data.comment_create
            .comment
            .ok_or_else(|| anyhow!("Linear commentCreate did not return a comment"))
    }

    fn update_comment(&self, comment_id: &str, body: &str) -> Result<Option<LinearComment>> {
        #[derive(Deserialize)]
        struct UpdateCommentData {
            #[serde(rename = "commentUpdate")]
            comment_update: LinearCommentPayload,
        }
        #[derive(Deserialize)]
        struct LinearCommentPayload {
            success: bool,
            comment: Option<LinearComment>,
        }
        let result: Result<UpdateCommentData> = self.graphql(
            r#"
            mutation CommentUpdate($id: String!, $input: CommentUpdateInput!) {
              commentUpdate(id: $id, input: $input) {
                success
                comment {
                  id
                  url
                }
              }
            }
            "#,
            json!({
                "id": comment_id,
                "input": {
                    "body": body,
                }
            }),
            HttpRetryPolicy::Mutation,
        );
        match result {
            Ok(data) => {
                if !data.comment_update.success {
                    bail!("Linear commentUpdate returned success=false");
                }
                data.comment_update
                    .comment
                    .map(Some)
                    .ok_or_else(|| anyhow!("Linear commentUpdate did not return a comment"))
            }
            Err(error) if is_linear_comment_not_found(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

fn is_linear_comment_not_found(error: &anyhow::Error) -> bool {
    let is_graphql_or_client_error =
        error.chain().any(|cause| {
            cause
                .to_string()
                .starts_with("Linear GraphQL API returned errors:")
        }) || bounded_http::is_http_status(error, StatusCode::BAD_REQUEST)
            || bounded_http::is_http_status(error, StatusCode::NOT_FOUND);
    if !is_graphql_or_client_error {
        return false;
    }
    let message = format!("{error:#}").to_ascii_lowercase();
    message.contains("entity not found")
        || message.contains("comment not found")
        || message.contains("could not find referenced comment")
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
struct RawLinearTeamRef {
    id: String,
}

#[derive(Debug, Clone, Deserialize)]
struct RawLinearIssueLabel {
    id: String,
    name: String,
    #[serde(default)]
    color: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default, rename = "isGroup")]
    is_group: bool,
    #[serde(default)]
    team: Option<RawLinearTeamRef>,
}

impl From<RawLinearIssueLabel> for LinearIssueLabel {
    fn from(label: RawLinearIssueLabel) -> Self {
        Self {
            id: label.id,
            name: label.name,
            color: label.color,
            description: label.description,
            is_group: label.is_group,
            team_id: label.team.map(|team| team.id),
        }
    }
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
    #[serde(default)]
    state: Option<LinearWorkflowState>,
    #[serde(default)]
    assignee: Option<LinearUser>,
    #[serde(default)]
    team: Option<RawLinearTeamRef>,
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
            state: issue.state,
            assignee: issue.assignee,
            team_id: issue.team.map(|team| team.id),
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
    Ok(TrackerItemSource {
        connector_id: Some(connector_id.to_owned()),
        provider: TrackerProvider::Linear,
        remote_id: issue.id.clone(),
        remote_key: issue.identifier.clone(),
        url: issue.url.clone().unwrap_or_default(),
        original_labels,
        labels,
        label_colors: std::collections::BTreeMap::new(),
        remote_status,
        remote_assignees,
        locally_created: false,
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

pub(super) fn resolve_linear_labels(
    api: &dyn LinearApi,
    team_id: &str,
    names: &[String],
) -> Result<(Vec<String>, Vec<String>, Vec<String>)> {
    if names.is_empty() {
        return Ok((Vec::new(), Vec::new(), Vec::new()));
    }
    let labels = api.list_issue_labels(team_id)?;
    let mut ids = Vec::new();
    let mut resolved_names = Vec::new();
    let mut warnings = Vec::new();
    for name in names {
        let mut matched: Option<&LinearIssueLabel> = None;
        for label in &labels {
            if label.is_group || !label.name.eq_ignore_ascii_case(name) {
                continue;
            }
            if label.team_id.is_some() {
                matched = Some(label);
                break;
            }
            matched.get_or_insert(label);
        }
        if let Some(label) = matched {
            ids.push(label.id.clone());
            resolved_names.push(label.name.clone());
        } else {
            warnings.push(format!("Linear label '{name}' was not found"));
        }
    }
    Ok((ids, resolved_names, warnings))
}

pub(super) fn resolve_linear_create_label_ids(
    api: &dyn LinearApi,
    team_id: &str,
    names: &[String],
) -> Result<(Vec<String>, Vec<String>)> {
    let (ids, _, warnings) = resolve_linear_labels(api, team_id, names)?;
    Ok((ids, warnings))
}
