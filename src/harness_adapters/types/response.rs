use anyhow::{Result, bail};
use serde_json::Value;

use super::HarnessUserQuestion;
use crate::artifacts::{HarnessInvocationActual, RequestUsageRecord, StepUsageMetrics};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HarnessOutput {
    Json(Value),
    Markdown(String),
}

impl HarnessOutput {
    pub fn as_json(&self) -> Result<&Value> {
        match self {
            Self::Json(value) => Ok(value),
            Self::Markdown(_) => bail!("markdown output cannot be read as JSON"),
        }
    }

    pub fn json(&self) -> Option<&Value> {
        match self {
            Self::Json(value) => Some(value),
            Self::Markdown(_) => None,
        }
    }

    pub fn markdown(&self) -> Option<&str> {
        match self {
            Self::Json(_) => None,
            Self::Markdown(markdown) => Some(markdown),
        }
    }
}

/// The first unanswered question and the rest of the same batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessQuestionBatch {
    pub first: HarnessUserQuestion,
    pub remaining: std::collections::VecDeque<HarnessUserQuestion>,
}

impl From<HarnessUserQuestion> for HarnessQuestionBatch {
    fn from(first: HarnessUserQuestion) -> Self {
        Self {
            first,
            remaining: Default::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct HarnessResponse {
    pub stdout: String,
    pub stderr: String,
    pub final_prompt: Option<String>,
    pub output: Option<HarnessOutput>,
    pub user_question: Option<HarnessQuestionBatch>,
    pub actual_invocation: Option<HarnessInvocationActual>,
    pub usage: StepUsageMetrics,
    pub request_usage: Vec<RequestUsageRecord>,
}
