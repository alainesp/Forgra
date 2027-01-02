use std::cmp::Reverse;

use std::fs;
use std::path::Path;

use camino::Utf8Path;

use super::report::current_unix_ms;
use super::types::CrashSummary;
use super::{crashes_dir, resolve_storage_base};
use crate::artifacts::current_utf8_dir;

const RECENT_CRASH_LIMIT: usize = 5;
const RECENT_CRASH_DAYS: i128 = 7;

pub(crate) fn recent_crashes_for_current_dir() -> Vec<CrashSummary> {
    current_utf8_dir()
        .ok()
        .map(|cwd| {
            let (base, _repo) = resolve_storage_base(&cwd);
            recent_crashes(&base)
        })
        .unwrap_or_default()
}

fn recent_crashes(base_dir: &Utf8Path) -> Vec<CrashSummary> {
    let mut summaries = scan_crash_summaries(base_dir);
    summaries.sort_by_key(|summary| Reverse(summary.unix_ms));
    summaries.truncate(RECENT_CRASH_LIMIT);
    summaries
}

pub(crate) fn tui_recent_crash_warning(base_dir: &Utf8Path) -> Option<String> {
    let cutoff = current_unix_ms().saturating_sub(RECENT_CRASH_DAYS * 24 * 60 * 60 * 1000);
    let crashes: Vec<_> = recent_crashes(base_dir)
        .into_iter()
        .filter(|summary| summary.unix_ms >= cutoff)
        .collect();
    if crashes.is_empty() {
        return None;
    }
    let newest = &crashes[0];
    Some(format!(
        "Recent Forgra crash reports: {} in the last 7 days; newest {}.",
        crashes.len(),
        newest.timestamp_utc
    ))
}

fn scan_crash_summaries(base_dir: &Utf8Path) -> Vec<CrashSummary> {
    let Ok(entries) = fs::read_dir(crashes_dir(base_dir)) else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some("md") {
                return None;
            }
            let text = fs::read_to_string(&path).ok()?;
            parse_crash_summary(&path, &text)
        })
        .collect()
}

fn parse_crash_summary(path: &Path, text: &str) -> Option<CrashSummary> {
    let fields = parse_report_fields(text);
    let unix_ms = fields.unix_ms?.parse().ok()?;
    let pid = fields.pid.and_then(|pid| pid.parse().ok()).unwrap_or(0);
    Some(CrashSummary {
        path: path.to_string_lossy().into_owned(),
        timestamp_utc: fields.timestamp_utc.unwrap_or_else(|| "-".to_owned()),
        unix_ms,
        pid,
        kind: fields.kind.unwrap_or_else(|| "unknown".to_owned()),
        summary: fields.summary.unwrap_or_else(|| "-".to_owned()),
    })
}

#[derive(Default)]
struct CrashSummaryFields {
    timestamp_utc: Option<String>,
    unix_ms: Option<String>,
    pid: Option<String>,
    kind: Option<String>,
    summary: Option<String>,
}

fn parse_report_fields(text: &str) -> CrashSummaryFields {
    let mut lines = text.lines();
    let mut metadata_table_found = false;
    for line in lines.by_ref() {
        if line.starts_with("##") {
            break;
        }
        if matches!(parse_markdown_table_row(line), Some(("Field", "Value"))) {
            metadata_table_found = true;
            break;
        }
    }
    if !metadata_table_found {
        return CrashSummaryFields::default();
    }

    let mut fields = CrashSummaryFields::default();
    for line in lines {
        let Some((field, value)) = parse_markdown_table_row(line) else {
            break;
        };
        let target = match field {
            "Timestamp UTC" => &mut fields.timestamp_utc,
            "Unix Millis" => &mut fields.unix_ms,
            "PID" => &mut fields.pid,
            "Kind" => &mut fields.kind,
            "Summary" => &mut fields.summary,
            _ => continue,
        };
        *target = Some(unescape_markdown_table_value(value));
    }
    fields
}

fn parse_markdown_table_row(line: &str) -> Option<(&str, &str)> {
    let stripped = line.strip_prefix('|')?.strip_suffix('|')?;
    let first_separator = find_unescaped_markdown_pipe(stripped)?;
    let first = stripped[..first_separator].trim();
    let remainder = &stripped[first_separator + 1..];
    let second_end = find_unescaped_markdown_pipe(remainder).unwrap_or(remainder.len());
    Some((first, remainder[..second_end].trim()))
}

fn find_unescaped_markdown_pipe(text: &str) -> Option<usize> {
    text.char_indices().find_map(|(index, ch)| {
        (ch == '|' && !is_escaped_markdown_pipe(text, index)).then_some(index)
    })
}

