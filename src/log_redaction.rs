use std::borrow::Cow;
use std::sync::OnceLock;

use regex::{Captures, Regex, RegexSet};

const REDACTED: &str = "[REDACTED]";
const SENSITIVE_KEY_PATTERN: &str =
    r"(?:AUTH[-_]?TOKEN|PRIVATE[-_]?KEY|ACCESS[-_]?KEY|API[-_]?KEY|PASSWORD|SECRET|TOKEN)";
const URL_USERINFO_PATTERN: &str = r"(?i)\b(https?://)([^/?#\s@]+@)";
const AUTHORIZATION_HEADER_PATTERN: &str = r"(?i)\b(Authorization\s*[:=]\s*)([^\r\n]*)";
const BEARER_BASIC_PATTERN: &str = r"(?i)\b(Bearer|Basic)(\s+)([A-Za-z0-9._~+/=-]{8,})";
const PROVIDER_TOKEN_PATTERN: &str = r"(?i)\b(?:github_pat_[A-Za-z0-9_]{20,}|(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9_]{20,}|lin_api_[A-Za-z0-9]{12,})\b";

fn image_payload_pattern() -> String {
    let signatures = IMAGE_SIGNATURES.join("|").replace('?', "[a-zA-Z0-9+/]");
    format!(
        r#"(?i:data:image(?:/|\\/)[^\s"'<>`),]*,[^\s"'<>`)]+)|(?:{signatures})[a-zA-Z0-9+/]{{24,}}={{0,2}}"#
    )
}

fn secret_option_value_pattern() -> String {
    format!(
        r#"(?i)(^|[\s,;])(-{{1,2}}[A-Za-z0-9_.-]*{})([:=])([^"'\s,;]+)"#,
        SENSITIVE_KEY_PATTERN
    )
}

fn command_secret_option_prefix_pattern() -> String {
    format!(
        r#"(?i)(?:^|[^A-Za-z0-9_.-])-{{1,2}}[A-Za-z0-9_.-]*{}["']?(?:[:=]|\s+)"#,
        SENSITIVE_KEY_PATTERN
    )
}

fn transcript_secret_option_pattern() -> String {
    format!(r"({})[^\r\n]*", command_secret_option_prefix_pattern())
}

fn secret_key_quoted_value_pattern() -> String {
    format!(
        r#"(?i)(^|[^A-Za-z0-9_])((?:["']?)(?:[A-Za-z_][A-Za-z0-9_.-]*)?{}(?:["']?)\s*[:=]\s*)(["'])([^"'\r\n]*)(["'])"#,
        SENSITIVE_KEY_PATTERN
    )
}

fn secret_key_unquoted_value_pattern() -> String {
    format!(
        r#"(?i)(^|[^A-Za-z0-9_])((?:["']?)(?:[A-Za-z_][A-Za-z0-9_.-]*)?{}(?:["']?)\s*[:=]\s*)([^"'\s,;]+)"#,
        SENSITIVE_KEY_PATTERN
    )
}

#[cfg(test)]
pub(crate) fn initialize_redaction_patterns() {
    let _ = url_userinfo_regex();
    let _ = authorization_header_regex();
    let _ = bearer_basic_regex();
    let _ = secret_option_value_regex();
    let _ = command_secret_option_prefix_regex();
    let _ = secret_key_name_regex();
    let _ = transcript_secret_option_regex();
    let _ = secret_key_quoted_value_regex();
    let _ = secret_key_unquoted_value_regex();
    let _ = provider_token_regex();
}

// PNG, JPEG, GIF, WebP and BMP. '?' is one variable base64 digit.
const IMAGE_SIGNATURES: [&str; 6] = [
    "iVBORw0KGgo",
    "/9j/",
    "R0lGODlh",
    "R0lGODdh",
    "UklGR??????XRUJQ",
    "Qk??????AAAA",
];

fn image_payloads() -> &'static Regex {
    static DATA: OnceLock<Regex> = OnceLock::new();
    DATA.get_or_init(|| Regex::new(&image_payload_pattern()).unwrap())
}

pub(crate) fn scrub_images(text: &str) -> std::borrow::Cow<'_, str> {
    // The provider envelope can itself contain serialized assistant JSON.
    // Keep the original whitespace and key order unless a field is sensitive.
    if text.trim_start().starts_with(['{', '['])
        && text.contains('"')
        && let Ok(mut object) = serde_json::from_str::<serde_json::Value>(text)
        && scrub_fields(&mut object, false, false)
    {
        return std::borrow::Cow::Owned(object.to_string());
    }
    image_payloads().replace_all(text, "[image omitted]")
}

