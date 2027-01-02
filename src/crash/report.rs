use std::env;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process;
use std::thread;

use anyhow::Result;
use camino::Utf8Path;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::redaction::RedactionContext;
use super::types::{CrashContext, CrashInput, CrashState, LogTail};
use super::{MAX_CRASH_CONTEXTS, crashes_dir, logs_dir};
use crate::artifacts::write_atomic_text;
use crate::log_redaction::redact_command_args;

const LOG_TAIL_LIMIT_BYTES: usize = 64 * 1024;
const MAX_ARG_CHARS: usize = 512;
const MAX_ARGV_CHARS: usize = 8 * 1024;

pub(crate) fn write_crash_report(
    state: &CrashState,
    input: CrashInput,
    contexts: &[CrashContext],
) -> Result<PathBuf> {
    let now = OffsetDateTime::now_utc();
    let unix_ms = unix_ms(now);
    let path = crash_report_path(&crashes_dir(&state.base_dir), unix_ms, process::id())?;
    let log_tail = newest_log_tail(state);
    let report = render_crash_report(
        state,
        &input,
        now,
        unix_ms,
        process::id(),
        contexts,
        log_tail,
    );
    write_atomic_text(&path, &report)?;
    Ok(path)
}

pub(crate) fn render_crash_report(
    state: &CrashState,
    input: &CrashInput,
    now: OffsetDateTime,
    unix_ms: i128,
    pid: u32,
    contexts: &[CrashContext],
    log_tail: Option<LogTail>,
) -> String {
    let thread = thread::current();
    let thread_name = thread.name().unwrap_or("unnamed").to_owned();
    let thread_id = format!("{:?}", thread.id());
    let argv = render_argv(&state.argv, &state.redactor);
    let summary = state.redactor.redact_text(&input.summary);
    let location = input
        .source_location
        .as_deref()
        .map(|location| state.redactor.redact_text(location))
        .unwrap_or_else(|| "-".to_owned());
    let cwd = state.redactor.redact_path(&state.cwd);
    let base = state.redactor.redact_path(&state.base_dir);

    let mut out = String::new();
    out.push_str("# Forgra Crash Report\n\n");
    out.push_str("| Field | Value |\n| --- | --- |\n");
    push_field(&mut out, "Report Version", "1");
    push_field(&mut out, "Kind", input.kind.as_str());
    push_field(&mut out, "Timestamp UTC", &format_timestamp(now));
    push_field(&mut out, "Unix Millis", &unix_ms.to_string());
    push_field(&mut out, "PID", &pid.to_string());
    push_field(&mut out, "Forgra Version", env!("CARGO_PKG_VERSION"));
    push_field(&mut out, "OS", env::consts::OS);
    push_field(&mut out, "Arch", env::consts::ARCH);
    push_field(&mut out, "CWD", &cwd);
    push_field(&mut out, "Base", &base);
    push_field(&mut out, "Thread Name", &thread_name);
    push_field(&mut out, "Thread ID", &thread_id);
    push_field(&mut out, "Source Location", &location);
    push_field(&mut out, "Summary", &summary);

    out.push_str("\n## Argv\n\n```text\n");
    out.push_str(&argv);
    if !argv.ends_with('\n') {
        out.push('\n');
    }
    out.push_str("```\n\n");

    out.push_str("## Active Contexts\n\n");
    if contexts.is_empty() {
        out.push_str("- none\n\n");
    } else {
        for context in contexts.iter().take(MAX_CRASH_CONTEXTS) {
            let id = context.id.as_deref().unwrap_or("-");
            let line = format!(
                "- kind={} id={} status={} title={}",
                context.kind, id, context.status, context.title
            );
            let _ = writeln!(out, "{}", state.redactor.redact_text(&line));
        }
        out.push('\n');
    }

    out.push_str("## Backtrace\n\n```text\n");
    let backtrace = state.redactor.redact_text(&input.backtrace);
    out.push_str(&backtrace);
    if !backtrace.ends_with('\n') {
        out.push('\n');
    }
    out.push_str("```\n\n");

    out.push_str("## Log Tail\n\n");
    match log_tail {
        Some(tail) => {
            let path = state.redactor.redact_text(&tail.path);
            let text = state.redactor.redact_text(&tail.text);
            let _ = writeln!(out, "Source: `{}`\n", path.replace('`', "\\`"));
            out.push_str("```text\n");
            out.push_str(&text);
            if !text.ends_with('\n') {
                out.push('\n');
            }
            out.push_str("```\n");
        }
        None => out.push_str("No log file was available.\n"),
    }
    out
}

