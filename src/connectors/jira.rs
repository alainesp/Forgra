use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use camino::{Utf8Path, Utf8PathBuf};
use reqwest::blocking::{Client as HttpClient, RequestBuilder};
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderValue, USER_AGENT};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use time::OffsetDateTime;
use url::Url;

use crate::artifacts::write_json;
use crate::bounded_http::{self, HttpRetryPolicy};
use crate::git::{GitRepo, run_git_at};
use crate::remote_tracker_prompt::{RemoteIssuePrompt, remote_issue_prompt};

use super::backlog::{ConnectorBacklogItem, RemoteTrackerIssue};
use super::config::{TrackerConnectorConfig, TrackerProvider, load_connector_config};
use super::source::{TrackerItemSource, sanitize_tracker_labels};
use super::{PROVIDER_PAGE_SIZE, ProviderPagination};

const JIRA_HOST_TRUST_FILE: &str = "info/forgra-jira-host-trust.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JiraHostTrustCommandReport {
    pub trust_path: Utf8PathBuf,
    pub normalized_origin: String,
    pub written: bool,
    pub built_in_trusted: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct JiraHostTrustStore {
    pub trusted_origins: BTreeMap<String, JiraHostTrustEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraHostTrustEntry {
    pub acknowledged_at: OffsetDateTime,
}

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
    pub fn from_env(base: &Utf8Path, site_url: &str) -> Result<Self> {
        let site_url = trusted_jira_site_url(base, site_url)?;
        let credentials = jira_credentials_from_env().ok_or_else(|| {
            anyhow!("FORGRA_JIRA_EMAIL and FORGRA_JIRA_API_TOKEN are required for Jira API access")
        })?;
        Self::new_trusted(site_url, credentials.email, credentials.api_token)
    }

    pub fn new(base: &Utf8Path, site_url: &str, email: String, api_token: String) -> Result<Self> {
        let site_url = trusted_jira_site_url(base, site_url)?;
        Self::new_trusted(site_url, email, api_token)
    }

    fn new_trusted(site_url: String, email: String, api_token: String) -> Result<Self> {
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
        .unwrap_or_default();
    let labels = issue.fields.labels.join(", ");
    let url = jira_issue_url(site_url, &issue.key);
    remote_issue_prompt(
        owner_root,
        RemoteIssuePrompt {
            provider: "Jira",
            remote_id: &issue.id,
            remote_key: Some(&issue.key),
            title: issue.title(),
            body: Some(&body),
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

pub fn normalize_jira_origin(site_url: &str) -> Result<String> {
    Ok(parse_jira_site_url(site_url)?
        .origin()
        .ascii_serialization())
}

pub fn is_builtin_trusted_jira_origin(origin: &str) -> bool {
    let Ok(parsed) = Url::parse(origin) else {
        return false;
    };
    if parsed.scheme() != "https"
        || parsed.username() != ""
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.path() != "/"
        || parsed.port().is_some()
    {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let Some(tenant) = host.strip_suffix(".atlassian.net") else {
        return false;
    };
    !tenant.is_empty() && !tenant.contains('.')
}

pub fn jira_host_trust_path_for_repo(repo_root: &Utf8Path) -> Result<Utf8PathBuf> {
    let path_text = run_git_at(repo_root, ["rev-parse", "--git-path", JIRA_HOST_TRUST_FILE])
        .with_context(|| format!("resolving Jira host trust path for '{repo_root}'"))?;
    let mut path = Utf8PathBuf::from(path_text.trim());
    if path.is_relative() {
        path = repo_root.join(path);
    }
    Ok(path)
}

pub fn load_jira_host_trust(repo_root: &Utf8Path) -> Result<JiraHostTrustStore> {
    let path = jira_host_trust_path_for_repo(repo_root)?;
    read_jira_host_trust_path(&path)
}

pub fn save_jira_host_trust(repo_root: &Utf8Path, trust: &JiraHostTrustStore) -> Result<()> {
    let path = jira_host_trust_path_for_repo(repo_root)?;
    write_json(path, trust)
}

pub fn trust_jira_host(repo_root: &Utf8Path, site_url: &str) -> Result<JiraHostTrustCommandReport> {
    let trust_path = jira_host_trust_path_for_repo(repo_root)?;
    let normalized_origin = normalize_jira_origin(site_url)?;
    let built_in_trusted = is_builtin_trusted_jira_origin(&normalized_origin);
    if built_in_trusted {
        return Ok(JiraHostTrustCommandReport {
            trust_path,
            normalized_origin,
            written: false,
            built_in_trusted,
        });
    }

    let mut trust = read_jira_host_trust_path(&trust_path)?;
    let written = if trust.trusted_origins.contains_key(&normalized_origin) {
        false
    } else {
        trust.trusted_origins.insert(
            normalized_origin.clone(),
            JiraHostTrustEntry {
                acknowledged_at: OffsetDateTime::now_utc(),
            },
        );
        write_json(&trust_path, &trust)?;
        true
    };
    Ok(JiraHostTrustCommandReport {
        trust_path,
        normalized_origin,
        written,
        built_in_trusted,
    })
}

pub fn collect_jira_host_trust_warnings(base: &Utf8Path) -> Vec<String> {
    collect_jira_host_trust_warnings_result(base).unwrap_or_default()
}

fn collect_jira_host_trust_warnings_result(base: &Utf8Path) -> Result<Vec<String>> {
    let config = load_connector_config(base)?;
    let repo = GitRepo::require(base)?;
    let trust_path = jira_host_trust_path_for_repo(&repo.root)?;
    let trust = read_jira_host_trust_path(&trust_path);
    let mut warnings = Vec::new();
    for (connector_id, tracker) in config.trackers {
        if !tracker.enabled || tracker.provider != TrackerProvider::Jira {
            continue;
        }
        let Some(site_url) = tracker.site_url.as_deref() else {
            continue;
        };
        let origin = normalize_jira_origin(site_url)?;
        if is_builtin_trusted_jira_origin(&origin) {
            continue;
        }
        match &trust {
            Ok(trust) if trust.trusted_origins.contains_key(&origin) => {}
            Ok(_) => warnings.push(untrusted_jira_host_warning(&connector_id, &origin)),
            Err(error) => warnings.push(format!(
                "Jira connector '{connector_id}' host trust could not be read at {trust_path}: {error:#}"
            )),
        }
    }
    Ok(warnings)
}

fn require_jira_host_trust(base: &Utf8Path, site_url: &str) -> Result<()> {
    let origin = normalize_jira_origin(site_url)?;
    if is_builtin_trusted_jira_origin(&origin) {
        return Ok(());
    }
    let repo =
        GitRepo::require(base).with_context(|| format!("checking Jira host trust for {origin}"))?;
    let trust_path = jira_host_trust_path_for_repo(&repo.root)?;
    let trust = read_jira_host_trust_path(&trust_path)?;
    if trust.trusted_origins.contains_key(&origin) {
        return Ok(());
    }
    bail!(
        "Jira host '{origin}' is not trusted for this repository; run `forgra trust jira-host {origin} --target {}` to acknowledge this custom Jira host before credentials are used",
        repo.root
    )
}

fn trusted_jira_site_url(base: &Utf8Path, site_url: &str) -> Result<String> {
    let site_url = normalize_jira_site_url(site_url)?;
    require_jira_host_trust(base, &site_url)?;
    Ok(site_url)
}

fn untrusted_jira_host_warning(connector_id: &str, origin: &str) -> String {
    format!(
        "Jira connector '{connector_id}' points at untrusted custom host {origin}; run `forgra trust jira-host {origin}` before syncing or creating Jira issues"
    )
}

fn read_jira_host_trust_path(path: &Utf8Path) -> Result<JiraHostTrustStore> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(JiraHostTrustStore::default());
        }
        Err(error) => return Err(error).with_context(|| format!("reading {path}")),
    };
    serde_json::from_str(&text).with_context(|| format!("parsing {path}"))
}

pub(super) fn normalize_jira_site_url(site_url: &str) -> Result<String> {
    Ok(parse_jira_site_url(site_url)?
        .as_str()
        .trim_end_matches('/')
        .to_owned())
}

fn parse_jira_site_url(site_url: &str) -> Result<Url> {
    let trimmed = site_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        bail!("Jira site_url must not be empty");
    }
    let parsed = Url::parse(trimmed).context("Jira site_url must be an absolute URL")?;
    if parsed.scheme() != "https" {
        bail!("Jira site_url must use https");
    }
    if parsed.host_str().is_none() {
        bail!("Jira site_url must include a host");
    }
    if parsed.username() != "" || parsed.password().is_some() {
        bail!("Jira site_url must not include userinfo");
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        bail!("Jira site_url must not include a query string or fragment");
    }
    Ok(parsed)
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
