use std::sync::OnceLock;

use regex::{Captures, Regex};

const REDACTED: &str = "[REDACTED]";
const SENSITIVE_KEY_PATTERN: &str =
    r"(?:AUTH[-_]?TOKEN|PRIVATE[-_]?KEY|ACCESS[-_]?KEY|API[-_]?KEY|PASSWORD|SECRET|TOKEN)";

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

pub(crate) fn redact_secrets(text: &str) -> String {
    let redacted = replace_url_userinfo(text);
    let redacted = replace_authorization_headers(&redacted);
    let redacted = replace_bearer_basic_tokens(&redacted);
    let redacted = replace_secret_option_values(&redacted);
    let redacted = replace_secret_key_values(&redacted);
    replace_provider_tokens(&redacted)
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
    transcript_secret_option_regex()
        .replace_all(&redact_secrets(text), |captures: &Captures<'_>| {
            format!("{}{}", &captures[1], REDACTED)
        })
        .into_owned()
}

fn replace_url_userinfo(text: &str) -> String {
    url_userinfo_regex()
        .replace_all(text, |captures: &Captures<'_>| {
            format!("{}{}@", &captures[1], REDACTED)
        })
        .into_owned()
}

fn replace_authorization_headers(text: &str) -> String {
    authorization_header_regex()
        .replace_all(text, |captures: &Captures<'_>| {
            format!(
                "{}{}",
                &captures[1],
                redact_authorization_value(&captures[2])
            )
        })
        .into_owned()
}

fn replace_bearer_basic_tokens(text: &str) -> String {
    bearer_basic_regex()
        .replace_all(text, |captures: &Captures<'_>| {
            format!("{}{}{}", &captures[1], &captures[2], REDACTED)
        })
        .into_owned()
}

fn replace_secret_option_values(text: &str) -> String {
    secret_option_value_regex()
        .replace_all(text, |captures: &Captures<'_>| {
            format!(
                "{}{}{}{}",
                &captures[1], &captures[2], &captures[3], REDACTED
            )
        })
        .into_owned()
}

fn replace_secret_key_values(text: &str) -> String {
    let redacted = secret_key_quoted_value_regex()
        .replace_all(text, |captures: &Captures<'_>| {
            format!(
                "{}{}{}{}{}",
                &captures[1], &captures[2], &captures[3], REDACTED, &captures[5]
            )
        })
        .into_owned();

    secret_key_unquoted_value_regex()
        .replace_all(&redacted, |captures: &Captures<'_>| {
            format!("{}{}{}", &captures[1], &captures[2], REDACTED)
        })
        .into_owned()
}

fn replace_provider_tokens(text: &str) -> String {
    provider_token_regex()
        .replace_all(text, REDACTED)
        .into_owned()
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
    REGEX.get_or_init(|| Regex::new(r"(?i)\b(https?://)([^/?#\s@]+@)").expect("valid regex"))
}

fn authorization_header_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"(?i)\b(Authorization\s*[:=]\s*)([^\r\n]*)").expect("valid regex")
    })
}

fn bearer_basic_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"(?i)\b(Bearer|Basic)(\s+)([A-Za-z0-9._~+/=-]{8,})").expect("valid regex")
    })
}

fn secret_option_value_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(&format!(
            r#"(?i)(^|[\s,;])(-{{1,2}}[A-Za-z0-9_.-]*{})([:=])([^"'\s,;]+)"#,
            SENSITIVE_KEY_PATTERN
        ))
        .expect("valid regex")
    })
}

fn command_secret_option_prefix_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(&format!(
            r#"(?i)(?:^|[^A-Za-z0-9_.-])-{{1,2}}[A-Za-z0-9_.-]*{}["']?(?:[:=]|\s+)"#,
            SENSITIVE_KEY_PATTERN
        ))
        .expect("valid regex")
    })
}

fn transcript_secret_option_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(&format!(
            r"({})[^\r\n]*",
            command_secret_option_prefix_regex().as_str()
        ))
        .expect("valid regex")
    })
}

fn secret_key_quoted_value_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(&format!(
            r#"(?i)(^|[^A-Za-z0-9_])((?:["']?)(?:[A-Za-z_][A-Za-z0-9_.-]*)?{}(?:["']?)\s*[:=]\s*)(["'])([^"'\r\n]*)(["'])"#,
            SENSITIVE_KEY_PATTERN
        ))
        .expect("valid regex")
    })
}

fn secret_key_unquoted_value_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(&format!(
            r#"(?i)(^|[^A-Za-z0-9_])((?:["']?)(?:[A-Za-z_][A-Za-z0-9_.-]*)?{}(?:["']?)\s*[:=]\s*)([^"'\s,;]+)"#,
            SENSITIVE_KEY_PATTERN
        ))
        .expect("valid regex")
    })
}

fn provider_token_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:github_pat_[A-Za-z0-9_]{20,}|(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9_]{20,}|lin_api_[A-Za-z0-9]{12,})\b",
        )
        .expect("valid regex")
    })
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
}
