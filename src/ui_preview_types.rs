//! Structured-output contract shared by the `tui.ui_preview` prompt, the
//! background preview runner, the durable preview store, and the TUI tab.
use anyhow::{Result, ensure};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum UiCaptureKind {
    Screenshot,
    Mockup,
}

impl UiCaptureKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Screenshot => "Screenshot",
            Self::Mockup => "Mockup",
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            Self::Screenshot => "screenshot",
            Self::Mockup => "mockup",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UiChangeSource {
    /// Repository-relative POSIX path (e.g. "src/tui/shell/render.rs").
    pub path: String,
    /// 1-based start line number in the post-change file (or pre-change if deleted).
    pub start_line: u32,
    /// Optional 1-based inclusive end line number (>= start_line).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UiChangeImage {
    /// Filename or path relative to `output_dir` (e.g. "change-1-before.png").
    pub path: String,
    /// Whether this image is a real captured screenshot or a generated mockup.
    pub capture_kind: UiCaptureKind,
    /// Optional brief note (e.g. viewport size, state shown, or why a mockup was used).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UiChangeItem {
    pub title: String,
    pub description: String,
    pub sources: Vec<UiChangeSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_image: Option<UiChangeImage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_image: Option<UiChangeImage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UiChangesPreviewResult {
    pub summary: String,
    pub changes: Vec<UiChangeItem>,
}

pub(crate) fn valid_relative_path(path: &str) -> bool {
    let path = path.trim();
    !path.is_empty()
        && !path.starts_with('/')
        && !path.starts_with('\\')
        && !path.contains('\\')
        && !path.contains('\0')
        && !path.chars().any(|c| c.is_control())
        && !path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        && path.as_bytes().get(1).is_none_or(|b| *b != b':')
}

pub fn validate_ui_changes_preview_result(result: &UiChangesPreviewResult) -> Result<()> {
    ensure!(
        !result.summary.trim().is_empty(),
        "UI preview summary must be non-empty"
    );
    for (index, item) in result.changes.iter().enumerate() {
        let label = format!("UI change {}", index + 1);
        ensure!(
            !item.title.trim().is_empty(),
            "{label} title must be non-empty"
        );
        ensure!(
            !item.description.trim().is_empty(),
            "{label} description must be non-empty"
        );
        for source in &item.sources {
            ensure!(
                valid_relative_path(&source.path),
                "{label} has an invalid source path {:?}",
                source.path
            );
            ensure!(
                source.start_line >= 1,
                "{label} source start_line must be >= 1"
            );
            if let Some(end) = source.end_line {
                ensure!(
                    end >= source.start_line,
                    "{label} source end_line must be >= start_line"
                );
            }
        }
        for image in [&item.before_image, &item.after_image]
            .into_iter()
            .flatten()
        {
            ensure!(
                valid_relative_path(&image.path),
                "{label} has an invalid image path {:?}",
                image.path
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid() -> UiChangesPreviewResult {
        UiChangesPreviewResult {
            summary: "One UI change.".into(),
            changes: vec![UiChangeItem {
                title: "New button".into(),
                description: "Adds a button.".into(),
                sources: vec![UiChangeSource {
                    path: "src/ui.rs".into(),
                    start_line: 10,
                    end_line: Some(12),
                }],
                before_image: None,
                after_image: Some(UiChangeImage {
                    path: "01-after.png".into(),
                    capture_kind: UiCaptureKind::Mockup,
                    note: None,
                }),
            }],
        }
    }

    #[test]
    fn valid_result_passes_and_empty_changes_is_allowed() {
        validate_ui_changes_preview_result(&valid()).unwrap();
        validate_ui_changes_preview_result(&UiChangesPreviewResult {
            summary: "No UI impact.".into(),
            changes: vec![],
        })
        .unwrap();
    }

    #[test]
    fn invalid_results_are_rejected() {
        let mut empty_summary = valid();
        empty_summary.summary = "  ".into();
        assert!(validate_ui_changes_preview_result(&empty_summary).is_err());

        let mut bad_range = valid();
        bad_range.changes[0].sources[0].end_line = Some(1);
        assert!(validate_ui_changes_preview_result(&bad_range).is_err());

        let mut traversal = valid();
        traversal.changes[0].sources[0].path = "../secret.rs".into();
        assert!(validate_ui_changes_preview_result(&traversal).is_err());

        let mut escaping_image = valid();
        escaping_image.changes[0].after_image.as_mut().unwrap().path = "/tmp/x.png".into();
        assert!(validate_ui_changes_preview_result(&escaping_image).is_err());

        let mut zero_line = valid();
        zero_line.changes[0].sources[0].start_line = 0;
        assert!(validate_ui_changes_preview_result(&zero_line).is_err());
    }

    #[test]
    fn schema_round_trips_capture_kinds() {
        let value = serde_json::to_value(UiCaptureKind::Screenshot).unwrap();
        assert_eq!(value, serde_json::json!("screenshot"));
        let schema = serde_json::to_value(schemars::schema_for!(UiChangesPreviewResult)).unwrap();
        assert!(schema.to_string().contains("before_image"));
    }
}
