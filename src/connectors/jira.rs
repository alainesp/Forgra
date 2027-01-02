use std::env;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use camino::Utf8Path;
use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use reqwest::StatusCode;
use reqwest::blocking::{Client as HttpClient, RequestBuilder};
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderValue, USER_AGENT};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use url::Url;

use crate::bounded_http::{self, HttpRetryPolicy};
use crate::github::encode_path_segment;
use crate::remote_tracker_prompt::{RemoteIssuePrompt, remote_issue_prompt};

use super::backlog::RemoteTrackerIssue;
use super::config::{TrackerConnectorConfig, TrackerProvider};
use super::source::{TrackerItemSource, sanitize_tracker_labels};
use super::{PROVIDER_PAGE_SIZE, ProviderPagination};

pub trait JiraApi: Send + Sync {
    fn myself(&self) -> Result<JiraUser>;
    fn get_issue(&self, issue_id_or_key: &str) -> Result<JiraIssue>;
    fn list_transitions(&self, issue_id_or_key: &str) -> Result<Vec<JiraTransition>>;
    fn transition_issue(&self, issue_id_or_key: &str, transition_id: &str) -> Result<()>;
    fn assign_issue(&self, issue_id_or_key: &str, account_id: &str) -> Result<()>;
    fn search_issues(&self, jql: &str) -> Result<Vec<JiraIssue>>;
    fn create_issue(&self, request: &CreateJiraIssueRequest) -> Result<JiraIssue>;
    fn update_issue(&self, issue_id_or_key: &str, request: &UpdateJiraIssueRequest) -> Result<()>;
    fn create_comment(&self, issue_id_or_key: &str, body: &Value) -> Result<JiraComment>;
    fn update_comment(
        &self,
        issue_id_or_key: &str,
        comment_id: &str,
        body: &Value,
    ) -> Result<Option<JiraComment>>;
    fn add_issue_labels(&self, issue_id_or_key: &str, labels: &[String]) -> Result<()>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraStatusCategory {
    pub key: String,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraStatus {
    pub name: String,
    #[serde(default, rename = "statusCategory")]
    pub status_category: Option<JiraStatusCategory>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraUser {
    #[serde(rename = "accountId")]
    pub account_id: String,
    #[serde(default, rename = "displayName")]
    pub display_name: Option<String>,
    #[serde(default, rename = "emailAddress")]
    pub email_address: Option<String>,
}

impl JiraUser {
    pub fn display_label(&self) -> String {
        self.display_name
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .or_else(|| {
                self.email_address
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
            })
            .unwrap_or(self.account_id.trim())
            .to_owned()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraTransition {
    pub id: String,
    pub name: String,
    pub to: JiraStatus,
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
    #[serde(default)]
    pub status: Option<JiraStatus>,
    #[serde(default)]
    pub assignee: Option<JiraUser>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateJiraIssueRequest {
    pub fields: Map<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdateJiraIssueRequest {
    pub summary: Option<String>,
    pub description: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraComment {
    pub id: String,
    #[serde(default, rename = "self")]
    pub self_url: Option<String>,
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

    pub(super) fn get(&self, path: &str) -> RequestBuilder {
        self.authed(self.client.get(self.endpoint(path)))
    }

    pub(super) fn post(&self, path: &str) -> RequestBuilder {
        self.authed(self.client.post(self.endpoint(path)))
    }

    pub(super) fn put(&self, path: &str) -> RequestBuilder {
        self.authed(self.client.put(self.endpoint(path)))
    }
}

impl JiraApi for RestJiraClient {
    fn myself(&self) -> Result<JiraUser> {
        let text = bounded_http::send_text(
            || self.get("/rest/api/3/myself"),
            "Jira myself API",
            HttpRetryPolicy::Idempotent,
        )?;
        serde_json::from_str(&text).context("parsing Jira myself response")
    }

    fn get_issue(&self, issue_id_or_key: &str) -> Result<JiraIssue> {
        let encoded = encode_path_segment(issue_id_or_key);
        let path = format!(
            "/rest/api/3/issue/{encoded}?fields=summary,description,labels,status,assignee"
        );
        let text = bounded_http::send_text(
            || self.get(&path),
            "Jira get issue API",
            HttpRetryPolicy::Idempotent,
        )?;
        serde_json::from_str(&text).context("parsing Jira get issue response")
    }

    fn list_transitions(&self, issue_id_or_key: &str) -> Result<Vec<JiraTransition>> {
        #[derive(Deserialize)]
        struct TransitionsResponse {
            #[serde(default)]
            transitions: Vec<JiraTransition>,
        }
        let encoded = encode_path_segment(issue_id_or_key);
        let path = format!("/rest/api/3/issue/{encoded}/transitions");
        let text = bounded_http::send_text(
            || self.get(&path),
            "Jira list transitions API",
            HttpRetryPolicy::Idempotent,
        )?;
        let parsed: TransitionsResponse =
            serde_json::from_str(&text).context("parsing Jira transitions response")?;
        Ok(parsed.transitions)
    }

    fn transition_issue(&self, issue_id_or_key: &str, transition_id: &str) -> Result<()> {
        let encoded = encode_path_segment(issue_id_or_key);
        let path = format!("/rest/api/3/issue/{encoded}/transitions");
        let body = json!({ "transition": { "id": transition_id } });
        let _ = bounded_http::send_text(
            || self.post(&path).json(&body),
            "Jira transition issue API",
            HttpRetryPolicy::Mutation,
        )?;
        Ok(())
    }

    fn assign_issue(&self, issue_id_or_key: &str, account_id: &str) -> Result<()> {
        let encoded = encode_path_segment(issue_id_or_key);
        let path = format!("/rest/api/3/issue/{encoded}/assignee");
        let body = json!({ "accountId": account_id });
        let _ = bounded_http::send_text(
            || self.put(&path).json(&body),
            "Jira assign issue API",
            HttpRetryPolicy::Mutation,
        )?;
        Ok(())
    }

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
                "fields": ["summary", "description", "labels", "status", "assignee"],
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
                status: None,
                assignee: None,
            },
        })
    }

    fn update_issue(&self, issue_id_or_key: &str, request: &UpdateJiraIssueRequest) -> Result<()> {
        let mut fields = Map::new();
        if let Some(summary) = &request.summary {
            fields.insert("summary".to_owned(), json!(summary));
        }
        if let Some(description) = &request.description {
            fields.insert("description".to_owned(), description.clone());
        }
        if fields.is_empty() {
            return Ok(());
        }
        let encoded = encode_path_segment(issue_id_or_key);
        let path = format!("/rest/api/3/issue/{encoded}");
        let body = json!({ "fields": Value::Object(fields) });
        let _ = bounded_http::send_text(
            || self.put(&path).json(&body),
            "Jira update issue API",
            HttpRetryPolicy::Mutation,
        )?;
        Ok(())
    }

    fn create_comment(&self, issue_id_or_key: &str, body: &Value) -> Result<JiraComment> {
        let encoded = encode_path_segment(issue_id_or_key);
        let path = format!("/rest/api/3/issue/{encoded}/comment");
        let payload = json!({ "body": body });
        let text = bounded_http::send_text(
            || self.post(&path).json(&payload),
            "Jira create comment API",
            HttpRetryPolicy::Mutation,
        )?;
        serde_json::from_str(&text).context("parsing Jira create comment response")
    }

    fn update_comment(
        &self,
        issue_id_or_key: &str,
        comment_id: &str,
        body: &Value,
    ) -> Result<Option<JiraComment>> {
        let encoded_issue = encode_path_segment(issue_id_or_key);
        let encoded_comment = encode_path_segment(comment_id);
        let path = format!("/rest/api/3/issue/{encoded_issue}/comment/{encoded_comment}");
        let payload = json!({ "body": body });
        match bounded_http::send_text(
            || self.put(&path).json(&payload),
            "Jira update comment API",
            HttpRetryPolicy::Mutation,
        ) {
            Ok(text) => serde_json::from_str(&text)
                .context("parsing Jira update comment response")
                .map(Some),
            Err(error) if bounded_http::is_http_status(&error, StatusCode::NOT_FOUND) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn add_issue_labels(&self, issue_id_or_key: &str, labels: &[String]) -> Result<()> {
        if labels.is_empty() {
            return Ok(());
        }
        let encoded = encode_path_segment(issue_id_or_key);
        let path = format!("/rest/api/3/issue/{encoded}");
        let label_ops = labels
            .iter()
            .map(|label| json!({ "add": label }))
            .collect::<Vec<_>>();
        let body = json!({
            "update": {
                "labels": label_ops,
            }
        });
        let _ = bounded_http::send_text(
            || self.put(&path).json(&body),
            "Jira add issue labels API",
            HttpRetryPolicy::Mutation,
        )?;
        Ok(())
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
    Ok(TrackerItemSource {
        connector_id: Some(connector_id.to_owned()),
        provider: TrackerProvider::Jira,
        remote_id: issue.id.clone(),
        remote_key: issue.key.clone(),
        url: jira_issue_url(site_url, &issue.key),
        original_labels,
        labels,
        label_colors: std::collections::BTreeMap::new(),
        remote_status,
        remote_assignees,
        locally_created: false,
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

pub(super) fn jira_create_issue_request_with_content(
    title: &str,
    body: &str,
    body_is_markdown: bool,
    labels: &[String],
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
    fields.insert("summary".to_owned(), json!(title));
    let description = if body_is_markdown {
        jira_adf_from_markdown(body)
    } else {
        jira_adf_from_plain_text(body)
    };
    fields.insert("description".to_owned(), description);
    fields.insert("labels".to_owned(), json!(labels));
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

pub fn jira_adf_from_markdown(markdown: &str) -> Value {
    let normalized = markdown.replace("\r\n", "\n").replace('\r', "\n");
    if normalized.trim().is_empty() {
        return json!({
            "type": "doc",
            "version": 1,
            "content": [adf_empty_paragraph()],
        });
    }

    let options = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES;
    let parser = Parser::new_ext(&normalized, options);
    let mut builder = JiraAdfMarkdownBuilder::default();
    for event in parser {
        builder.handle_event(event);
    }
    builder.finish()
}

fn adf_empty_paragraph() -> Value {
    json!({
        "type": "paragraph",
        "content": [],
    })
}

fn is_safe_adf_link_href(href: &str) -> Option<String> {
    let parsed = Url::parse(href.trim()).ok()?;
    matches!(parsed.scheme(), "http" | "https").then(|| parsed.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum AdfMark {
    Strong,
    Em,
    Strike,
    Link(String),
}

impl AdfMark {
    fn to_json(&self) -> Value {
        match self {
            Self::Strong => json!({ "type": "strong" }),
            Self::Em => json!({ "type": "em" }),
            Self::Strike => json!({ "type": "strike" }),
            Self::Link(href) => json!({ "type": "link", "attrs": { "href": href } }),
        }
    }
}

enum AdfContainer {
    Doc {
        blocks: Vec<Value>,
        inline: Vec<Value>,
    },
    Heading {
        level: u8,
        restricted_parent: bool,
        inline: Vec<Value>,
    },
    Paragraph {
        inline: Vec<Value>,
    },
    BlockQuote {
        blocks: Vec<Value>,
        inline: Vec<Value>,
        nested: bool,
    },
    BulletList {
        items: Vec<Value>,
    },
    OrderedList {
        start: u64,
        items: Vec<Value>,
    },
    ListItem {
        blocks: Vec<Value>,
        inline: Vec<Value>,
    },
    CodeBlock {
        language: Option<String>,
        text: String,
    },
    Table {
        rows: Vec<Vec<String>>,
        current_row: Vec<String>,
        current_cell: String,
        in_cell: bool,
    },
    FootnoteDefinition {
        label: String,
        blocks: Vec<Value>,
        inline: Vec<Value>,
    },
}

struct ImageFrame {
    emitted_alt: bool,
    title: String,
}

struct JiraAdfMarkdownBuilder {
    stack: Vec<AdfContainer>,
    marks: Vec<AdfMark>,
    link_pushed: Vec<bool>,
    images: Vec<ImageFrame>,
}

impl Default for JiraAdfMarkdownBuilder {
    fn default() -> Self {
        Self {
            stack: vec![AdfContainer::Doc {
                blocks: Vec::new(),
                inline: Vec::new(),
            }],
            marks: Vec::new(),
            link_pushed: Vec::new(),
            images: Vec::new(),
        }
    }
}

impl JiraAdfMarkdownBuilder {
    fn in_restricted_parent(&self) -> bool {
        self.stack.iter().any(|container| {
            matches!(
                container,
                AdfContainer::BlockQuote { .. } | AdfContainer::ListItem { .. }
            )
        })
    }

    fn in_code_block(&self) -> bool {
        matches!(self.stack.last(), Some(AdfContainer::CodeBlock { .. }))
    }

    fn in_table(&self) -> bool {
        matches!(self.stack.last(), Some(AdfContainer::Table { .. }))
    }

    fn flush_top_inline(&mut self) {
        if let Some(
            AdfContainer::Doc { blocks, inline }
            | AdfContainer::BlockQuote { blocks, inline, .. }
            | AdfContainer::ListItem { blocks, inline }
            | AdfContainer::FootnoteDefinition { blocks, inline, .. },
        ) = self.stack.last_mut()
            && !inline.is_empty()
        {
            let content = std::mem::take(inline);
            blocks.push(json!({
                "type": "paragraph",
                "content": content,
            }));
        }
    }

    fn push_block(&mut self, block: Value) {
        self.flush_top_inline();
        if let Some(top) = self.stack.last_mut() {
            match top {
                AdfContainer::Doc { blocks, .. }
                | AdfContainer::BlockQuote { blocks, .. }
                | AdfContainer::ListItem { blocks, .. }
                | AdfContainer::FootnoteDefinition { blocks, .. } => blocks.push(block),
                AdfContainer::BulletList { items } | AdfContainer::OrderedList { items, .. } => {
                    if block.get("type").and_then(Value::as_str) == Some("listItem") {
                        items.push(block);
                    } else {
                        items.push(json!({
                            "type": "listItem",
                            "content": [block],
                        }));
                    }
                }
                _ => {
                    if let Some(AdfContainer::Doc { blocks, .. }) = self.stack.first_mut() {
                        blocks.push(block);
                    }
                }
            }
        }
    }

    fn push_inline(&mut self, node: Value) {
        if let Some(
            AdfContainer::Heading { inline, .. }
            | AdfContainer::Paragraph { inline }
            | AdfContainer::Doc { inline, .. }
            | AdfContainer::BlockQuote { inline, .. }
            | AdfContainer::ListItem { inline, .. }
            | AdfContainer::FootnoteDefinition { inline, .. },
        ) = self.stack.last_mut()
        {
            inline.push(node);
        }
    }

    fn build_text_node(&self, text: &str, inline_code: bool) -> Option<Value> {
        if text.is_empty() {
            return None;
        }
        let mut marks = Vec::new();
        if inline_code {
            marks.push(json!({ "type": "code" }));
            if let Some(link) = self
                .marks
                .iter()
                .rev()
                .find(|mark| matches!(mark, AdfMark::Link(_)))
            {
                marks.push(link.to_json());
            }
        } else {
            let mut has_strong = false;
            let mut has_em = false;
            let mut has_strike = false;
            let mut active_link: Option<&AdfMark> = None;
            for mark in &self.marks {
                match mark {
                    AdfMark::Strong if !has_strong => {
                        has_strong = true;
                        marks.push(mark.to_json());
                    }
                    AdfMark::Em if !has_em => {
                        has_em = true;
                        marks.push(mark.to_json());
                    }
                    AdfMark::Strike if !has_strike => {
                        has_strike = true;
                        marks.push(mark.to_json());
                    }
                    AdfMark::Link(_) => {
                        active_link = Some(mark);
                    }
                    _ => {}
                }
            }
            if let Some(link) = active_link {
                marks.push(link.to_json());
            }
        }
        if marks.is_empty() {
            Some(json!({ "type": "text", "text": text }))
        } else {
            Some(json!({ "type": "text", "text": text, "marks": marks }))
        }
    }

    fn emit_text(&mut self, text: &str, inline_code: bool) {
        if text.is_empty() {
            return;
        }
        if let Some(image) = self.images.last_mut() {
            image.emitted_alt = true;
        }
        if let Some(AdfContainer::CodeBlock { text: buf, .. }) = self.stack.last_mut() {
            buf.push_str(text);
            return;
        }
        if let Some(AdfContainer::Table {
            current_cell,
            in_cell,
            ..
        }) = self.stack.last_mut()
        {
            if *in_cell {
                current_cell.push_str(text);
            }
            return;
        }
        if let Some(node) = self.build_text_node(text, inline_code) {
            self.push_inline(node);
        }
    }

    fn handle_event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.handle_start_tag(tag),
            Event::End(tag_end) => self.handle_end_tag(tag_end),
            Event::Text(text) => self.emit_text(&text, false),
            Event::Code(code) => self.emit_text(&code, true),
            Event::InlineMath(math) | Event::DisplayMath(math) => self.emit_text(&math, true),
            Event::InlineHtml(html) => self.emit_text(&html, false),
            Event::Html(html) => {
                if self.in_code_block() || self.in_table() {
                    self.emit_text(&html, false);
                } else {
                    let trimmed = html.trim();
                    if !trimmed.is_empty() {
                        self.push_block(json!({
                            "type": "paragraph",
                            "content": [{ "type": "text", "text": trimmed }],
                        }));
                    }
                }
            }
            Event::SoftBreak => {
                if let Some(AdfContainer::CodeBlock { text, .. }) = self.stack.last_mut() {
                    text.push('\n');
                } else if let Some(AdfContainer::Table {
                    current_cell,
                    in_cell,
                    ..
                }) = self.stack.last_mut()
                {
                    if *in_cell {
                        current_cell.push(' ');
                    }
                } else {
                    self.emit_text(" ", false);
                }
            }
            Event::HardBreak => {
                if let Some(AdfContainer::CodeBlock { text, .. }) = self.stack.last_mut() {
                    text.push('\n');
                } else if let Some(AdfContainer::Table {
                    current_cell,
                    in_cell,
                    ..
                }) = self.stack.last_mut()
                {
                    if *in_cell {
                        current_cell.push(' ');
                    }
                } else {
                    self.push_inline(json!({ "type": "hardBreak" }));
                }
            }
            Event::Rule => {
                self.flush_top_inline();
                if self.in_restricted_parent() {
                    self.push_block(json!({
                        "type": "paragraph",
                        "content": [{ "type": "text", "text": "---" }],
                    }));
                } else {
                    self.push_block(json!({ "type": "rule" }));
                }
            }
            Event::FootnoteReference(label) => {
                self.emit_text(&format!("[{label}]"), false);
            }
            Event::TaskListMarker(checked) => {
                self.emit_text(if checked { "[x] " } else { "[ ] " }, false);
            }
        }
    }

    fn handle_start_tag(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => {
                if !self.in_table() {
                    self.flush_top_inline();
                    self.stack
                        .push(AdfContainer::Paragraph { inline: Vec::new() });
                }
            }
            Tag::Heading { level, .. } => {
                self.flush_top_inline();
                let level_num = match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    HeadingLevel::H4 => 4,
                    HeadingLevel::H5 => 5,
                    HeadingLevel::H6 => 6,
                };
                let restricted_parent = self.in_restricted_parent();
                self.stack.push(AdfContainer::Heading {
                    level: level_num,
                    restricted_parent,
                    inline: Vec::new(),
                });
            }
            Tag::BlockQuote(_) => {
                self.flush_top_inline();
                let nested = self.in_restricted_parent();
                self.stack.push(AdfContainer::BlockQuote {
                    blocks: Vec::new(),
                    inline: Vec::new(),
                    nested,
                });
            }
            Tag::List(start) => {
                self.flush_top_inline();
                match start {
                    Some(order) => self.stack.push(AdfContainer::OrderedList {
                        start: order,
                        items: Vec::new(),
                    }),
                    None => self
                        .stack
                        .push(AdfContainer::BulletList { items: Vec::new() }),
                }
            }
            Tag::Item => {
                self.stack.push(AdfContainer::ListItem {
                    blocks: Vec::new(),
                    inline: Vec::new(),
                });
            }
            Tag::CodeBlock(kind) => {
                self.flush_top_inline();
                let language = match kind {
                    CodeBlockKind::Fenced(info) => info
                        .split(|ch: char| ch.is_whitespace() || ch == ',')
                        .next()
                        .map(str::trim)
                        .filter(|lang| !lang.is_empty())
                        .map(str::to_owned),
                    CodeBlockKind::Indented => None,
                };
                self.stack.push(AdfContainer::CodeBlock {
                    language,
                    text: String::new(),
                });
            }
            Tag::Table(_) => {
                self.flush_top_inline();
                self.stack.push(AdfContainer::Table {
                    rows: Vec::new(),
                    current_row: Vec::new(),
                    current_cell: String::new(),
                    in_cell: false,
                });
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some(AdfContainer::Table { current_row, .. }) = self.stack.last_mut() {
                    current_row.clear();
                }
            }
            Tag::TableCell => {
                if let Some(AdfContainer::Table {
                    current_cell,
                    in_cell,
                    ..
                }) = self.stack.last_mut()
                {
                    current_cell.clear();
                    *in_cell = true;
                }
            }
            Tag::FootnoteDefinition(label) => {
                self.flush_top_inline();
                self.stack.push(AdfContainer::FootnoteDefinition {
                    label: label.into_string(),
                    blocks: Vec::new(),
                    inline: Vec::new(),
                });
            }
            Tag::Strong => self.marks.push(AdfMark::Strong),
            Tag::Emphasis => self.marks.push(AdfMark::Em),
            Tag::Strikethrough => self.marks.push(AdfMark::Strike),
            Tag::Link { dest_url, .. } => {
                if let Some(safe_href) = is_safe_adf_link_href(&dest_url) {
                    self.marks.push(AdfMark::Link(safe_href));
                    self.link_pushed.push(true);
                } else {
                    self.link_pushed.push(false);
                }
            }
            Tag::Image { title, .. } => {
                self.images.push(ImageFrame {
                    emitted_alt: false,
                    title: title.trim().to_owned(),
                });
            }
            Tag::HtmlBlock
            | Tag::DefinitionList
            | Tag::DefinitionListTitle
            | Tag::DefinitionListDefinition
            | Tag::Superscript
            | Tag::Subscript
            | Tag::MetadataBlock(_) => {}
        }
    }

    fn handle_end_tag(&mut self, tag_end: TagEnd) {
        match tag_end {
            TagEnd::Paragraph => {
                if !self.in_table()
                    && let Some(AdfContainer::Paragraph { inline }) = self.stack.pop()
                {
                    self.push_block(json!({
                        "type": "paragraph",
                        "content": inline,
                    }));
                }
            }
            TagEnd::Heading(_) => {
                if let Some(AdfContainer::Heading {
                    level,
                    restricted_parent,
                    mut inline,
                }) = self.stack.pop()
                {
                    if restricted_parent {
                        for node in &mut inline {
                            add_strong_mark_if_allowed(node);
                        }
                        self.push_block(json!({
                            "type": "paragraph",
                            "content": inline,
                        }));
                    } else {
                        self.push_block(json!({
                            "type": "heading",
                            "attrs": { "level": level },
                            "content": inline,
                        }));
                    }
                }
            }
            TagEnd::BlockQuote(_) => {
                self.flush_top_inline();
                if let Some(AdfContainer::BlockQuote {
                    mut blocks, nested, ..
                }) = self.stack.pop()
                {
                    if nested {
                        for block in blocks {
                            self.push_block(block);
                        }
                    } else {
                        if blocks.is_empty() {
                            blocks.push(adf_empty_paragraph());
                        }
                        self.push_block(json!({
                            "type": "blockquote",
                            "content": blocks,
                        }));
                    }
                }
            }
            TagEnd::List(_) => match self.stack.pop() {
                Some(AdfContainer::BulletList { items }) if !items.is_empty() => {
                    self.push_block(json!({
                        "type": "bulletList",
                        "content": items,
                    }));
                }
                Some(AdfContainer::OrderedList { start, items }) if !items.is_empty() => {
                    let node = if start != 1 {
                        json!({
                            "type": "orderedList",
                            "attrs": { "order": start },
                            "content": items,
                        })
                    } else {
                        json!({
                            "type": "orderedList",
                            "content": items,
                        })
                    };
                    self.push_block(node);
                }
                _ => {}
            },
            TagEnd::Item => {
                self.flush_top_inline();
                if let Some(AdfContainer::ListItem { mut blocks, .. }) = self.stack.pop() {
                    if blocks.is_empty() {
                        blocks.push(adf_empty_paragraph());
                    }
                    self.push_block(json!({
                        "type": "listItem",
                        "content": blocks,
                    }));
                }
            }
            TagEnd::CodeBlock => {
                if let Some(AdfContainer::CodeBlock { language, text }) = self.stack.pop() {
                    let trimmed = text.strip_suffix('\n').unwrap_or(&text);
                    let content = if trimmed.is_empty() {
                        Vec::new()
                    } else {
                        vec![json!({ "type": "text", "text": trimmed })]
                    };
                    let node = match language {
                        Some(language) => json!({
                            "type": "codeBlock",
                            "attrs": { "language": language },
                            "content": content,
                        }),
                        None => json!({
                            "type": "codeBlock",
                            "content": content,
                        }),
                    };
                    self.push_block(node);
                }
            }
            TagEnd::TableCell => {
                if let Some(AdfContainer::Table {
                    current_row,
                    current_cell,
                    in_cell,
                    ..
                }) = self.stack.last_mut()
                {
                    current_row.push(current_cell.trim().to_owned());
                    current_cell.clear();
                    *in_cell = false;
                }
            }
            TagEnd::TableHead | TagEnd::TableRow => {
                if let Some(AdfContainer::Table {
                    rows, current_row, ..
                }) = self.stack.last_mut()
                    && !current_row.is_empty()
                {
                    rows.push(std::mem::take(current_row));
                }
            }
            TagEnd::Table => {
                if let Some(AdfContainer::Table { rows, .. }) = self.stack.pop()
                    && !rows.is_empty()
                {
                    let mut content = Vec::new();
                    for row in rows {
                        let line = row.join(" | ");
                        if line.trim().is_empty() {
                            continue;
                        }
                        if !content.is_empty() {
                            content.push(json!({ "type": "hardBreak" }));
                        }
                        content.push(json!({ "type": "text", "text": line }));
                    }
                    if !content.is_empty() {
                        self.push_block(json!({
                            "type": "paragraph",
                            "content": content,
                        }));
                    }
                }
            }
            TagEnd::FootnoteDefinition => {
                self.flush_top_inline();
                if let Some(AdfContainer::FootnoteDefinition {
                    label, mut blocks, ..
                }) = self.stack.pop()
                {
                    let prefix = format!("[{label}]: ");
                    if let Some(first) = blocks.first_mut()
                        && first.get("type").and_then(Value::as_str) == Some("paragraph")
                        && let Some(content) =
                            first.get_mut("content").and_then(Value::as_array_mut)
                    {
                        content.insert(0, json!({ "type": "text", "text": prefix }));
                    } else {
                        blocks.insert(
                            0,
                            json!({
                                "type": "paragraph",
                                "content": [{ "type": "text", "text": prefix.trim_end() }],
                            }),
                        );
                    }
                    for block in blocks {
                        self.push_block(block);
                    }
                }
            }
            TagEnd::Strong => {
                if let Some(pos) = self
                    .marks
                    .iter()
                    .rposition(|mark| matches!(mark, AdfMark::Strong))
                {
                    self.marks.remove(pos);
                }
            }
            TagEnd::Emphasis => {
                if let Some(pos) = self
                    .marks
                    .iter()
                    .rposition(|mark| matches!(mark, AdfMark::Em))
                {
                    self.marks.remove(pos);
                }
            }
            TagEnd::Strikethrough => {
                if let Some(pos) = self
                    .marks
                    .iter()
                    .rposition(|mark| matches!(mark, AdfMark::Strike))
                {
                    self.marks.remove(pos);
                }
            }
            TagEnd::Link => {
                if self.link_pushed.pop() == Some(true)
                    && let Some(pos) = self
                        .marks
                        .iter()
                        .rposition(|mark| matches!(mark, AdfMark::Link(_)))
                {
                    self.marks.remove(pos);
                }
            }
            TagEnd::Image => {
                if let Some(frame) = self.images.pop()
                    && !frame.emitted_alt
                    && !frame.title.is_empty()
                {
                    self.emit_text(&frame.title, false);
                }
            }
            TagEnd::HtmlBlock
            | TagEnd::DefinitionList
            | TagEnd::DefinitionListTitle
            | TagEnd::DefinitionListDefinition
            | TagEnd::Superscript
            | TagEnd::Subscript
            | TagEnd::MetadataBlock(_) => {}
        }
    }

    fn finish(mut self) -> Value {
        self.flush_top_inline();
        let mut blocks = match self.stack.into_iter().next() {
            Some(AdfContainer::Doc { blocks, .. }) => blocks,
            _ => Vec::new(),
        };
        if blocks.is_empty() {
            blocks.push(adf_empty_paragraph());
        }
        json!({
            "type": "doc",
            "version": 1,
            "content": blocks,
        })
    }
}

fn add_strong_mark_if_allowed(node: &mut Value) {
    if node.get("type").and_then(Value::as_str) != Some("text") {
        return;
    }
    let Some(obj) = node.as_object_mut() else {
        return;
    };
    let marks = obj
        .entry("marks".to_owned())
        .or_insert_with(|| Value::Array(Vec::new()));
    let Some(array) = marks.as_array_mut() else {
        return;
    };
    let has_code_or_strong = array.iter().any(|mark| {
        matches!(
            mark.get("type").and_then(Value::as_str),
            Some("code" | "strong")
        )
    });
    if !has_code_or_strong {
        array.push(json!({ "type": "strong" }));
    }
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

#[cfg(test)]
mod adf_tests {
    use super::*;

    fn assert_no_empty_text_nodes(node: &Value) {
        if node.get("type").and_then(Value::as_str) == Some("text") {
            let text = node
                .get("text")
                .and_then(Value::as_str)
                .expect("text node must have string text");
            assert!(!text.is_empty(), "empty text node emitted: {node}");
            if let Some(marks) = node.get("marks").and_then(Value::as_array) {
                let has_code = marks
                    .iter()
                    .any(|m| m.get("type").and_then(Value::as_str) == Some("code"));
                if has_code {
                    for mark in marks {
                        let mark_type = mark.get("type").and_then(Value::as_str).unwrap();
                        assert!(
                            matches!(mark_type, "code" | "link"),
                            "code mark cannot combine with {mark_type}: {node}"
                        );
                    }
                }
            }
        }
        if let Some(children) = node.get("content").and_then(Value::as_array) {
            for child in children {
                assert_no_empty_text_nodes(child);
            }
        }
    }

    #[test]
    fn jira_adf_from_markdown_converts_blocks_lists_code_quotes_rules_and_inline_marks() {
        let md = "\
# Heading 1

## Heading 2

###### Heading 6

A paragraph with **bold**, *italic*, ~~strike~~, `inline_code`, **`bold_code`**, [safe](https://example.com/docs), [code link `fn()`](http://example.org/api), and [bad](javascript:alert(1)).

> Quoted paragraph
>
> ### Heading inside quote
>
> > Nested quote
>
> ---

- First item
  - Nested bullet
- Second item

3. Ordered three
4. Ordered four

```rust
fn main() {
    println!(\"hi\");
}
```

```
plain block
```

```rust
```

---

| Col A | Col B |
| --- | --- |
| Val 1 | Val 2 |

![Architecture diagram](https://example.com/img.png)

<div>Raw HTML block</div>
";

        let doc = jira_adf_from_markdown(md);
        assert_eq!(doc["type"], "doc");
        assert_eq!(doc["version"], 1);
        assert_no_empty_text_nodes(&doc);

        let blocks = doc["content"].as_array().expect("doc content array");
        assert_eq!(blocks[0]["type"], "heading");
        assert_eq!(blocks[0]["attrs"]["level"], 1);
        assert_eq!(blocks[1]["type"], "heading");
        assert_eq!(blocks[1]["attrs"]["level"], 2);
        assert_eq!(blocks[2]["type"], "heading");
        assert_eq!(blocks[2]["attrs"]["level"], 6);

        // Paragraph inline marks + link scheme validation + code mark exclusivity
        let para_content = blocks[3]["content"].as_array().unwrap();
        assert!(para_content.iter().any(|n| {
            n["text"] == "bold"
                && n["marks"]
                    .as_array()
                    .is_some_and(|m| m.iter().any(|x| x["type"] == "strong"))
        }));
        assert!(para_content.iter().any(|n| {
            n["text"] == "italic"
                && n["marks"]
                    .as_array()
                    .is_some_and(|m| m.iter().any(|x| x["type"] == "em"))
        }));
        assert!(para_content.iter().any(|n| {
            n["text"] == "strike"
                && n["marks"]
                    .as_array()
                    .is_some_and(|m| m.iter().any(|x| x["type"] == "strike"))
        }));
        assert!(
            para_content
                .iter()
                .any(|n| { n["text"] == "bold_code" && n["marks"] == json!([{ "type": "code" }]) })
        );
        assert!(para_content.iter().any(|n| {
            n["text"] == "safe"
                && n["marks"]
                    == json!([{ "type": "link", "attrs": { "href": "https://example.com/docs" } }])
        }));
        assert!(para_content.iter().any(|n| {
            n["text"] == "fn()"
                && n["marks"]
                    == json!([
                        { "type": "code" },
                        { "type": "link", "attrs": { "href": "http://example.org/api" } }
                    ])
        }));
        // javascript: link renders text without link mark
        let bad_link = para_content
            .iter()
            .find(|n| n["text"] == "bad")
            .expect("bad link text rendered");
        assert!(bad_link.get("marks").is_none(), "{bad_link}");

        // Blockquote contains only valid ADF blockquote children (no heading/blockquote/rule)
        let quote = blocks
            .iter()
            .find(|b| b["type"] == "blockquote")
            .expect("blockquote");
        for child in quote["content"].as_array().unwrap() {
            let kind = child["type"].as_str().unwrap();
            assert!(
                !matches!(kind, "heading" | "blockquote" | "rule"),
                "invalid child {kind} in blockquote: {quote}"
            );
        }

        // Nested bullet list inside listItem
        let bullet = blocks
            .iter()
            .find(|b| b["type"] == "bulletList")
            .expect("bulletList");
        let first_item_children = bullet["content"][0]["content"].as_array().unwrap();
        assert_eq!(first_item_children[0]["type"], "paragraph");
        assert_eq!(first_item_children[1]["type"], "bulletList");

        // Ordered list preserves custom starting order
        let ordered = blocks
            .iter()
            .find(|b| b["type"] == "orderedList")
            .expect("orderedList");
        assert_eq!(ordered["attrs"]["order"], 3);

        // Code blocks (fenced with language, without language, and empty)
        let code_blocks: Vec<&Value> = blocks.iter().filter(|b| b["type"] == "codeBlock").collect();
        assert_eq!(code_blocks.len(), 3);
        assert_eq!(code_blocks[0]["attrs"]["language"], "rust");
        assert!(
            code_blocks[0]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("fn main()")
        );
        assert!(code_blocks[0]["content"][0].get("marks").is_none());
        assert!(code_blocks[1].get("attrs").is_none());
        assert_eq!(code_blocks[2]["content"], json!([]));

        // Rule present at top-level
        assert!(blocks.iter().any(|b| b["type"] == "rule"));

        // Table degraded to readable paragraph
        let plain = jira_description_plain_text(&doc);
        assert!(plain.contains("Col A | Col B"), "{plain}");
        assert!(plain.contains("Val 1 | Val 2"), "{plain}");
        assert!(plain.contains("Architecture diagram"), "{plain}");
        assert!(plain.contains("Raw HTML block"), "{plain}");
    }

    #[test]
    fn jira_adf_from_markdown_handles_empty_whitespace_and_data_links() {
        for empty in ["", "   \n\t\r\n  "] {
            let doc = jira_adf_from_markdown(empty);
            assert_eq!(
                doc,
                json!({
                    "type": "doc",
                    "version": 1,
                    "content": [{ "type": "paragraph", "content": [] }]
                })
            );
            assert_no_empty_text_nodes(&doc);
        }

        let data_link = jira_adf_from_markdown("[payload](data:text/html,<script>1</script>)");
        assert_no_empty_text_nodes(&data_link);
        let node = &data_link["content"][0]["content"][0];
        assert_eq!(node["text"], "payload");
        assert!(node.get("marks").is_none());

        let upper_scheme = jira_adf_from_markdown("[docs](HTTPS://Example.COM/path)");
        assert_no_empty_text_nodes(&upper_scheme);
        assert_eq!(
            upper_scheme["content"][0]["content"][0]["marks"],
            json!([{ "type": "link", "attrs": { "href": "https://example.com/path" } }])
        );
    }
}