fn push_field(out: &mut String, key: &str, value: &str) {
    let _ = writeln!(out, "| {key} | {} |", escape_markdown_table_value(value));
}

pub(crate) fn escape_markdown_table_value(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace('\r', "")
        .replace('\n', "<br>")
}

pub(crate) fn crash_report_path(dir: &Utf8Path, unix_ms: i128, pid: u32) -> Result<PathBuf> {
    fs::create_dir_all(dir)?;
    for seq in 0.. {
        let name = if seq == 0 {
            format!("{unix_ms}-{pid}.md")
        } else {
            format!("{unix_ms}-{pid}-{seq}.md")
        };
        let path = dir.join(name);
        if !path.exists() {
            return Ok(path.into_std_path_buf());
        }
    }
    unreachable!("unbounded sequence eventually finds a path")
}

fn newest_log_tail(state: &CrashState) -> Option<LogTail> {
    let path = newest_file(&logs_dir(&state.base_dir))?;
    let text = read_file_tail(&path, LOG_TAIL_LIMIT_BYTES).ok()?;
    Some(LogTail {
        path: path.to_string_lossy().into_owned(),
        text,
    })
}

fn newest_file(dir: &Utf8Path) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let metadata = entry.metadata().ok()?;
            metadata.is_file().then(|| {
                (
                    metadata.modified().ok(),
                    metadata.len(),
                    entry.path().to_path_buf(),
                )
            })
        })
        .max_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)))
        .map(|(_, _, path)| path)
}

fn read_file_tail(path: &Path, limit: usize) -> io::Result<String> {
    let bytes = fs::read(path)?;
    let start = bytes.len().saturating_sub(limit);
    Ok(String::from_utf8_lossy(&bytes[start..]).into_owned())
}

fn render_argv(argv: &[String], redactor: &RedactionContext) -> String {
    let mut rendered = String::new();
    let redacted = redact_command_args(argv);
    for (index, arg) in redacted.iter().enumerate() {
        if rendered.len() >= MAX_ARGV_CHARS {
            rendered.push_str("[argv truncated]\n");
            break;
        }
        let arg = redactor.redact_text(&truncate_chars(arg, MAX_ARG_CHARS));
        let _ = writeln!(rendered, "{index}: {arg}");
    }
    if rendered.len() > MAX_ARGV_CHARS {
        truncate_at_char_boundary(&mut rendered, MAX_ARGV_CHARS);
        rendered.push_str("\n[argv truncated]\n");
    }
    rendered
}

fn truncate_at_char_boundary(value: &mut String, max_bytes: usize) {
    if value.len() <= max_bytes {
        return;
    }
    let mut end = max_bytes.min(value.len());
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value.truncate(end);
}

fn truncate_chars(value: &str, max: usize) -> String {
    let mut chars = value.chars();
    let truncated = chars.by_ref().take(max).collect::<String>();
    if chars.next().is_some() {
        format!("{truncated}...[truncated]")
    } else {
        truncated
    }
}

pub(crate) fn current_unix_ms() -> i128 {
    unix_ms(OffsetDateTime::now_utc())
}

pub(crate) fn unix_ms(time: OffsetDateTime) -> i128 {
    time.unix_timestamp_nanos() / 1_000_000
}

