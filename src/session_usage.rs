//! Session-scoped observation for CLI harnesses. PTY output is never a billing source.
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;
use uuid::Uuid;

use crate::artifacts::{RequestUsageRecord, StepUsageMetrics};
use crate::project_environment::ProjectCommandEnvironment;
use crate::workflows::types::HarnessKind;

#[derive(Default)]
pub(crate) struct UsageLedger {
    sessions: BTreeMap<String, SessionUsage>,
    changed: bool,
}

#[derive(Default)]
struct SessionUsage {
    requests: BTreeMap<String, RequestUsageRecord>,
    totals: BTreeMap<Option<String>, RequestUsageRecord>,
}

impl UsageLedger {
    fn observe(&mut self, session: &str, request: &str, mut record: RequestUsageRecord) {
        if record.usage().is_empty() || session.is_empty() || request.is_empty() {
            return;
        }
        record.thread_id = Some(session.to_owned());
        record.turn_id = Some(request.to_owned());
        if record.model.is_none() {
            record
                .incomplete_reasons
                .push("observed_model_missing".into());
        }
        let requests = &mut self
            .sessions
            .entry(session.to_owned())
            .or_default()
            .requests;
        let previous = requests.get(request);
        if previous.is_some_and(|r| {
            r.input_tokens >= record.input_tokens
                && r.output_tokens >= record.output_tokens
                && (r.input_tokens > record.input_tokens || r.output_tokens > record.output_tokens)
        }) {
            return;
        }
        if previous != Some(&record) {
            requests.insert(request.to_owned(), record);
            self.changed = true;
        }
    }

    fn set_totals(&mut self, session: &str, totals: BTreeMap<Option<String>, RequestUsageRecord>) {
        let entry = self.sessions.entry(session.to_owned()).or_default();
        if entry.totals != totals {
            entry.totals = totals;
            self.changed = true;
        }
    }

    pub(crate) fn snapshot(&self) -> (StepUsageMetrics, Vec<RequestUsageRecord>) {
        let mut records = Vec::new();
        for (id, session) in &self.sessions {
            records.extend(session.requests.values().cloned());
            session.append_remainders(id, &mut records);
        }
        (sum_usage(records.iter()), records)
    }

    pub(crate) fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }
}

fn sum_usage<'a>(records: impl Iterator<Item = &'a RequestUsageRecord>) -> StepUsageMetrics {
    let mut total = StepUsageMetrics::default();
    for record in records {
        total.saturating_add_assign(record.usage());
    }
    total
}

impl SessionUsage {
    // Keep cumulative observations separate from requests so a late transcript or replay
    // automatically replaces the corresponding part of the estimate on the next snapshot.
    fn append_remainders(&self, session: &str, records: &mut Vec<RequestUsageRecord>) {
        if self.totals.is_empty() {
            return;
        }
        if let Some(total) = self.totals.get(&None) {
            append_remainder(session, total.clone(), self.requests.values(), records);
            return;
        }
        if self
            .requests
            .values()
            .all(|r| self.totals.contains_key(&r.model))
        {
            for (model, total) in &self.totals {
                let represented = self.requests.values().filter(|r| &r.model == model);
                append_remainder(session, total.clone(), represented, records);
            }
        } else {
            // An unknown model or a different provider alias prevents per-model subtraction.
            let total = sum_usage(self.totals.values());
            let summary = RequestUsageRecord {
                input_tokens: total.tokens_read,
                output_tokens: total.tokens_written,
                cached_input_tokens: total.tokens_cached,
                cache_write_input_tokens: Some(total.tokens_cache_written),
                ..Default::default()
            };
            append_remainder(session, summary, self.requests.values(), records);
        }
    }
}

fn append_remainder<'a>(
    session: &str,
    mut summary: RequestUsageRecord,
    requests: impl Iterator<Item = &'a RequestUsageRecord>,
    records: &mut Vec<RequestUsageRecord>,
) {
    summary.cache_write_input_tokens = summary.cache_writes();
    for request in requests {
        let writes = request.cache_writes().unwrap_or_default();
        summary.input_tokens = summary.input_tokens.saturating_sub(request.input_tokens);
        summary.output_tokens = summary.output_tokens.saturating_sub(request.output_tokens);
        summary.cached_input_tokens = summary
            .cached_input_tokens
            .saturating_sub(request.cached_input_tokens);
        summary.cache_write_input_tokens = summary
            .cache_write_input_tokens
            .map(|v| v.saturating_sub(writes));
        let short = request.cache_write_5m_tokens.unwrap_or_default();
        let long = request.cache_write_1h_tokens.unwrap_or_default();
        if writes == short.saturating_add(long) {
            summary.cache_write_5m_tokens = summary
                .cache_write_5m_tokens
                .map(|v| v.saturating_sub(short));
            summary.cache_write_1h_tokens = summary
                .cache_write_1h_tokens
                .map(|v| v.saturating_sub(long));
        } else {
            // The transcript did not identify which retention bucket to subtract.
            summary.cache_write_5m_tokens = None;
            summary.cache_write_1h_tokens = None;
        }
    }
    if summary.usage().is_empty() {
        return;
    }
    summary.thread_id = Some(session.to_owned());
    summary.turn_id = Some(format!(
        "summary:{}",
        summary.model.as_deref().unwrap_or("unattributed")
    ));
    summary
        .incomplete_reasons
        .push("request_boundaries_unknown".into());
    if summary.model.is_none() {
        summary
            .incomplete_reasons
            .push("observed_model_missing".into());
    }
    records.push(summary);
}