enum Payload {
    Url,
    Base64,
}

impl Payload {
    fn contains(&self, c: char) -> bool {
        match self {
            Self::Url => !c.is_whitespace() && !matches!(c, ')' | '>' | '"' | '\'' | '<' | '`'),
            Self::Base64 => c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='),
        }
    }
}

// Only defer suffixes that can still become a match in image_payloads.
// The longest signature needs 16 characters followed by 24 base64 digits.
fn incomplete_image(text: &str) -> usize {
    // A MIME name or an empty data URL in a code example is ordinary
    // text. Hold a partial header until a payload actually follows it.
    let token = text
        .rsplit(|c| !Payload::Url.contains(c))
        .next()
        .unwrap_or("");
    for (i, _) in token.rmatch_indices(['d', 'D']) {
        let header = &token[i..];
        if [r"data:image/", r"data:image\/"].iter().any(|prefix| {
            header
                .get(..prefix.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
        }) && (!header.contains(',') || header.ends_with(','))
        {
            return header.len();
        }
    }
    let bytes = text.as_bytes();
    let tail = &bytes[bytes.len().saturating_sub(39)..];
    for i in 0..tail.len() {
        let suffix = &tail[i..];
        if [b"data:image/".as_slice(), br"data:image\/"]
            .iter()
            .any(|url| {
                url.get(..suffix.len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(suffix))
            })
        {
            return suffix.len();
        }
        for signature in IMAGE_SIGNATURES {
            if suffix[0] == signature.as_bytes()[0]
                && suffix.len() < signature.len() + 24
                && suffix
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
                && suffix
                    .iter()
                    .zip(signature.bytes())
                    .all(|(&b, s)| s == b'?' || b == s)
            {
                return suffix.len();
            }
        }
    }
    0
}

// An ACP image can interrupt a text token. Only release plain prose when
// the rest of the line cannot complete an image payload or a credential.
pub(crate) fn can_split_at_image(text: &str) -> bool {
    text.ends_with(char::is_whitespace)
        && !text.contains(['[', '!', '=', ':'])
        && !text
            .split(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '-'))
            .any(|word| is_secret_key_name(word) || word.split('-').any(is_auth_scheme))
}

#[derive(Default)]
pub(crate) struct ImageStream {
    object: Option<String>,
    started: bool,
    oversized: bool,
    overlap: String,
    hiding: Option<Payload>,
}

impl ImageStream {
    pub(crate) fn filter(&mut self, chunk: &str) -> String {
        self.filter_bounded(chunk, crate::harness_output::HARNESS_OUTPUT_TAIL_CAP)
    }

    pub(crate) fn filter_assistant(&mut self, chunk: &str) -> String {
        // A delta-only reply may have no other copy at completion.
        self.filter_bounded(chunk, crate::tui::image_history::MAX_STREAM_BYTES)
    }

    fn filter_bounded(&mut self, chunk: &str, limit: usize) -> String {
        // Structured assistant text may split the field name, MIME type and
        // byte array across arbitrary deltas. Check the complete object first.
        if !self.started {
            // An array of content blocks can arrive one byte at a time.
            // Once a Markdown label starts, release its opening brackets.
            let first = chunk.trim_start_matches(|c: char| c.is_whitespace() || c == '[');
            if first.is_empty()
                && (chunk.contains('[') || !self.overlap.is_empty())
                && self.overlap.len().saturating_add(chunk.len()) <= limit
            {
                self.overlap.push_str(chunk);
                return String::new();
            }
            self.started = !chunk.trim_start().is_empty();
            if first.starts_with('{') {
                self.object = Some(std::mem::take(&mut self.overlap));
            }
        }
        if let Some(object) = &mut self.object {
            if object.len().saturating_add(chunk.len()) > limit {
                self.oversized = true;
            }
            if !self.oversized {
                object.push_str(chunk);
            }
            return String::new();
        }
        self.filter_text(chunk)
    }

