use super::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanRevision {
    pub index: usize,
    pub plan_step: String,
    pub approval_step: String,
    pub feedback: String,
    pub plan: String,
    pub rejected_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewRework {
    pub index: usize,
    pub review_step: String,
    pub implement_step: String,
    pub feedback: String,
    #[serde(default)]
    pub automatic: bool,
    pub review: Value,
    pub requested_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckRework {
    pub index: usize,
    pub check_step: String,
    pub implement_step: String,
    pub feedback: String,
    pub automatic: bool,
    pub checks: Value,
    pub requested_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FailureRetry {
    pub index: usize,
    pub step: String,
    pub feedback: String,
    pub error: String,
    #[serde(default)]
    pub automatic: bool,
    pub requested_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepRetryFeedback {
    pub index: usize,
    pub step: String,
    pub feedback: String,
    pub artifact: Value,
    pub requested_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepUserAnswer {
    pub index: usize,
    pub step: String,
    pub question: String,
    pub answer: Value,
    #[serde(default)]
    pub kind: StepUserAnswerKind,
    pub answered_at: OffsetDateTime,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
impl_numbered_json_record!(CheckRework => "check-rework");
impl_numbered_json_record!(FailureRetry => "retry");
impl_numbered_json_record!(StepRetryFeedback => "retry-feedback");
impl_numbered_json_record!(StepUserAnswer => "answer");
