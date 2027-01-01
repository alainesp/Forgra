use std::env;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use camino::Utf8Path;
use reqwest::blocking::{Client as HttpClient, RequestBuilder};
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderValue, USER_AGENT};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use url::Url;

use crate::bounded_http::{self, HttpRetryPolicy};
use crate::remote_tracker_prompt::{RemoteIssuePrompt, remote_issue_prompt};

use super::backlog::{ConnectorBacklogItem, RemoteTrackerIssue};
use super::config::{TrackerConnectorConfig, TrackerProvider};
use super::source::{TrackerItemSource, sanitize_tracker_labels};
use super::{PROVIDER_PAGE_SIZE, ProviderPagination};

pub trait JiraApi: Send + Sync {
    fn search_issues(&self, jql: &str) -> Result<Vec<JiraIssue>>;
    fn create_issue(&self, request: &CreateJiraIssueRequest) -> Result<JiraIssue>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraIssue {
    pub id: String,
    pub key: String,
    #[serde(default)]
    pub fields: JiraIssueFields,
}

impl JiraIssue {
    pub(crate) fn title(&self) -> &str {
        if self.fields.summary.trim().is_empty() {
            &self.key
        } else {
            &self.fields.summary
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraIssueFields {
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub description: Option<Value>,
    #[serde(default)]
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateJiraIssueRequest {
    pub fields: Map<String, Value>,
}

#[derive(Clone)]
pub struct RestJiraClient {
    pub(super) client: HttpClient,
    pub(super) site_url: String,
    pub(super) email: String,
    pub(super) api_token: String,
}

impl RestJiraClient {
    pub fn from_env(_base: &Utf8Path, site_url: &str) -> Result<Self> {
        let site_url = normalize_jira_site_url(site_url)?;
        let credentials = jira_credentials_from_env().ok_or_else(|| {
            anyhow!("FORGRA_JIRA_EMAIL and FORGRA_JIRA_API_TOKEN are required for Jira API access")
        })?;
        Self::new_validated(site_url, credentials.email, credentials.api_token)
    }

    pub fn new(_base: &Utf8Path, site_url: &str, email: String, api_token: String) -> Result<Self> {
        let site_url = normalize_jira_site_url(site_url)?;
        Self::new_validated(site_url, email, api_token)
    }

    fn new_validated(site_url: String, email: String, api_token: String) -> Result<Self> {
        let mut headers = HeaderMap::new();
        headers.insert(USER_AGENT, HeaderValue::from_static("forgra"));
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        let client = bounded_http::blocking_client_builder()
            .default_headers(headers)
            .build()
            .context("building Jira REST client")?;
        Ok(Self {
            client,
            site_url,
            email,
            api_token,
        })
    }

    pub(super) fn endpoint(&self, path: &str) -> String {
        format!(
            "{}/{}",
            self.site_url.trim_end_matches('/'),
            path.trim_start_matches('/')
        )
    }

    fn authed(&self, request: RequestBuilder) -> RequestBuilder {
        request.basic_auth(&self.email, Some(&self.api_token))
    }

    pub(super) fn post(&self, path: &str) -> RequestBuilder {
        self.authed(self.client.post(self.endpoint(path)))
    }
}

impl JiraApi for RestJiraClient {
    fn search_issues(&self, jql: &str) -> Result<Vec<JiraIssue>> {
        #[derive(Deserialize)]
        struct SearchResponse {
            #[serde(default)]
            issues: Vec<JiraIssue>,
            #[serde(default, rename = "nextPageToken")]
            next_page_token: Option<String>,
            #[serde(default, rename = "isLast")]
            is_last: Option<bool>,
        }

        let mut issues = Vec::new();
        let mut next_page_token: Option<String> = None;
        let mut pagination = ProviderPagination::new("Jira issue search");
        loop {
            let mut body = json!({
                "jql": jql,
                "maxResults": PROVIDER_PAGE_SIZE,
                "fields": ["summary", "description", "labels"],
            });
            if let Some(token) = next_page_token.as_deref() {
                body["nextPageToken"] = json!(token);
            }
            let text = bounded_http::send_text(
                || self.post("/rest/api/3/search/jql").json(&body),
                "Jira issue search API",
                HttpRetryPolicy::Idempotent,
            )?;
            let parsed: SearchResponse =
                serde_json::from_str(&text).context("parsing Jira issue search response")?;
            pagination.record_page(parsed.issues.len())?;
            issues.extend(parsed.issues);
            if parsed.is_last.unwrap_or(false) {
                break;
            }
            next_page_token =
                Some(pagination.next_cursor("nextPageToken", parsed.next_page_token)?);
        }
        Ok(issues)
    }

    fn create_issue(&self, request: &CreateJiraIssueRequest) -> Result<JiraIssue> {
        #[derive(Deserialize)]
        struct CreateIssueResponse {
            id: String,
            key: String,
        }

        let text = bounded_http::send_text(
            || {
                self.post("/rest/api/3/issue")
                    .json(&json!({ "fields": request.fields.clone() }))
            },
            "Jira create issue API",
            HttpRetryPolicy::Mutation,
        )?;
        let created: CreateIssueResponse =
            serde_json::from_str(&text).context("parsing Jira create issue response")?;
        Ok(JiraIssue {
            id: created.id,
            key: created.key,
            fields: JiraIssueFields {
                summary: request
                    .fields
                    .get("summary")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                description: request.fields.get("description").cloned(),
                labels: request
                    .fields
                    .get("labels")
                    .and_then(Value::as_array)
                    .map(|labels| {
                        labels
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default(),
            },
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JiraCredentials {
    pub email: String,
    pub api_token: String,
}

pub type SharedJiraApi = Arc<dyn JiraApi>;

pub fn real_jira_api(base: &Utf8Path, site_url: &str) -> Result<SharedJiraApi> {
    Ok(Arc::new(RestJiraClient::from_env(base, site_url)?))
}

pub fn jira_credentials_from_env() -> Option<JiraCredentials> {
    let email = env::var("FORGRA_JIRA_EMAIL")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())?;
    let api_token = env::var("FORGRA_JIRA_API_TOKEN")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())?;
    Some(JiraCredentials { email, api_token })
}

pub(crate) fn jira_issue_source(
    connector_id: &str,
    site_url: &str,
    issue: &JiraIssue,
) -> Result<TrackerItemSource> {
    let original_labels = issue.fields.labels.clone();
    let labels = sanitize_tracker_labels(&original_labels, "jira-label")?;
    Ok(TrackerItemSource {
        connector_id: Some(connector_id.to_owned()),
        provider: TrackerProvider::Jira,
        remote_id: issue.id.clone(),
        remote_key: issue.key.clone(),
        url: jira_issue_url(site_url, &issue.key),
        original_labels,
        labels,
        label_colors: std::collections::BTreeMap::new(),
    })
}

pub(super) fn jira_remote_issue(
    owner_root: &Utf8Path,
    connector_id: &str,
    site_url: &str,
    issue: &JiraIssue,
) -> Result<RemoteTrackerIssue> {
    Ok(RemoteTrackerIssue {
        title: issue.title().to_owned(),
        prompt: jira_issue_prompt(owner_root, site_url, issue)?,
        source: jira_issue_source(connector_id, site_url, issue)?,
        github: None,
    })
}

pub(super) fn jira_issue_prompt(
    owner_root: &Utf8Path,
    site_url: &str,
    issue: &JiraIssue,
) -> Result<String> {
    let body = issue
        .fields
        .description
        .as_ref()
        .map(jira_description_plain_text)
        .filter(|body| !body.trim().is_empty());
    let labels = issue.fields.labels.join(", ");
    let url = jira_issue_url(site_url, &issue.key);
    remote_issue_prompt(
        owner_root,
        RemoteIssuePrompt {
            provider: "Jira",
            remote_id: &issue.id,
            remote_key: Some(&issue.key),
            title: issue.title(),
            body: body.as_deref(),
            labels: (!labels.is_empty()).then_some(labels.as_str()),
            url: Some(&url),
        },
    )
}

pub(super) fn jira_create_issue_request(
    item: &ConnectorBacklogItem,
    tracker: &TrackerConnectorConfig,
    connector_id: &str,
) -> Result<CreateJiraIssueRequest> {
    let mut fields = Map::new();
    for (key, value) in &tracker.create_fields {
        fields.insert(key.clone(), value.clone());
    }
    fields.insert(
        "project".to_owned(),
        json!({ "key": jira_project_key(tracker, connector_id)? }),
    );
    fields.insert(
        "issuetype".to_owned(),
        json!({ "name": jira_issue_type(tracker, connector_id)? }),
    );
    fields.insert("summary".to_owned(), json!(item.title));
    fields.insert(
        "description".to_owned(),
        jira_adf_from_plain_text(&item.prompt),
    );
    fields.insert("labels".to_owned(), json!(tracker.create_labels()));
    Ok(CreateJiraIssueRequest { fields })
}

pub(super) fn default_jira_issue_type() -> String {
    "Task".to_owned()
}

pub(super) fn default_jira_sync_jql(project_key: &str) -> String {
    format!("project = {project_key} AND statusCategory != Done ORDER BY updated DESC")
}

pub(super) fn normalize_jira_site_url(site_url: &str) -> Result<String> {
    Ok(parse_jira_site_url(site_url)?
        .as_str()
        .trim_end_matches('/')
        .to_owned())
}

fn parse_jira_site_url(site_url: &str) -> Result<Url> {
    let trimmed = site_url.trim().trim_end_matches('/');
    crate::runtime_config::tui_document::validate_jira_site_url(trimmed)?;
    Ok(Url::parse(trimmed).expect("validated Jira URL parses"))
}

pub(crate) fn jira_site_url<'a>(
    tracker: &'a TrackerConnectorConfig,
    connector_id: &str,
) -> Result<&'a str> {
    tracker
        .site_url
        .as_deref()
        .ok_or_else(|| anyhow!("Jira tracker connector '{connector_id}' requires site_url"))
}

pub(super) fn jira_project_key<'a>(
    tracker: &'a TrackerConnectorConfig,
    connector_id: &str,
) -> Result<&'a str> {
    tracker
        .project_key
        .as_deref()
        .ok_or_else(|| anyhow!("Jira tracker connector '{connector_id}' requires project_key"))
}

pub(crate) fn jira_sync_jql<'a>(
    tracker: &'a TrackerConnectorConfig,
    connector_id: &str,
) -> Result<&'a str> {
    tracker
        .sync_jql
        .as_deref()
        .ok_or_else(|| anyhow!("Jira tracker connector '{connector_id}' requires sync_jql"))
}

pub(super) fn jira_issue_type<'a>(
    tracker: &'a TrackerConnectorConfig,
    connector_id: &str,
) -> Result<&'a str> {
    tracker
        .issue_type
        .as_deref()
        .ok_or_else(|| anyhow!("Jira tracker connector '{connector_id}' requires issue_type"))
}

pub(super) fn jira_issue_url(site_url: &str, key: &str) -> String {
    format!("{}/browse/{}", site_url.trim_end_matches('/'), key)
}

pub fn jira_adf_from_plain_text(text: &str) -> Value {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut paragraphs = Vec::new();
    let mut current = Vec::new();
    for line in normalized.lines() {
        if line.trim().is_empty() {
            if !current.is_empty() {
                paragraphs.push(std::mem::take(&mut current));
            }
        } else {
            current.push(line.to_owned());
        }
    }
    if !current.is_empty() {
        paragraphs.push(current);
    }
    if paragraphs.is_empty() {
        paragraphs.push(Vec::new());
    }

    let content = paragraphs
        .into_iter()
        .map(|lines| {
            let mut paragraph_content = Vec::new();
            for (index, line) in lines.into_iter().enumerate() {
                if index > 0 {
                    paragraph_content.push(json!({ "type": "hardBreak" }));
                }
                paragraph_content.push(json!({ "type": "text", "text": line }));
            }
            json!({
                "type": "paragraph",
                "content": paragraph_content,
            })
        })
        .collect::<Vec<_>>();

    json!({
        "type": "doc",
        "version": 1,
        "content": content,
    })
}

pub fn jira_description_plain_text(description: &Value) -> String {
    if let Some(text) = description.as_str() {
        return text.trim().to_owned();
    }
    let mut text = String::new();
    append_jira_adf_text(description, &mut text);
    normalize_plain_text_whitespace(&text)
}

fn append_jira_adf_text(node: &Value, out: &mut String) {
    match node.get("type").and_then(Value::as_str) {
        Some("text") => {
            if let Some(text) = node.get("text").and_then(Value::as_str) {
                out.push_str(text);
            }
            return;
        }
        Some("hardBreak") => {
            out.push('\n');
            return;
        }
        _ => {}
    }

    let block = matches!(
        node.get("type").and_then(Value::as_str),
        Some(
            "blockquote"
                | "codeBlock"
                | "heading"
                | "listItem"
                | "mediaSingle"
                | "panel"
                | "paragraph"
                | "rule"
        )
    );
    let start_len = out.len();
    if let Some(content) = node.get("content").and_then(Value::as_array) {
        for child in content {
            append_jira_adf_text(child, out);
        }
    }
    if block && out.len() > start_len {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
    }
}

fn normalize_plain_text_whitespace(text: &str) -> String {
    let mut normalized = String::new();
    let mut blank_lines = 0usize;
    for line in text.replace("\r\n", "\n").replace('\r', "\n").lines() {
        let line = line.trim_end();
        if line.trim().is_empty() {
            blank_lines += 1;
            if blank_lines <= 1 {
                normalized.push('\n');
            }
        } else {
            blank_lines = 0;
            normalized.push_str(line);
            normalized.push('\n');
        }
    }
    normalized.trim().to_owned()
}
