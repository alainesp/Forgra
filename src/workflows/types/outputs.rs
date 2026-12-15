use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

macro_rules! string_enum {
    ($name:ident { $($variant:ident => $wire:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($variant),+ }

        impl $name {
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $wire),+ }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(self.as_str())
            }
        }

        impl std::str::FromStr for $name {
            type Err = String;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                match value.trim().to_ascii_lowercase().as_str() {
                    $($wire => Ok(Self::$variant),)+
                    _ => Err(format!("unsupported {} value '{value}'", stringify!($name))),
                }
            }
        }
    };
}

string_enum!(FindingSeverity {
    Critical => "critical",
    High => "high",
    Medium => "medium",
    Low => "low",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FindingLocation {
    #[schemars(length(min = 1))]
    pub path: String,
    pub line_start: u32,
    pub line_end: u32,
}

impl std::fmt::Display for FindingLocation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.line_start == self.line_end {
            write!(formatter, "{}:{}", self.path, self.line_start)
        } else {
            write!(
                formatter,
                "{}:{}-{}",
                self.path, self.line_start, self.line_end
            )
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ImplementationResult {
    #[schemars(length(min = 1))]
    pub summary: String,
    #[schemars(length(min = 1))]
    pub validation_summary: String,
    pub changed_files: Vec<String>,
    pub file_line_stats: Option<Vec<ImplementationFileLineStats>>,
    pub patch_artifact: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ImplementationFileLineStats {
    pub path: String,
    pub deleted: u32,
    pub added: u32,
    pub modified: u32,
}

string_enum!(ReviewCategory {
    Correctness => "correctness",
    Security => "security",
    DataLoss => "data_loss",
    Contract => "contract",
    MaterialRegression => "material_regression",
    Performance => "performance",
    Testing => "testing",
    Usability => "usability",
    Accessibility => "accessibility",
    Maintainability => "maintainability",
    Style => "style",
    Documentation => "documentation",
    OptionalImprovement => "optional_improvement",
});

impl ReviewCategory {
    pub const fn can_block(self) -> bool {
        matches!(
            self,
            Self::Correctness
                | Self::Security
                | Self::DataLoss
                | Self::Contract
                | Self::MaterialRegression
                | Self::Performance
                | Self::Testing
                | Self::Usability
                | Self::Accessibility
                | Self::Maintainability
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ReviewFinding {
    pub category: ReviewCategory,
    pub severity: FindingSeverity,
    pub blocking: bool,
    pub location: Option<FindingLocation>,
    #[schemars(length(min = 1))]
    pub issue: String,
    #[schemars(length(min = 1))]
    pub evidence: String,
    #[schemars(length(min = 1))]
    pub recommendation: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReviewVerdict {
    Pass,
    Block,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "ReviewResult")]
pub struct LegacyReviewResult {
    pub verdict: ReviewVerdict,
    #[schemars(length(max = 20))]
    pub findings: Vec<ReviewFinding>,
    #[schemars(length(min = 1))]
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "ReviewResultV2")]
pub struct ReviewResult {
    #[schemars(length(max = 20))]
    pub blockers: Vec<String>,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum ReviewImpact {
    High,
    Medium,
    Low,
}

impl ReviewImpact {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::High => "HIGH",
            Self::Medium => "MEDIUM",
            Self::Low => "LOW",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReviewBlocker {
    pub impact: ReviewImpact,
    #[schemars(length(min = 1))]
    pub issue: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReviewResultV3 {
    #[schemars(length(max = 20))]
    pub blockers: Vec<ReviewBlocker>,
}

pub(crate) struct ReviewRow<'a> {
    pub index: usize,
    pub impact: Option<ReviewImpact>,
    pub issue: &'a str,
}

impl ReviewRow<'_> {
    pub(crate) fn feedback(&self) -> String {
        match self.impact {
            Some(impact) => format!("[{}] {}", impact.label(), self.issue.trim()),
            None => self.issue.trim().to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ReviewArtifact {
    Rated(ReviewResultV3),
    Current(ReviewResult),
    Legacy(LegacyReviewResult),
}

impl ReviewArtifact {
    /// Display and rework share the same stable order and original artifact indices.
    pub(crate) fn checklist(&self) -> Option<Vec<ReviewRow<'_>>> {
        match self {
            Self::Rated(review) => {
                let mut rows: Vec<_> = review
                    .blockers
                    .iter()
                    .enumerate()
                    .map(|(index, blocker)| ReviewRow {
                        index,
                        impact: Some(blocker.impact),
                        issue: &blocker.issue,
                    })
                    .collect();
                rows.sort_by_key(|row| row.impact);
                Some(rows)
            }
            Self::Current(review) => Some(
                review
                    .blockers
                    .iter()
                    .enumerate()
                    .map(|(index, issue)| ReviewRow {
                        index,
                        impact: None,
                        issue,
                    })
                    .collect(),
            ),
            Self::Legacy(_) => None,
        }
    }

    pub(crate) fn is_blocking(&self) -> bool {
        match self {
            Self::Rated(review) => !review.blockers.is_empty(),
            Self::Current(review) => !review.blockers.is_empty(),
            Self::Legacy(review) => review.verdict == ReviewVerdict::Block,
        }
    }

    pub(crate) fn blocker_texts(&self) -> Vec<&str> {
        match self {
            Self::Rated(review) => review
                .blockers
                .iter()
                .map(|blocker| blocker.issue.as_str())
                .collect(),
            Self::Current(review) => review.blockers.iter().map(String::as_str).collect(),
            Self::Legacy(review) => review
                .findings
                .iter()
                .filter(|finding| finding.blocking)
                .map(|finding| finding.issue.trim())
                .filter(|issue| !issue.is_empty())
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TestCommandResult {
    pub command: Vec<String>,
    pub status_code: Option<i32>,
    pub success: bool,
    #[serde(default)]
    pub stdout: String,
    #[serde(default)]
    pub stderr: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RunTestsResult {
    pub passed: bool,
    pub summary: String,
    pub commands: Vec<TestCommandResult>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitConflictResolutionCheckpoint {
    pub summary: String,
    pub originally_conflicted_paths: Vec<String>,
    pub status_porcelain: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CollectPatchResult {
    pub changed_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch_artifact: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct GateResult {
    pub passed: bool,
    pub summary: String,
}

string_enum!(ConflictBlockerKind {
    IntentAmbiguity => "intent_ambiguity",
    Technical => "technical",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ConflictBlocker {
    pub kind: ConflictBlockerKind,
    #[schemars(length(min = 1))]
    pub summary: String,
    pub question: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ConflictResolutionResult {
    pub resolved: bool,
    #[schemars(length(min = 1))]
    pub summary: String,
    pub remaining_paths: Vec<String>,
    pub blocker: Option<ConflictBlocker>,
}

pub fn validate_conflict_resolution_contract(
    result: &ConflictResolutionResult,
    original_conflicts: &[String],
) -> Result<(), String> {
    if result.summary.trim().is_empty() {
        return Err("conflict result summary must be non-empty".to_owned());
    }
    let originals = original_conflicts
        .iter()
        .map(|path| path.replace('\\', "/"))
        .collect::<std::collections::BTreeSet<_>>();
    let mut remaining = std::collections::BTreeSet::new();
    for path in &result.remaining_paths {
        let path = path.replace('\\', "/");
        if path.trim().is_empty() || !originals.contains(&path) {
            return Err(format!(
                "conflict result remaining path '{path}' was not in the original conflict set"
            ));
        }
        if !remaining.insert(path.clone()) {
            return Err(format!("conflict result repeated remaining path '{path}'"));
        }
    }
    if result.resolved {
        if !result.remaining_paths.is_empty() || result.blocker.is_some() {
            return Err(
                "resolved conflict result requires no remaining paths and no blocker".to_owned(),
            );
        }
        return Ok(());
    }
    if result.remaining_paths.is_empty() || result.blocker.is_none() {
        return Err(
            "unresolved conflict result requires remaining paths and a typed blocker".to_owned(),
        );
    }
    let blocker = result.blocker.as_ref().expect("checked above");
    if blocker.summary.trim().is_empty() {
        return Err("conflict blocker summary must be non-empty".to_owned());
    }
    match blocker.kind {
        ConflictBlockerKind::IntentAmbiguity => {
            if blocker
                .question
                .as_deref()
                .is_none_or(|question| question.trim().is_empty())
            {
                return Err("intent_ambiguity blocker requires a non-empty question".to_owned());
            }
        }
        ConflictBlockerKind::Technical => {
            if blocker.question.is_some() {
                return Err("technical conflict blocker must not contain a question".to_owned());
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ForEachItemsResult {
    pub items: Vec<String>,
}

string_enum!(ResearchStatus {
    Succeeded => "succeeded",
    Declined => "declined",
    Unavailable => "unavailable",
});

string_enum!(ResearchEvidenceKind {
    External => "external",
    LocalInference => "local_inference",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FeatureEvidence {
    pub kind: ResearchEvidenceKind,
    #[schemars(length(min = 1))]
    pub summary: String,
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FeatureSuggestionsResult {
    pub research_status: ResearchStatus,
    #[schemars(length(min = 1))]
    pub research_summary: String,
    #[schemars(length(min = 1, max = 10))]
    pub features: Vec<FeatureSuggestion>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FeatureSuggestion {
    #[schemars(length(min = 1))]
    pub title: String,
    #[schemars(length(min = 1))]
    pub rationale: String,
    #[schemars(range(min = 1, max = 100))]
    pub score: u32,
    #[schemars(length(min = 1, max = 3))]
    pub evidence: Vec<FeatureEvidence>,
}

pub fn feature_suggestion_title_key(title: &str) -> String {
    title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AuditCodebaseModulesResult {
    #[schemars(length(min = 1))]
    pub modules: Vec<AuditCodebaseModule>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AuditCodebaseModule {
    #[schemars(length(min = 1))]
    pub name: String,
    #[schemars(length(min = 1))]
    pub description: String,
    #[schemars(length(min = 1))]
    pub paths: Vec<String>,
    #[schemars(length(min = 1))]
    pub rationale: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AuditCodebasePromptResult {
    #[schemars(length(min = 1))]
    pub improved_prompt: String,
    #[schemars(length(min = 1))]
    pub rationale: String,
}

string_enum!(AuditConfidence {
    High => "high",
    Medium => "medium",
    Low => "low",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AuditCodebaseSummaryResult {
    #[schemars(length(min = 1))]
    pub summary: String,
    #[schemars(length(max = 50))]
    pub findings: Vec<AuditCodebaseFinding>,
    #[schemars(length(max = 50))]
    pub gaps: Vec<AuditCodebaseGap>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AuditCodebaseFinding {
    #[schemars(length(min = 1))]
    pub title: String,
    #[schemars(length(min = 1))]
    pub severity: FindingSeverity,
    pub confidence: AuditConfidence,
    #[schemars(length(min = 1))]
    pub module: String,
    #[schemars(length(min = 1))]
    pub category: String,
    #[schemars(length(min = 1))]
    pub evidence: String,
    pub location: FindingLocation,
    #[schemars(length(min = 1))]
    pub impact: String,
    #[schemars(length(min = 1))]
    pub recommendation: String,
    #[schemars(length(min = 1))]
    pub fix_prompt: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AuditCodebaseGap {
    #[schemars(length(min = 1))]
    pub title: String,
    pub confidence: AuditConfidence,
    #[schemars(length(min = 1))]
    pub module: String,
    #[schemars(length(min = 1))]
    pub category: String,
    #[schemars(length(min = 1))]
    pub observed_signal: String,
    #[schemars(length(min = 1))]
    pub missing_evidence: String,
    #[schemars(length(min = 1))]
    pub potential_impact: String,
    #[schemars(length(min = 1))]
    pub investigation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CommitMessage {
    #[schemars(length(min = 1, max = 72))]
    pub subject: String,
    pub body: Option<String>,
}

pub fn validate_commit_message_contract(message: &CommitMessage) -> Result<(), String> {
    let subject = message.subject.as_str();
    if subject.trim() != subject {
        return Err("commit-message subject must be trimmed".to_owned());
    }
    let length = subject.chars().count();
    if !(1..=72).contains(&length) {
        return Err("commit-message subject must contain 1 to 72 Unicode characters".to_owned());
    }
    if subject.contains(['\r', '\n']) {
        return Err("commit-message subject must be a single line".to_owned());
    }
    if subject.ends_with('.') {
        return Err("commit-message subject must not end with a period".to_owned());
    }
    if let Some(body) = &message.body
        && (body.trim() != body || body.is_empty())
    {
        return Err("commit-message body must be null or trimmed and non-empty".to_owned());
    }
    Ok(())
}

pub type CommitIntent = CommitMessage;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FinalWorkflowResult {
    pub changed_files: Vec<String>,
    pub patch_artifact: String,
    pub commit_message: CommitMessage,
    pub summary: String,
    #[serde(alias = "check_summary")]
    pub test_summary: String,
}

#[cfg(test)]
mod tests {
    use schemars::JsonSchema;
    use serde_json::{Value, json};

    use crate::artifacts::validate_json;

    use super::*;

    fn output_schema<T: JsonSchema>() -> Value {
        serde_json::to_value(schemars::schema_for!(T)).expect("schema")
    }

    fn assert_schema_title(schema: &Value, expected: &str) {
        assert_eq!(schema["title"].as_str(), Some(expected));
    }

    fn assert_schema_valid(value: &Value, schema: &Value) {
        validate_json(value, schema).expect("schema should accept value");
    }

    fn assert_schema_invalid(value: &Value, schema: &Value) {
        assert!(validate_json(value, schema).is_err());
    }

    #[test]
    fn workflow_output_schema_titles_are_stable() {
        for (expected, schema) in [
            (
                "ImplementationResult",
                output_schema::<ImplementationResult>(),
            ),
            ("ReviewResult", output_schema::<LegacyReviewResult>()),
            ("ReviewResultV2", output_schema::<ReviewResult>()),
            ("ReviewResultV3", output_schema::<ReviewResultV3>()),
            ("RunTestsResult", output_schema::<RunTestsResult>()),
            (
                "GitConflictResolutionCheckpoint",
                output_schema::<GitConflictResolutionCheckpoint>(),
            ),
            ("CollectPatchResult", output_schema::<CollectPatchResult>()),
            ("GateResult", output_schema::<GateResult>()),
            (
                "ConflictResolutionResult",
                output_schema::<ConflictResolutionResult>(),
            ),
            ("ForEachItemsResult", output_schema::<ForEachItemsResult>()),
            (
                "FeatureSuggestionsResult",
                output_schema::<FeatureSuggestionsResult>(),
            ),
            (
                "AuditCodebaseModulesResult",
                output_schema::<AuditCodebaseModulesResult>(),
            ),
            (
                "AuditCodebasePromptResult",
                output_schema::<AuditCodebasePromptResult>(),
            ),
            (
                "AuditCodebaseSummaryResult",
                output_schema::<AuditCodebaseSummaryResult>(),
            ),
            (
                "FinalWorkflowResult",
                output_schema::<FinalWorkflowResult>(),
            ),
        ] {
            assert_schema_title(&schema, expected);
        }

        let commit_message_schema = output_schema::<CommitMessage>();
        let commit_intent_schema = output_schema::<CommitIntent>();
        assert_schema_title(&commit_message_schema, "CommitMessage");
        assert_schema_title(&commit_intent_schema, "CommitMessage");
        assert_eq!(commit_intent_schema, commit_message_schema);
    }

    #[test]
    fn commit_message_contract_enforces_shared_v2_subject_and_body_rules() {
        let valid = CommitMessage {
            subject: "Apply queue fix".to_owned(),
            body: Some("Explain the behavioral change".to_owned()),
        };
        assert!(validate_commit_message_contract(&valid).is_ok());

        for subject in ["", " padded", "two\nlines", "Trailing period."] {
            let invalid = CommitMessage {
                subject: subject.to_owned(),
                body: None,
            };
            assert!(validate_commit_message_contract(&invalid).is_err());
        }
        let too_long = CommitMessage {
            subject: "é".repeat(73),
            body: None,
        };
        assert!(validate_commit_message_contract(&too_long).is_err());
        let empty_body = CommitMessage {
            subject: "Apply queue fix".to_owned(),
            body: Some(String::new()),
        };
        assert!(validate_commit_message_contract(&empty_body).is_err());
    }

    #[test]
    fn conflict_contract_enforces_success_and_typed_failure_invariants() {
        let original = vec!["src/lib.rs".to_owned()];
        let success = ConflictResolutionResult {
            resolved: true,
            summary: "Resolved the replay conflict".to_owned(),
            remaining_paths: Vec::new(),
            blocker: None,
        };
        validate_conflict_resolution_contract(&success, &original).unwrap();

        let ambiguity = ConflictResolutionResult {
            resolved: false,
            summary: "User intent is ambiguous".to_owned(),
            remaining_paths: original.clone(),
            blocker: Some(ConflictBlocker {
                kind: ConflictBlockerKind::IntentAmbiguity,
                summary: "Both variants are plausible".to_owned(),
                question: Some("Which behavior should be retained?".to_owned()),
            }),
        };
        validate_conflict_resolution_contract(&ambiguity, &original).unwrap();

        let mut invalid = ambiguity;
        invalid.remaining_paths = vec!["other.rs".to_owned()];
        assert!(validate_conflict_resolution_contract(&invalid, &original).is_err());
    }

    #[test]
    fn feature_suggestions_schema_enforces_v2_feature_count_and_score_range() {
        let schema = output_schema::<FeatureSuggestionsResult>();
        let valid = feature_suggestions_value(10);

        assert_schema_valid(&valid, &schema);
        assert_schema_valid(&feature_suggestions_value(1), &schema);
        assert_schema_invalid(&feature_suggestions_value(0), &schema);
        assert_schema_invalid(&feature_suggestions_value(11), &schema);

        let mut invalid_score = valid;
        invalid_score["features"][0]["score"] = json!(101);
        assert_schema_invalid(&invalid_score, &schema);
    }

    #[test]
    fn audit_module_schema_rejects_empty_collections() {
        let audit_schema = output_schema::<AuditCodebaseModulesResult>();
        assert_schema_invalid(&json!({ "modules": [] }), &audit_schema);
    }

    #[test]
    fn audit_codebase_summary_schema_requires_findings_and_nonempty_strings() {
        let schema = output_schema::<AuditCodebaseSummaryResult>();

        assert_schema_valid(
            &json!({
                "summary": "No findings.",
                "findings": [],
                "gaps": []
            }),
            &schema,
        );
        assert_schema_invalid(&json!({ "summary": "No findings." }), &schema);
        assert_schema_invalid(
            &json!({
                "summary": "",
                "findings": [],
                "gaps": []
            }),
            &schema,
        );

        let mut invalid_finding = audit_codebase_finding_value();
        invalid_finding["fix_prompt"] = json!("");
        assert_schema_invalid(
            &json!({
                "summary": "One finding.",
                "findings": [invalid_finding],
                "gaps": []
            }),
            &schema,
        );
    }

    fn feature_suggestions_value(count: usize) -> serde_json::Value {
        json!({
            "research_status": "succeeded",
            "research_summary": "Current research completed.",
            "features": (0..count)
                .map(|index| {
                    json!({
                        "title": format!("Feature {index}"),
                        "rationale": format!("Reason {index}."),
                        "score": 100_u32.saturating_sub(index as u32),
                        "evidence": [{
                            "kind": "external",
                            "summary": format!("Signal {index}."),
                            "url": format!("https://example.com/{index}")
                        }]
                    })
                })
                .collect::<Vec<_>>()
        })
    }

    fn audit_codebase_finding_value() -> serde_json::Value {
        json!({
            "title": "Fix queue apply race",
            "severity": "high",
            "confidence": "medium",
            "module": "Queue",
            "category": "reliability",
            "evidence": "Audit task reported a race.",
            "location": {
                "path": "src/queue.rs",
                "line_start": 10,
                "line_end": 12
            },
            "impact": "Tasks can apply out of order.",
            "recommendation": "Serialize queue apply state updates.",
            "fix_prompt": "Fix the queue apply race and run cargo test."
        })
    }
}