    fn filter_text(&mut self, mut chunk: &str) -> String {
        if let Some(payload) = &self.hiding {
            chunk = chunk.trim_start_matches(|c| payload.contains(c));
            if chunk.is_empty() {
                return String::new();
            }
            self.hiding = None;
        }
        let mut text = std::mem::take(&mut self.overlap);
        let mut cursor = 0;
        text.push_str(chunk);
        let mut safe = String::new();
        for found in image_payloads().find_iter(&text) {
            if cursor < found.start() {
                safe.push_str(&text[cursor..found.start()]);
            }
            safe.push_str("[image omitted]");
            cursor = found.end();
            if cursor == text.len() {
                self.hiding = Some(if found.as_str()[..5].eq_ignore_ascii_case("data:") {
                    Payload::Url
                } else {
                    Payload::Base64
                });
            }
        }
        let end = text.len() - incomplete_image(&text[cursor..]);
        safe.push_str(&text[cursor..end]);
        self.overlap.push_str(&text[end..]);
        safe
    }

    pub(crate) fn finish(&mut self) -> String {
        self.hiding = None;
        self.started = false;
        if let Some(object) = self.object.take() {
            if std::mem::take(&mut self.oversized) {
                return "[oversized diagnostic omitted]".into();
            }
            return scrub_images(&object).into_owned();
        }
        std::mem::take(&mut self.overlap)
    }
}

// Sanitize before truncating a diagnostic tail. Individual deltas can be
// arbitrary fragments, so raw JSONL keeps their envelope only.
pub(crate) fn scrub_payload(value: &mut serde_json::Value, raw: bool) {
    scrub_fields(value, raw, false);
}

// Container names, source paths and file lists are also commonly called
// image(s). Only establish a payload context for binary fields or byte arrays.
fn scrub_image_value(value: &mut serde_json::Value, raw: bool) -> bool {
    if let Some(items) = value.as_array_mut() {
        if !items.is_empty() && items.iter().all(|v| v.as_u64().is_some_and(|b| b <= 255)) {
            *value = serde_json::Value::String("[payload omitted]".into());
            return true;
        }
        let mut changed = false;
        for item in items {
            changed |= scrub_image_value(item, raw);
        }
        return changed;
    }
    let binary = ["bytes", "blob", "data"]
        .iter()
        .any(|key| value.get(key).is_some())
        || value
            .get("source")
            .is_some_and(|s| s.is_array() || s.is_object());
    scrub_fields(value, raw, binary)
}

fn scrub_fields(value: &mut serde_json::Value, raw: bool, image_context: bool) -> bool {
    use serde_json::Value;
    let mut changed = false;
    match value {
        Value::Array(items) => {
            for item in items {
                changed |= scrub_fields(item, raw, image_context);
            }
        }
        Value::Object(fields) => {
            if raw
                && fields
                    .get("method")
                    .and_then(Value::as_str)
                    .is_some_and(|s| s.ends_with("/outputDelta"))
                && let Some(output) = fields.get_mut("params").and_then(|v| v.get_mut("output"))
            {
                *output = Value::String("[payload omitted]".into());
                changed = true;
            }
            let image = image_context
                || ["type", "kind", "method"].iter().any(|key| {
                    fields
                        .get(*key)
                        .and_then(Value::as_str)
                        .is_some_and(|s| s.to_ascii_lowercase().contains("image"))
                })
                || ["mimeType", "mime_type", "media_type", "mediaType"]
                    .iter()
                    .any(|key| {
                        fields.get(*key).and_then(Value::as_str).is_some_and(|s| {
                            s.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("image/"))
                        })
                    });
            for (key, field) in fields {
                if (raw && key == "delta")
                    || matches!(
                        key.as_str(),
                        "base64"
                            | "b64_json"
                            | "imageBase64"
                            | "image_data"
                            | "imageData"
                            | "partial_image_b64"
                            | "partialImageB64"
                            | "partialImage"
                            | "imageBytes"
                            | "image_base64"
                            | "inlineData"
                            | "inline_data"
                    )
                    || (image
                        && matches!(
                            key.as_str(),
                            "result"
                                | "data"
                                | "bytes"
                                | "blob"
                                | "content"
                                | "source"
                                | "image"
                                | "images"
                        ))
                {
                    if field != "[payload omitted]" {
                        *field = Value::String("[payload omitted]".into());
                        changed = true;
                    }
                } else if matches!(key.as_str(), "image" | "images") {
                    changed |= scrub_image_value(field, raw);
                } else {
                    changed |= scrub_fields(field, raw, image);
                }
            }
        }
        Value::String(text) => {
            if let std::borrow::Cow::Owned(s) = scrub_images(text) {
                *text = s;
                changed = true;
            }
        }
        _ => {}
    }
    changed
}