fn format_timestamp(time: OffsetDateTime) -> String {
    time.format(&Rfc3339)
        .unwrap_or_else(|_| time.unix_timestamp().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crash::types::{CrashInput, CrashKind, CrashState, test_state};
    use camino::Utf8PathBuf;
    fn tempdir() -> std::io::Result<crate::test_support::TestTempDir> {
        crate::test_support::TestTempDir::new()
    }

    #[test]
    fn report_rendering_includes_stable_redacted_fields() {
        let temp = tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().join("repo")).unwrap();
        fs::create_dir_all(root.join("subdir")).unwrap();
        let state = test_state(&root);
        let thread = thread::current();
        let thread_name = thread.name().unwrap_or("unnamed");
        let thread_id = format!("{:?}", thread.id());
        let path_separator = std::path::MAIN_SEPARATOR;
        let table_path_separator = escape_markdown_table_value(&path_separator.to_string());
        let report = render_crash_report(
            &state,
            &CrashInput {
                kind: CrashKind::Panic,
                summary: "token=abc123456789".to_owned(),
                source_location: Some(root.join("src/main.rs:9:1").to_string()),
                backtrace: "backtrace".to_owned(),
            },
            OffsetDateTime::UNIX_EPOCH,
            0,
            42,
            &[CrashContext {
                kind: "task".to_owned(),
                id: Some("abc".to_owned()),
                title: "Run task".to_owned(),
                status: "running".to_owned(),
            }],
            Some(LogTail {
                path: root.join(".forgra/logs/forgra.log.1970-01-01").to_string(),
                text: "Authorization: Bearer abcdefghijk".to_owned(),
            }),
        );

        let expected = format!(
            concat!(
                "# Forgra Crash Report\n\n",
                "| Field | Value |\n",
                "| --- | --- |\n",
                "| Report Version | 1 |\n",
                "| Kind | panic |\n",
                "| Timestamp UTC | 1970-01-01T00:00:00Z |\n",
                "| Unix Millis | 0 |\n",
                "| PID | 42 |\n",
                "| Forgra Version | {} |\n",
                "| OS | {} |\n",
                "| Arch | {} |\n",
                "| CWD | subdir |\n",
                "| Base | . |\n",
                "| Thread Name | {} |\n",
                "| Thread ID | {} |\n",
                "| Source Location | .{}src/main.rs:9:1 |\n",
                "| Summary | token=[REDACTED] |\n",
                "\n",
                "## Argv\n\n",
                "```text\n",
                "0: forgra\n",
                "1: --api-key\n",
                "2: [REDACTED]\n",
                "3: .{}file.txt\n",
                "```\n\n",
                "## Active Contexts\n\n",
                "- kind=task id=abc status=running title=Run task\n",
                "\n",
                "## Backtrace\n\n",
                "```text\n",
                "backtrace\n",
                "```\n\n",
                "## Log Tail\n\n",
                "Source: `.{}.forgra/logs/forgra.log.1970-01-01`\n",
                "\n",
                "```text\n",
                "Authorization: Bearer [REDACTED]\n",
                "```\n",
            ),
            env!("CARGO_PKG_VERSION"),
            env::consts::OS,
            env::consts::ARCH,
            thread_name,
            thread_id,
            table_path_separator,
            path_separator,
            path_separator,
        );
        assert_eq!(report, expected);
    }

    #[test]
    fn argv_redaction_and_truncation_bounds_output() {
        let temp = tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let redactor = RedactionContext {
            base_dir: root,
            home_dir: None,
        };
        let argv = vec![
            "forgra".to_owned(),
            "--token".to_owned(),
            "abcdefghijk".to_owned(),
            "x".repeat(MAX_ARG_CHARS + 32),
        ];

        let rendered = render_argv(&argv, &redactor);

        assert!(rendered.contains("2: [REDACTED]"));
        assert!(rendered.contains("[truncated]"));
        assert!(rendered.len() <= MAX_ARGV_CHARS + "[argv truncated]\n".len() + 1);
    }

    #[test]
    fn argv_truncation_handles_non_ascii_boundaries() {
        let temp = tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let redactor = RedactionContext {
            base_dir: root,
            home_dir: None,
        };
        let argv = (0..12)
            .map(|_| "é".repeat(MAX_ARG_CHARS + 32))
            .collect::<Vec<_>>();

        let rendered = render_argv(&argv, &redactor);

        assert!(rendered.contains("[argv truncated]"));
    }

    #[test]
    fn filename_collision_uses_sequence_suffix() {
        let temp = tempdir().unwrap();
        let dir = Utf8PathBuf::from_path_buf(temp.path().join("crashes")).unwrap();
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("7-99.md"), "first").unwrap();
        fs::write(dir.join("7-99-1.md"), "second").unwrap();

        let path = crash_report_path(&dir, 7, 99).unwrap();

        assert!(path.ends_with("7-99-2.md"));
    }

    #[test]
    fn log_tail_is_bounded_to_64_kib() {
        let temp = tempdir().unwrap();
        let path = temp.path().join("forgra.log");
        fs::write(&path, vec![b'a'; LOG_TAIL_LIMIT_BYTES + 128]).unwrap();

        let tail = read_file_tail(&path, LOG_TAIL_LIMIT_BYTES).unwrap();

        assert_eq!(tail.len(), LOG_TAIL_LIMIT_BYTES);
    }

    #[test]
    fn crash_state_capture_builds_runtime_state_once() {
        let temp = tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().join("repo")).unwrap();
        let cwd = root.join("work");

        let state = CrashState::capture(root.clone(), cwd.clone());

        assert_eq!(state.base_dir, root);
        assert_eq!(state.cwd, cwd);
        assert!(!state.argv.is_empty());
    }
}