fn is_escaped_markdown_pipe(text: &str, pipe_index: usize) -> bool {
    text[..pipe_index]
        .chars()
        .rev()
        .take_while(|ch| *ch == '\\')
        .count()
        % 2
        == 1
}

fn unescape_markdown_table_value(value: &str) -> String {
    let value = value.replace("<br>", "\n");
    let mut unescaped = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.peek().copied() {
                Some('\\') => {
                    chars.next();
                    unescaped.push('\\');
                }
                Some('|') => {
                    chars.next();
                    unescaped.push('|');
                }
                _ => unescaped.push(ch),
            }
        } else {
            unescaped.push(ch);
        }
    }
    unescaped
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crash::report::{escape_markdown_table_value, render_crash_report};
    use crate::crash::types::{CrashInput, CrashKind, PreviousTuiOwner, test_state};
    use camino::Utf8PathBuf;
    use time::OffsetDateTime;

    #[test]
    fn canonical_crash_report_round_trips_summary_fields() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().join("repo")).unwrap();
        fs::create_dir_all(root.join("subdir")).unwrap();
        let state = test_state(&root);
        let summary = "panic | value with \\| original marker\nnext line C:\\tmp";
        let report = render_crash_report(
            &state,
            &CrashInput {
                kind: CrashKind::Panic,
                summary: summary.to_owned(),
                source_location: None,
                backtrace: "synthetic".to_owned(),
            },
            OffsetDateTime::UNIX_EPOCH,
            123,
            7,
            &[],
            None,
        );

        let parsed = parse_crash_summary(Path::new("123-7.md"), &report).unwrap();

        assert_eq!(parsed.unix_ms, 123);
        assert_eq!(parsed.pid, 7);
        assert_eq!(parsed.kind, "panic");
        assert_eq!(parsed.summary, summary);
    }

    #[test]
    fn crash_summary_parser_accepts_reordered_fields_and_later_duplicates() {
        let report = concat!(
            "# Forgra Crash Report\n\n",
            "| Field | Value |\n",
            "| --- | --- |\n",
            "| Summary | first |\n",
            "| Unknown | ignored |\n",
            "| Kind | panic |\n",
            "| Timestamp UTC | now |\n",
            "| PID | 7 |\n",
            "| Unix Millis | 123 |\n",
            "| Kind | tui_error |\n",
            "| Summary | second | other ignored cell |\n",
        );

        let parsed = parse_crash_summary(Path::new("123-7.md"), report).unwrap();

        assert_eq!(parsed.timestamp_utc, "now");
        assert_eq!(parsed.unix_ms, 123);
        assert_eq!(parsed.pid, 7);
        assert_eq!(parsed.kind, "tui_error");
        assert_eq!(parsed.summary, "second");
    }

    #[test]
    fn crash_summary_parser_defaults_missing_optional_fields_and_invalid_pid() {
        let missing = concat!(
            "# Forgra Crash Report\n\n",
            "| Field | Value |\n",
            "| --- | --- |\n",
            "| Unix Millis | 123 |\n",
        );
        let invalid_pid = concat!(
            "# Forgra Crash Report\n\n",
            "| Field | Value |\n",
            "| --- | --- |\n",
            "| Unix Millis | 456 |\n",
            "| PID | invalid |\n",
        );

        let missing = parse_crash_summary(Path::new("123.md"), missing).unwrap();
        let invalid_pid = parse_crash_summary(Path::new("456.md"), invalid_pid).unwrap();

        assert_eq!(missing.timestamp_utc, "-");
        assert_eq!(missing.pid, 0);
        assert_eq!(missing.kind, "unknown");
        assert_eq!(missing.summary, "-");
        assert_eq!(invalid_pid.pid, 0);
    }

    #[test]
    fn crash_summary_parser_rejects_missing_or_invalid_unix_millis() {
        let missing = concat!(
            "# Forgra Crash Report\n\n",
            "| Field | Value |\n",
            "| --- | --- |\n",
            "| PID | 7 |\n",
        );
        let invalid = concat!(
            "# Forgra Crash Report\n\n",
            "| Field | Value |\n",
            "| --- | --- |\n",
            "| Unix Millis | invalid |\n",
        );

        assert!(parse_crash_summary(Path::new("missing.md"), missing).is_none());
        assert!(parse_crash_summary(Path::new("invalid.md"), invalid).is_none());
    }

    #[test]
    fn later_table_shaped_sections_cannot_override_metadata() {
        let report = concat!(
            "# Forgra Crash Report\n\n",
            "| Field | Value |\n",
            "| --- | --- |\n",
            "| Kind | panic |\n",
            "| Timestamp UTC | canonical |\n",
            "| Unix Millis | 123 |\n",
            "| PID | 7 |\n",
            "| Summary | canonical summary |\n",
            "\n",
            "## Backtrace\n\n",
            "| Unix Millis | 999 |\n",
            "| Summary | backtrace replacement |\n",
            "\n",
            "## Log Tail\n\n",
            "| Kind | tui_error |\n",
            "| Timestamp UTC | log replacement |\n",
        );
        let later_table_only = concat!(
            "# Forgra Crash Report\n\n",
            "## Backtrace\n\n",
            "| Field | Value |\n",
            "| --- | --- |\n",
            "| Unix Millis | 999 |\n",
        );

        let parsed = parse_crash_summary(Path::new("123-7.md"), report).unwrap();

        assert_eq!(parsed.timestamp_utc, "canonical");
        assert_eq!(parsed.unix_ms, 123);
        assert_eq!(parsed.kind, "panic");
        assert_eq!(parsed.summary, "canonical summary");
        assert!(parse_crash_summary(Path::new("999.md"), later_table_only).is_none());
    }

    #[test]
    fn crash_summary_parser_handles_escaped_table_pipes() {
        let summary = "panic | value with \\| original marker";
        let report = format!(
            "# Forgra Crash Report\n\n| Field | Value |\n| --- | --- |\n| Kind | panic |\n| Timestamp UTC | now |\n| Unix Millis | 123 |\n| PID | 7 |\n| Summary | {} |\n",
            escape_markdown_table_value(summary)
        );

        let parsed = parse_crash_summary(Path::new("123-7.md"), &report).unwrap();

        assert_eq!(parsed.summary, summary);
    }

    #[test]
    fn crash_summary_parser_handles_tui_owner_lost_kind() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().join("repo")).unwrap();
        fs::create_dir_all(root.join("subdir")).unwrap();
        let state = test_state(&root);
        let previous = PreviousTuiOwner {
            pid: Some(1234),
            executable: Some("forgra.exe".to_owned()),
            cwd: Some(root.join("work").to_string()),
            started_at: Some("1970-01-01 0:00:00.0 +00:00:00".to_owned()),
        };
        let report = render_crash_report(
            &state,
            &CrashInput {
                kind: CrashKind::TuiOwnerLost,
                summary: previous.tui_owner_lost_summary(),
                source_location: None,
                backtrace: "synthetic".to_owned(),
            },
            OffsetDateTime::UNIX_EPOCH,
            55,
            99,
            &[],
            None,
        );

        let parsed = parse_crash_summary(Path::new("55-99.md"), &report).unwrap();

        assert_eq!(parsed.kind, "tui_owner_lost");
        assert!(parsed.summary.contains("previous_pid=1234"));
        assert!(parsed.summary.contains("previous_executable=forgra.exe"));
    }

    #[test]
    fn recent_crash_scanning_reads_five_newest_summaries() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let crashes = crashes_dir(&root);
        fs::create_dir_all(&crashes).unwrap();
        for index in 0..6 {
            let path = crashes.join(format!("{}-12.md", 1000 + index));
            fs::write(
                path,
                format!(
                    "# Forgra Crash Report\n\n| Field | Value |\n| --- | --- |\n| Kind | panic |\n| Timestamp UTC | t{index} |\n| Unix Millis | {} |\n| PID | 12 |\n| Summary | s{index} |\n",
                    1000 + index
                ),
            )
            .unwrap();
        }

        let summaries = recent_crashes(&root);

        assert_eq!(summaries.len(), 5);
        assert_eq!(summaries[0].unix_ms, 1005);
        assert_eq!(summaries[4].unix_ms, 1001);
    }

    #[test]
    fn tui_recent_crash_warning_counts_only_reports_from_last_seven_days() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let crashes = crashes_dir(&root);
        fs::create_dir_all(&crashes).unwrap();
        let now = current_unix_ms();
        let older_than_seven_days = now - (RECENT_CRASH_DAYS * 24 * 60 * 60 * 1000) - 1;

        for (timestamp, unix_ms) in [("current", now), ("old", older_than_seven_days)] {
            let path = crashes.join(format!("{unix_ms}-12.md"));
            fs::write(
                path,
                format!(
                    "# Forgra Crash Report\n\n| Field | Value |\n| --- | --- |\n| Kind | panic |\n| Timestamp UTC | {timestamp} |\n| Unix Millis | {unix_ms} |\n| PID | 12 |\n| Summary | summary |\n"
                ),
            )
            .unwrap();
        }

        let warning = tui_recent_crash_warning(&root);

        assert_eq!(
            warning.as_deref(),
            Some("Recent Forgra crash reports: 1 in the last 7 days; newest current.")
        );
    }
}