// Claude Code removes the context-window selector before sending the model ID to the API.
pub(crate) fn claude_api_model(id: &str) -> &str {
    id.strip_suffix("[1m]")
        .or_else(|| id.strip_suffix("[1M]"))
        .unwrap_or(id)
}

fn string(value: &Value) -> Option<String> {
    value.as_str().filter(|s| !s.is_empty()).map(str::to_owned)
}

fn counts(ordinary: &Value, output: &Value, read: &Value, write: &Value) -> RequestUsageRecord {
    let mut reasons = Vec::new();
    for (count, reason) in [
        (ordinary, "input_tokens_missing"),
        (output, "output_tokens_missing"),
        (read, "cached_input_tokens_missing"),
    ] {
        if count.as_u64().is_none() {
            reasons.push(reason.to_owned());
        }
    }
    let cached = read.as_u64().unwrap_or_default();
    RequestUsageRecord {
        input_tokens: ordinary
            .as_u64()
            .unwrap_or_default()
            .saturating_add(cached)
            .saturating_add(write.as_u64().unwrap_or_default()),
        output_tokens: output.as_u64().unwrap_or_default(),
        cached_input_tokens: cached,
        cache_write_input_tokens: write.as_u64(),
        incomplete_reasons: reasons,
        ..Default::default()
    }
}

// Deserializing only this projection skips transcript content, including large tool results.
#[derive(serde::Deserialize)]
struct ClaudeEvent {
    #[serde(rename = "type")]
    kind: String,
    #[serde(rename = "sessionId")]
    session: String,
    message: Option<ClaudeMessage>,
}

#[derive(serde::Deserialize)]
struct ClaudeMessage {
    id: Option<String>,
    model: Option<String>,
    provider: Option<String>,
    #[serde(default)]
    usage: Value,
}

fn claude_record(
    event: ClaudeEvent,
    session: &str,
    default_provider: &str,
    ledger: &mut UsageLedger,
) {
    if event.kind != "assistant" || event.session != session {
        return;
    }
    let Some(message) = event.message else {
        return;
    };
    let Some(id) = message.id else {
        return;
    };
    let usage = &message.usage;
    let mut record = counts(
        &usage["input_tokens"],
        &usage["output_tokens"],
        &usage["cache_read_input_tokens"],
        &usage["cache_creation_input_tokens"],
    );
    record.model = message
        .model
        .as_deref()
        .map(claude_api_model)
        .map(str::to_owned);
    record.provider = Some(
        message
            .provider
            .unwrap_or_else(|| default_provider.to_owned()),
    );
    apply_claude_usage_details(&mut record, usage);
    ledger.observe(session, &id, record);
}

fn apply_claude_usage_details(record: &mut RequestUsageRecord, usage: &Value) {
    record.service_tier = if usage["speed"] == "fast" {
        Some("fast".into())
    } else {
        string(&usage["service_tier"])
    };
    record.cache_write_5m_tokens = usage
        .pointer("/cache_creation/ephemeral_5m_input_tokens")
        .and_then(Value::as_u64);
    record.cache_write_1h_tokens = usage
        .pointer("/cache_creation/ephemeral_1h_input_tokens")
        .and_then(Value::as_u64);
    if record.cache_write_input_tokens.is_none() {
        record.input_tokens = record
            .input_tokens
            .saturating_add(record.cache_writes().unwrap_or_default());
    }
}

pub(crate) struct UsageCapture {
    pub(crate) args: Vec<OsString>,
    launch_id: String,
    offset: u64,
    next_poll: Instant,
    projects: PathBuf,
    file: Option<PathBuf>,
    provider: String,
}

impl UsageCapture {
    pub(crate) fn new(kind: HarnessKind, environment: &ProjectCommandEnvironment) -> Option<Self> {
        if kind.real_kind() != HarnessKind::Claude {
            return None;
        }
        let var = |key: &str| {
            environment
                .variables()
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| v.clone())
                .or_else(|| std::env::var_os(key))
        };
        let id = Uuid::new_v4().to_string();
        let config = var("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(|| std::env::home_dir().map(|p| p.join(".claude")))?;
        let provider = [
            ("CLAUDE_CODE_USE_BEDROCK", "bedrock"),
            ("CLAUDE_CODE_USE_VERTEX", "vertex"),
            ("CLAUDE_CODE_USE_FOUNDRY", "foundry"),
        ]
        .into_iter()
        .find(|(key, _)| var(key).is_some_and(|v| v == "1" || v == "true"))
        .map(|(_, p)| p)
        .unwrap_or_else(|| {
            if var("ANTHROPIC_BASE_URL").is_some_and(|v| {
                v.to_string_lossy().trim_end_matches('/') != "https://api.anthropic.com"
            }) {
                "gateway"
            } else {
                "anthropic"
            }
        });
        Some(Self {
            args: vec!["--session-id".into(), id.clone().into()],
            launch_id: id,
            offset: 0,
            next_poll: Instant::now(),
            projects: config.join("projects"),
            file: None,
            provider: provider.to_owned(),
        })
    }