// Hold structured diagnostics across reads, including pretty-printed and
// prefixed objects. Never feed an oversized object's tail to the log buffer.
#[derive(Default)]
pub(crate) struct StderrObjects {
    object: String,
    depth: usize,
    quoted: bool,
    escaped: bool,
}

impl StderrObjects {
    pub(crate) fn filter(&mut self, chunk: &str) -> String {
        use crate::harness_output::HARNESS_OUTPUT_TAIL_CAP;
        let mut output = String::new();
        for ch in chunk.chars() {
            if self.depth == 0 && ch != '{' {
                output.push(ch);
                continue;
            }
            if self.object.len() <= HARNESS_OUTPUT_TAIL_CAP {
                self.object.push(ch);
            }
            if self.escaped {
                self.escaped = false;
            } else if self.quoted && ch == '\\' {
                self.escaped = true;
            } else if ch == '"' {
                self.quoted = !self.quoted;
            } else if !self.quoted && ch == '{' {
                self.depth += 1;
            } else if !self.quoted && ch == '}' {
                self.depth -= 1;
                if self.depth == 0 {
                    if self.object.len() > HARNESS_OUTPUT_TAIL_CAP {
                        output.push_str("[oversized diagnostic omitted]");
                    } else if let Ok(mut value) =
                        serde_json::from_str::<serde_json::Value>(&self.object)
                    {
                        scrub_payload(&mut value, true);
                        output.push_str(&value.to_string());
                    } else if self.object[1..].trim_start().starts_with('"') {
                        output.push_str("[invalid diagnostic omitted]");
                    } else {
                        output.push_str(&self.object);
                    }
                    self.object.clear();
                }
            }
        }
        output
    }

    pub(crate) fn finish(&self) -> &'static str {
        if self.depth == 0 {
            ""
        } else {
            "[incomplete diagnostic omitted]"
        }
    }
}

pub(crate) fn provider_log(text: &str) -> String {
    text.split_inclusive('\n')
        .map(|line| {
            if let Ok(mut value) = serde_json::from_str::<serde_json::Value>(line)
                && (value.is_object() || value.is_array())
            {
                scrub_payload(&mut value, true);
                let mut output = value.to_string();
                if line.ends_with('\n') {
                    output.push('\n');
                }
                output
            } else {
                scrub_images(line).into_owned()
            }
        })
        .collect()
}

pub(crate) fn redact_secrets(text: &str) -> String {
    redact_secrets_cow(text).into_owned()
}

fn redaction_precheck_set() -> &'static RegexSet {
    static SET: OnceLock<RegexSet> = OnceLock::new();
    SET.get_or_init(|| {
        RegexSet::new([
            image_payload_pattern(),
            URL_USERINFO_PATTERN.to_owned(),
            AUTHORIZATION_HEADER_PATTERN.to_owned(),
            BEARER_BASIC_PATTERN.to_owned(),
            secret_option_value_pattern(),
            transcript_secret_option_pattern(),
            secret_key_quoted_value_pattern(),
            secret_key_unquoted_value_pattern(),
            PROVIDER_TOKEN_PATTERN.to_owned(),
        ])
        .expect("valid redaction regex set")
    })
}

fn may_contain_json_image_envelope(text: &str) -> bool {
    text.trim_start().starts_with(['{', '[']) && text.contains('"')
}

fn apply_cow_stage<'a>(current: Cow<'a, str>, transform: fn(&str) -> Cow<'_, str>) -> Cow<'a, str> {
    match current {
        Cow::Borrowed(text) => transform(text),
        Cow::Owned(text) => match transform(&text) {
            Cow::Borrowed(_) => Cow::Owned(text),
            Cow::Owned(replacement) => Cow::Owned(replacement),
        },
    }
}

