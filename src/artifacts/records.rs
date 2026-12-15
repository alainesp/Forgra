use super::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GitConflictResolutionContinuation {
    pub accepted_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanRevision {
    pub index: usize,
    pub plan_step: String,
    pub approval_step: String,
    pub feedback: String,
    pub plan: String,
    pub rejected_at: OffsetDateTime,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReworkDestination {
    #[default]
    Implement,
    ReviewSession,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewRework {
    pub destination: ReworkDestination,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_execution: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub index: usize,
    pub review_step: String,
    pub implement_step: String,
    pub feedback: String,
    pub automatic: bool,
    pub review: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_indices: Option<Vec<usize>>,
    pub requested_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestRework {
    pub index: usize,
    pub tests_step: String,
    pub implement_step: String,
    pub feedback: String,
    pub automatic: bool,
    pub tests: Value,
    pub requested_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FailureRetry {
    pub index: usize,
    pub step: String,
    pub feedback: String,
    pub error: String,
    pub automatic: bool,
    pub requested_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepRetryFeedback {
    pub index: usize,
    pub step: String,
    pub feedback: String,
    pub artifact: Value,
    pub requested_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepUserAnswer {
    pub index: usize,
    pub step: String,
    pub question: String,
    pub answer: Value,
    pub kind: StepUserAnswerKind,
    pub answered_at: OffsetDateTime,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum StepUserAnswerKind {
    #[default]
    Clarification,
    TerminalControl,
    ResolverClarification,
}

impl StepUserAnswerKind {
    pub fn replays_to_prompt(self) -> bool {
        matches!(self, Self::Clarification)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskHistoryEvent {
    pub timestamp: OffsetDateTime,
    pub kind: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub related_step_id: Option<String>,
}

pub(super) trait NumberedJsonRecord {
    const PREFIX: &'static str;

    fn index(&self) -> usize;
}

macro_rules! impl_numbered_json_record {
    ($record:ty => $prefix:literal) => {
        impl NumberedJsonRecord for $record {
            const PREFIX: &'static str = $prefix;

            fn index(&self) -> usize {
                self.index
            }
        }
    };
}

impl_numbered_json_record!(PlanRevision => "revision");
impl_numbered_json_record!(ReviewRework => "rework");
impl_numbered_json_record!(TestRework => "test-rework");
impl_numbered_json_record!(FailureRetry => "retry");
impl_numbered_json_record!(StepRetryFeedback => "retry-feedback");
impl_numbered_json_record!(StepUserAnswer => "answer");

pub(super) fn numbered_json_name(name: &str) -> Option<(&str, &str)> {
    let (prefix, digits) = name.strip_suffix(".json")?.rsplit_once('-')?;
    (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then_some((prefix, digits))
}

pub(super) fn write_numbered_json(
    dir: &Utf8Path,
    prefix: &str,
    index: usize,
    value: &impl Serialize,
) -> Result<Utf8PathBuf> {
    let path = dir.join(format!("{prefix}-{index:04}.json"));
    if !write_json_noclobber(&path, value)? {
        bail!("numbered history already exists at {path}");
    }
    Ok(path)
}

pub(super) fn next_index(highest: usize) -> Result<usize> {
    highest
        .checked_add(1)
        .context("numbered history index exhausted")
}

// Only inspect quarantined names when allocating. Never parse their contents.
pub(super) fn scan_numbered_files(
    dir: &Utf8Path,
    prefix: &str,
    allocating: bool,
    mut visit: impl FnMut(usize, &std::path::Path) -> Result<()>,
) -> Result<usize> {
    let mut highest = 0;
    for quarantined in [false, true] {
        if quarantined && !allocating {
            break;
        }
        let directory = if quarantined {
            dir.join(".corrupt")
        } else {
            dir.to_owned()
        };
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(error).with_context(|| format!("reading history {directory}"));
            }
        };
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let original = if quarantined && name.ends_with(".corrupt") {
                name.split_once(".json.")
                    .map_or(name, |(stem, _)| &name[..stem.len() + 5])
            } else {
                name
            };
            let Some((kind, digits)) = numbered_json_name(original) else {
                continue;
            };
            if !quarantined && kind == "check-rework" {
                return Err(UnsupportedRecord(format!(
                    "obsolete history file {}",
                    entry.path().display()
                ))
                .into());
            }
            if kind != prefix {
                continue;
            }
            let index = digits
                .parse()
                .with_context(|| format!("history index out of range in {name}"))?;
            highest = highest.max(index);
            if !quarantined {
                if !entry.file_type()?.is_file() {
                    bail!("expected a history file at {}", entry.path().display());
                }
                visit(index, &entry.path())?;
            }
        }
    }
    Ok(highest)
}

pub(super) fn next_file_index(dir: &Utf8Path, prefix: &str) -> Result<usize> {
    next_index(scan_numbered_files(dir, prefix, true, |_, _| Ok(()))?)
}