    /// Claude's result envelope supplies per-model totals when transcripts are disabled.
    /// Fill only the portion not already represented by individual assistant messages.
    pub(crate) fn claude_result(&self, event: &Value, ledger: &mut UsageLedger) -> bool {
        if event["type"] != "result" || event["session_id"] != self.launch_id {
            return false;
        }
        let mut totals = BTreeMap::new();
        if let Some(models) = event["modelUsage"]
            .as_object()
            .filter(|rows| !rows.is_empty())
        {
            for (id, usage) in models {
                let counts = counts(
                    &usage["inputTokens"],
                    &usage["outputTokens"],
                    &usage["cacheReadInputTokens"],
                    &usage["cacheCreationInputTokens"],
                );
                let model = Some(claude_api_model(id).to_owned());
                let entry = totals
                    .entry(model.clone())
                    .or_insert_with(|| RequestUsageRecord {
                        model,
                        provider: Some(self.provider.clone()),
                        cache_write_input_tokens: Some(0),
                        ..Default::default()
                    });
                entry.input_tokens = entry.input_tokens.saturating_add(counts.input_tokens);
                entry.output_tokens = entry.output_tokens.saturating_add(counts.output_tokens);
                entry.cached_input_tokens = entry
                    .cached_input_tokens
                    .saturating_add(counts.cached_input_tokens);
                entry.cache_write_input_tokens = entry
                    .cache_write_input_tokens
                    .zip(counts.cache_write_input_tokens)
                    .map(|(a, b)| a.saturating_add(b));
                entry.incomplete_reasons.extend(counts.incomplete_reasons);
            }
        } else {
            let usage = &event["usage"];
            totals.insert(
                None,
                counts(
                    &usage["input_tokens"],
                    &usage["output_tokens"],
                    &usage["cache_read_input_tokens"],
                    &usage["cache_creation_input_tokens"],
                ),
            );
        }
        // The envelope reports retention and speed at the session level. These belong
        // to a model only when all of the reported usage belongs to that model.
        if totals.len() == 1
            && let Some(total) = totals.values_mut().next()
        {
            apply_claude_usage_details(total, &event["usage"]);
        }
        ledger.set_totals(&self.launch_id, totals);
        true
    }

    pub(crate) fn poll(&mut self, ledger: &mut UsageLedger, final_read: bool) {
        if !final_read && Instant::now() < self.next_poll {
            return;
        }
        self.next_poll = Instant::now() + Duration::from_millis(500);
        if self.file.is_none() {
            let Ok(dirs) = std::fs::read_dir(&self.projects) else {
                return;
            };
            let name = format!("{}.jsonl", self.launch_id);
            self.file = dirs
                .flatten()
                .map(|d| d.path().join(&name))
                .find(|p| p.is_file());
        }
        if let Some(path) = &self.file {
            read_new_lines(path, &mut self.offset, |event| {
                claude_record(event, &self.launch_id, &self.provider, ledger)
            });
        }
    }
}

fn read_new_lines<T: serde::de::DeserializeOwned>(
    path: &Path,
    offset: &mut u64,
    mut observe: impl FnMut(T),
) {
    let Ok(mut file) = File::open(path) else {
        return;
    };
    if file.metadata().is_ok_and(|m| m.len() < *offset) {
        *offset = 0;
    }
    if file.seek(SeekFrom::Start(*offset)).is_err() {
        return;
    }
    let mut reader = BufReader::new(file);
    let mut chunk = Vec::new();
    let mut length = 0u64;
    loop {
        chunk.clear();
        let Ok(size) = (&mut reader).take(64 * 1024).read_until(b'\n', &mut chunk) else {
            break;
        };
        if size == 0 {
            break;
        }
        length += size as u64;
        if !chunk.ends_with(b"\n") {
            continue;
        }
        let event = if length == size as u64 {
            serde_json::from_slice(&chunk).ok()
        } else {
            // Parse a complete oversized record from disk with bounded memory.
            File::open(path).ok().and_then(|mut f| {
                f.seek(SeekFrom::Start(*offset)).ok()?;
                serde_json::from_reader(BufReader::new(f.take(length))).ok()
            })
        };
        if let Some(event) = event {
            observe(event);
        }
        *offset += length;
        length = 0;
    }
}

#[cfg(test)]
mod tests;