pub(crate) fn redact_secrets_cow(text: &str) -> Cow<'_, str> {
    if !may_contain_json_image_envelope(text) && !redaction_precheck_set().is_match(text) {
        return Cow::Borrowed(text);
    }
    let current = scrub_images(text);
    let current = apply_cow_stage(current, replace_url_userinfo);
    let current = apply_cow_stage(current, replace_authorization_headers);
    let current = apply_cow_stage(current, replace_bearer_basic_tokens);
    let current = apply_cow_stage(current, replace_secret_option_values);
    let current = apply_cow_stage(current, replace_secret_key_values);
    apply_cow_stage(current, replace_provider_tokens)
}

pub(crate) fn redact_command_args(args: &[String]) -> Vec<String> {
    let mut redacted = Vec::with_capacity(args.len());
    let mut redact_next = false;

    for arg in args {
        if redact_next {
            redacted.push(REDACTED.to_owned());
            redact_next = false;
            continue;
        }

        if is_auth_scheme(arg) || is_authorization_key(arg) {
            redacted.push(arg.clone());
            redact_next = true;
            continue;
        }

        redact_next = is_secret_option_name(arg);
        redacted.push(redact_command_text(arg));
    }

    redacted
}

pub(crate) fn redact_command_text(text: &str) -> String {
    let mut display = redact_secrets(text);
    if let Some(prefix) = command_secret_option_prefix_regex().find(&display) {
        // A value can contain spaces or embedded shell syntax, so redact
        // through the end of this argument before quoting it for display.
        display.replace_range(prefix.end().., REDACTED);
    }
    display
}

pub(crate) fn redact_transcript_text(text: &str) -> String {
    // A transcript body may contain many unrelated lines after the command.
    if !may_contain_json_image_envelope(text) && !redaction_precheck_set().is_match(text) {
        return text.to_owned();
    }
    let redacted = redact_secrets_cow(text);
    transcript_secret_option_regex()
        .replace_all(redacted.as_ref(), |captures: &Captures<'_>| {
            format!("{}{}", &captures[1], REDACTED)
        })
        .into_owned()
}

fn replace_url_userinfo(text: &str) -> Cow<'_, str> {
    url_userinfo_regex().replace_all(text, |captures: &Captures<'_>| {
        format!("{}{}@", &captures[1], REDACTED)
    })
}

fn replace_authorization_headers(text: &str) -> Cow<'_, str> {
    authorization_header_regex().replace_all(text, |captures: &Captures<'_>| {
        format!(
            "{}{}",
            &captures[1],
            redact_authorization_value(&captures[2])
        )
    })
}

fn replace_bearer_basic_tokens(text: &str) -> Cow<'_, str> {
    bearer_basic_regex().replace_all(text, |captures: &Captures<'_>| {
        format!("{}{}{}", &captures[1], &captures[2], REDACTED)
    })
}

fn replace_secret_option_values(text: &str) -> Cow<'_, str> {
    secret_option_value_regex().replace_all(text, |captures: &Captures<'_>| {
        format!(
            "{}{}{}{}",
            &captures[1], &captures[2], &captures[3], REDACTED
        )
    })
}

fn replace_secret_key_values(text: &str) -> Cow<'_, str> {
    let redacted = secret_key_quoted_value_regex().replace_all(text, |captures: &Captures<'_>| {
        format!(
            "{}{}{}{}{}",
            &captures[1], &captures[2], &captures[3], REDACTED, &captures[5]
        )
    });
    let replaced = secret_key_unquoted_value_regex()
        .replace_all(redacted.as_ref(), |captures: &Captures<'_>| {
            format!("{}{}{}", &captures[1], &captures[2], REDACTED)
        });
    match replaced {
        Cow::Borrowed(_) => match redacted {
            Cow::Borrowed(_) => Cow::Borrowed(text),
            Cow::Owned(value) => Cow::Owned(value),
        },
        Cow::Owned(value) => Cow::Owned(value),
    }
}

fn replace_provider_tokens(text: &str) -> Cow<'_, str> {
    provider_token_regex().replace_all(text, REDACTED)
}

fn redact_authorization_value(value: &str) -> String {
    let leading_len = value.len() - value.trim_start().len();
    let trailing_len = value.len() - value.trim_end().len();
    let leading = &value[..leading_len];
    let trailing_start = value.len() - trailing_len;
    let trailing = &value[trailing_start..];
    let core = &value[leading_len..trailing_start];

    let (open_quote, inner, close_quote) = quoted_inner(core);
    let replacement = auth_scheme_redaction(inner).unwrap_or_else(|| REDACTED.to_owned());
    format!("{leading}{open_quote}{replacement}{close_quote}{trailing}")
}

