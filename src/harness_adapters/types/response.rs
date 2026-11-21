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

#[derive(Debug, Clone)]
pub struct HarnessResponse {
    pub stdout: String,
    pub stderr: String,
    pub final_prompt: Option<String>,
    pub output: Option<HarnessOutput>,
    pub user_question: Option<HarnessUserQuestion>,
    pub actual_invocation: Option<HarnessInvocationActual>,
    pub usage: StepUsageMetrics,
    pub request_usage: Vec<RequestUsageRecord>,
}