fn quoted_inner(value: &str) -> (&str, &str, &str) {
    for quote in ["\"", "'"] {
        if let Some(rest) = value.strip_prefix(quote)
            && let Some(inner) = rest.strip_suffix(quote)
        {
            return (quote, inner, quote);
        }
    }
    ("", value, "")
}

fn auth_scheme_redaction(value: &str) -> Option<String> {
    let leading_len = value.len() - value.trim_start().len();
    let leading = &value[..leading_len];
    let trimmed = &value[leading_len..];
    let scheme_len = trimmed
        .char_indices()
        .find(|(_, ch)| ch.is_whitespace())
        .map(|(index, _)| index)?;
    let scheme = &trimmed[..scheme_len];
    if scheme.eq_ignore_ascii_case("bearer") || scheme.eq_ignore_ascii_case("basic") {
        Some(format!("{leading}{scheme} {REDACTED}"))
    } else {
        None
    }
}

fn is_auth_scheme(arg: &str) -> bool {
    arg.eq_ignore_ascii_case("bearer") || arg.eq_ignore_ascii_case("basic")
}

fn is_authorization_key(arg: &str) -> bool {
    let trimmed = arg.trim_matches(|ch: char| ch == ':' || ch == '=' || ch.is_whitespace());
    trimmed.eq_ignore_ascii_case("authorization")
}

fn is_secret_option_name(arg: &str) -> bool {
    if !arg.starts_with('-') || arg.contains('=') || arg.contains(':') {
        return false;
    }
    is_secret_key_name(arg.trim_start_matches('-'))
}

pub(crate) fn is_secret_key_name(name: &str) -> bool {
    secret_key_name_regex().is_match(name.trim_matches(['"', '\'']))
}

fn secret_key_name_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(&format!("(?i)(?:{SENSITIVE_KEY_PATTERN}|AUTHORIZATION)$")).expect("valid regex")
    })
}

fn url_userinfo_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(URL_USERINFO_PATTERN).expect("valid regex"))
}

fn authorization_header_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(AUTHORIZATION_HEADER_PATTERN).expect("valid regex"))
}

fn bearer_basic_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(BEARER_BASIC_PATTERN).expect("valid regex"))
}

fn secret_option_value_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(&secret_option_value_pattern()).expect("valid regex"))
}

fn command_secret_option_prefix_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(&command_secret_option_prefix_pattern()).expect("valid regex"))
}

fn transcript_secret_option_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(&transcript_secret_option_pattern()).expect("valid regex"))
}

fn secret_key_quoted_value_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(&secret_key_quoted_value_pattern()).expect("valid regex"))
}

fn secret_key_unquoted_value_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(&secret_key_unquoted_value_pattern()).expect("valid regex"))
}

fn provider_token_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(PROVIDER_TOKEN_PATTERN).expect("valid regex"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialize_redaction_patterns_is_idempotent_and_preserves_redaction() {
        initialize_redaction_patterns();
        initialize_redaction_patterns();

        assert_eq!(
            redact_secrets(
                "fetch https://token@github.com with --api-key=abcdefghijk and github_pat_abcdefghijklmnopqrstuvwxyz1234567890"
            ),
            "fetch https://[REDACTED]@github.com with --api-key=[REDACTED] and [REDACTED]"
        );
    }

    #[test]
    fn redact_url_userinfo() {
        assert_eq!(
            redact_secrets("fetch https://token@github.com/owner/repo"),
            "fetch https://[REDACTED]@github.com/owner/repo"
        );
    }

    #[test]
    fn redact_authorization_bearer_and_basic_headers() {
        let input =
            "Authorization: Bearer abcdefghijk\nAuthorization=Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ==";
        let expected = "Authorization: Bearer [REDACTED]\nAuthorization=Basic [REDACTED]";
        assert_eq!(redact_secrets(input), expected);
    }

    #[test]
    fn redact_authorization_values_with_unicode_and_quotes() {
        for (value, expected) in [
            ("…", "[REDACTED]"),
            ("…example", "[REDACTED]"),
            ("exampleé", "[REDACTED]"),
            ("Bearer example🔒", "Bearer [REDACTED]"),
            ("'…example'", "'[REDACTED]'"),
            ("\"Basic пример\"  ", "\"Basic [REDACTED]\"  "),
            ("'example…", "[REDACTED]"),
            ("'example\"", "[REDACTED]"),
            ("'", "[REDACTED]"),
            ("plain", "[REDACTED]"),
        ] {
            assert_eq!(
                redact_secrets(&format!("Authorization: {value}")),
                format!("Authorization: {expected}")
            );
        }
    }

    #[test]
    fn redact_standalone_bearer_and_basic_values() {
        assert_eq!(
            redact_secrets("curl -H 'Bearer abcdefghijk' and Basic QWxhZGRpbjpvcGVu"),
            "curl -H 'Bearer [REDACTED]' and Basic [REDACTED]"
        );
    }

    #[test]
    fn redact_secret_name_key_value_forms() {
        let input =
            r#"GITHUB_TOKEN=ghp_plainvalue "api_key": "secret value" --private-key=abc123456"#;
        let expected =
            r#"GITHUB_TOKEN=[REDACTED] "api_key": "[REDACTED]" --private-key=[REDACTED]"#;
        assert_eq!(redact_secrets(input), expected);
    }

    #[test]
    fn redact_provider_prefixed_tokens() {
        let input = "github_pat_abcdefghijklmnopqrstuvwxyz1234567890 and lin_api_abcdefghijklmnopqrstuvwxyz123456";
        assert_eq!(redact_secrets(input), "[REDACTED] and [REDACTED]");
    }

    #[test]
    fn redact_command_args_handles_split_secret_values() {
        let args = vec![
            "curl".to_owned(),
            "--api-key".to_owned(),
            "abcdefghijk".to_owned(),
            "-H".to_owned(),
            "Authorization: Bearer ghp_abcdefghijklmnopqrstuvwxyz1234567890".to_owned(),
        ];
        assert_eq!(
            redact_command_args(&args),
            vec![
                "curl".to_owned(),
                "--api-key".to_owned(),
                REDACTED.to_owned(),
                "-H".to_owned(),
                "Authorization: Bearer [REDACTED]".to_owned(),
            ]
        );
    }

    #[test]
    fn redact_command_args_handles_split_auth_values() {
        let args = vec![
            "curl".to_owned(),
            "Bearer".to_owned(),
            "abcdefghijk".to_owned(),
            "Authorization:".to_owned(),
            "Basic abcdefghijk".to_owned(),
        ];

        assert_eq!(
            redact_command_args(&args),
            vec![
                "curl".to_owned(),
                "Bearer".to_owned(),
                REDACTED.to_owned(),
                "Authorization:".to_owned(),
                REDACTED.to_owned(),
            ]
        );
    }

    #[test]
    fn redact_command_args_handles_prefixed_secret_option_names() {
        let args = vec![
            "--service-token".to_owned(),
            "token-value".to_owned(),
            "--service-api-key".to_owned(),
            "api-key-value".to_owned(),
            "--service-private-key".to_owned(),
            "private-key-value".to_owned(),
        ];

        assert_eq!(
            redact_command_args(&args),
            vec![
                "--service-token".to_owned(),
                REDACTED.to_owned(),
                "--service-api-key".to_owned(),
                REDACTED.to_owned(),
                "--service-private-key".to_owned(),
                REDACTED.to_owned(),
            ]
        );
    }

    #[test]
    fn redact_prefixed_secret_key_value_forms() {
        let input =
            r#"SERVICE_TOKEN=token SERVICE_API_KEY:abc "SERVICE_PRIVATE_KEY": "secret value""#;
        let expected = r#"SERVICE_TOKEN=[REDACTED] SERVICE_API_KEY:[REDACTED] "SERVICE_PRIVATE_KEY": "[REDACTED]""#;
        assert_eq!(redact_secrets(input), expected);
    }

    #[test]
    fn redact_normal_output_remains_unchanged() {
        let input = "commit 0123456789abcdef0123456789abcdef01234567\nstatus: all checks passed\n";
        assert_eq!(redact_secrets(input), input);
    }

    #[test]
    fn redact_secrets_still_scrubs_json_image_envelopes_without_magic_header() {
        let payload = "A".repeat(256);
        let input = format!(r#"{{"type":"image","data":"{payload}"}}"#);
        let redacted = redact_secrets(&input);
        assert!(!redacted.contains(&payload), "{redacted}");
        assert!(redacted.contains("[payload omitted]"), "{redacted}");
    }
}
