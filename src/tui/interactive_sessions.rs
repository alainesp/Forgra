use crate::path_containment::ContainmentRoots;

use super::*;

const INTERACTIVE_SESSIONS_DIR: &str = "sessions";
const INTERACTIVE_SESSION_METADATA_FILE: &str = "session.json";
const INTERACTIVE_SESSION_TERMINAL_RESULT_FILE: &str = "terminal-result.json";
const INTERACTIVE_SESSION_TERMINAL_RESULT_FORMAT_VERSION: u32 = 1;

/// In-memory live-usage registration key for an interactive ACP turn.
pub(super) fn interactive_turn_live_key(
    session_id: Uuid,
    turn_index: u32,
) -> crate::acp::live_usage::InvocationKey {
    crate::acp::live_usage::InvocationKey {
        task: session_id,
        step: "interactive-chat".to_owned(),
        execution: turn_index,
        invocation: 1,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[serde(deny_unknown_fields)]
pub(super) enum InteractiveSessionStatus {
    Running,
    Completed,
    Failed,
    Killed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[serde(deny_unknown_fields)]
pub(super) enum InteractiveSessionTurnStatus {
    Pending,
    Running,
    Completed,
    Failed,
    Killed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SteeringSubmission {
    pub id: Uuid,
    pub status: crate::acp::Delivery,
    pub launch: InteractiveLaunchOptions,
    pub original: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_turn: Option<u32>,
    pub queued_before: usize,
    pub position: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct InteractiveSessionTurnRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) reply: Option<ReplyMarker>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) approval: Option<crate::harness_adapters::approval::Resolution>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) explanation_usage: Vec<crate::artifacts::ExplanationUsage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steering: Vec<SteeringSubmission>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) acp_launch: Option<InteractiveLaunchOptions>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) implement_from_plan: bool,
    pub(super) index: u32,
    pub(super) status: InteractiveSessionTurnStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) turn_generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) requested_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) requested_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) effective_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) requested_service_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) effective_service_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) started_at: Option<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) completed_at: Option<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "StepUsageMetrics::is_empty")]
    pub(super) usage: StepUsageMetrics,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) request_usage: Vec<RequestUsageRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum ReplyMarker {
    Empty {},
    Message {
        boundary: u64,
        source: ReplySource,
        bytes: usize,
        digest: [u8; 32],
        proposal: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum ReplySource {
    Assistant { key: String, revision: usize },
    Plan { turn: String, revision: usize },
    Agent {},
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct InteractiveSessionRecord {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) suppress_reply: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) opencode_approval: Option<ApprovalPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) agent_selection: Option<AgentSelection>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) empty_review: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) composer_settings: Option<(InteractivePreset, HarnessOptions)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) ask: Option<AskSession>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) acp: Option<bool>,
    // Explain can use Claude even when the parent chat uses another provider.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) claude_explanations: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) linked_session: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) pending_handoff: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) favorite: bool,
    pub(super) id: Uuid,
    pub(super) harness: InteractiveHarness,
    pub(super) title: String,
    pub(super) cwd: Utf8PathBuf,
    pub(super) status: InteractiveSessionStatus,
    pub(super) created_at: OffsetDateTime,
    pub(super) updated_at: OffsetDateTime,
    pub(super) started_at: OffsetDateTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) completed_at: Option<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) transcript_path: Option<Utf8PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) log_paths: Vec<Utf8PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) attachments: Vec<HarnessImageAttachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) live_tab_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) turns: Vec<InteractiveSessionTurnRecord>,
    pub(super) prompt_snapshot: Box<PromptSnapshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct InteractiveSessionTerminalResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) reply: Option<ReplyMarker>,
    pub(super) format_version: u32,
    pub(super) session_id: Uuid,
    pub(super) turn_index: u32,
    pub(super) turn_generation: u64,
    pub(super) requested_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) requested_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) effective_effort: Option<String>,
    pub(super) completed_at: OffsetDateTime,
    pub(super) usage: StepUsageMetrics,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) request_usage: Vec<RequestUsageRecord>,
}

pub(super) struct InteractiveSessionUpdate<R> {
    pub(super) result: R,
    pub(super) persistence: Result<()>,
}

impl InteractiveSessionStatus {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Running => "RUNNING",
            Self::Completed => "COMPLETED",
            Self::Failed => "FAILED",
            Self::Killed => "KILLED",
        }
    }

    pub(super) fn is_running(self) -> bool {
        matches!(self, Self::Running)
    }

    pub(super) fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Killed)
    }
}

impl InteractiveSessionTurnStatus {
    fn from_terminal_session_status(status: InteractiveSessionStatus) -> Self {
        match status {
            InteractiveSessionStatus::Running => Self::Running,
            InteractiveSessionStatus::Completed => Self::Completed,
            InteractiveSessionStatus::Failed => Self::Failed,
            InteractiveSessionStatus::Killed => Self::Killed,
        }
    }

    pub(super) fn is_pending(self) -> bool {
        matches!(self, Self::Pending)
    }

    pub(super) fn is_running(self) -> bool {
        matches!(self, Self::Running)
    }

    pub(super) fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Killed)
    }
}

impl InteractiveSessionTurnRecord {
    pub(super) fn elapsed_ms(&self, now: OffsetDateTime) -> u64 {
        self.started_at.map_or(0, |start| {
            let end = self.completed_at.unwrap_or(now);
            (end - start).whole_milliseconds().max(0) as u64
        })
    }

    fn pending(
        index: u32,
        requested_model: Option<String>,
        requested_service_tier: Option<String>,
    ) -> Self {
        Self {
            reply: None,
            approval: None,
            steering: Vec::new(),
            acp_launch: None,
            implement_from_plan: false,
            index,
            status: InteractiveSessionTurnStatus::Pending,
            turn_generation: None,
            requested_model,
            requested_service_tier,
            requested_effort: None,
            effective_effort: None,
            effective_service_tier: None,
            started_at: None,
            completed_at: None,
            usage: StepUsageMetrics::default(),
            explanation_usage: Vec::new(),
            request_usage: Vec::new(),
        }
    }

    #[cfg(test)]
    fn running(
        index: u32,
        requested_model: Option<String>,
        requested_service_tier: Option<String>,
        now: OffsetDateTime,
    ) -> Self {
        let mut turn = Self::pending(index, requested_model, requested_service_tier);
        turn.mark_running(None, now);
        turn
    }

    fn mark_running(&mut self, turn_generation: Option<u64>, now: OffsetDateTime) {
        self.status = InteractiveSessionTurnStatus::Running;
        self.turn_generation = turn_generation.or(self.turn_generation);
        if self.started_at.is_none() {
            self.started_at = Some(now);
        }
        self.completed_at = None;
    }

    pub fn interrupt_steering(&mut self) {
        use crate::acp::Delivery::*;
        for s in &mut self.steering {
            s.status = match s.status {
                Pending | Queued => NotSent,
                Dispatched => Unconfirmed,
                other => other,
            };
        }
    }

    fn mark_terminal(&mut self, status: InteractiveSessionTurnStatus, now: OffsetDateTime) {
        debug_assert!(status.is_terminal());
        self.status = status;
        if self.started_at.is_none() {
            self.started_at = Some(now);
        }
        self.completed_at = Some(now);
    }
}

impl InteractiveSessionTerminalResult {
    pub(super) fn successful(
        session_id: Uuid,
        turn_index: u32,
        turn_generation: u64,
        requested_model: Option<String>,
        completed_at: OffsetDateTime,
        usage: StepUsageMetrics,
        request_usage: Vec<RequestUsageRecord>,
    ) -> Self {
        Self {
            reply: None,
            format_version: INTERACTIVE_SESSION_TERMINAL_RESULT_FORMAT_VERSION,
            session_id,
            turn_index,
            turn_generation,
            requested_effort: None,
            effective_effort: None,
            requested_model: normalized_optional_value(requested_model.as_deref()),
            completed_at,
            usage,
            request_usage,
        }
    }
}

impl InteractiveSessionRecord {
    pub(super) fn plan_launch<'a>(
        &'a self,
        turn: &'a InteractiveSessionTurnRecord,
    ) -> Option<&'a InteractiveLaunchOptions> {
        match &self.ask {
            Some(ask) => ask.launches.get(&turn.index),
            None => turn.acp_launch.as_ref(),
        }
    }

    pub(super) fn opencode_warning_emitted(&self) -> bool {
        self.harness == InteractiveHarness::OpenCode
            && self.turns.iter().any(|turn| {
                let Some(approval) = &turn.approval else {
                    return false;
                };
                approval.sandbox != CodexSandboxMode::ReadOnly
                    && self.ask.is_none()
                    && self
                        .plan_launch(turn)
                        .is_none_or(|launch| !launch.restricted_read_only())
            })
    }

    pub(super) fn capture_plan(
        &self,
        base: &Utf8Path,
        generation: u64,
        proposal: &str,
    ) -> Result<(WorkflowInput, crate::task_runner::InteractivePlan)> {
        use crate::artifacts::{
            TranscriptEvent, decode_transcript_events, encode_transcript_event,
        };
        use crate::log_redaction::redact_transcript_text as redact;
        use anyhow::ensure;
        use serde_json::json;

        let count = self
            .turns
            .iter()
            .rev()
            .take_while(|t| {
                t.status == InteractiveSessionTurnStatus::Completed
                    && self
                        .plan_launch(t)
                        .is_some_and(|l| l.preset == InteractivePreset::Plan && !l.compact)
            })
            .count();
        let turns = &self.turns[self.turns.len() - count..];
        ensure!(
            turns.last().and_then(|t| t.turn_generation) == Some(generation),
            "Missing completed Plan turn"
        );
        let workspace = ContainmentRoots::from_existing_dirs([(base, "workspace")])?;
        let ask = self.ask.as_ref().map(|a| a.key);
        let mut background = None;
        let mut background_images = Vec::new();
        let mut events = if let Some(key) = ask {
            key.checkout(base, &self.cwd)?;
            let (store, metadata) = key.validated_task(base)?;
            let answer = redact(&key.answer(&store)?);
            background = Some(format!(
                "Original Ask question\n{}\n\nOriginal Ask answer\n{answer}",
                redact(ask_chat::question(&metadata))
            ));
            if metadata.is_user_ask() && answer.contains("![") {
                background_images =
                    image_history::ImageStore::execution(&store, "ask", key.sequence)?
                        .answer_events(answer)?;
            }
            let mut events = Vec::new();
            for turn in turns {
                let part = key.plan_events(base, turn.index)?;
                ensure!(
                    part.iter()
                        .filter(|e| native_prompt_text(e).is_some())
                        .count()
                        == 1,
                    "Missing or ambiguous Ask prompt"
                );
                events.extend(part);
            }
            events
        } else {
            let path = interactive_session_cleanup_artifact_roots(base)?.resolve_existing_file(
                base,
                self.transcript_path
                    .as_deref()
                    .context("Missing transcript path")?,
                "planning transcript",
            )?;
            let path = workspace.resolve_existing_file(base, &path, "planning transcript")?;
            decode_transcript_events(&std::fs::read_to_string(path)?)?
                .context("Missing transcript")?
        };
        let markers = events
            .iter()
            .enumerate()
            .filter(|(_, e)| native_prompt_text(e).is_some())
            .collect::<Vec<_>>();
        ensure!(markers.len() >= count, "Missing prompt markers");
        let selected = &markers[markers.len() - count..];
        let first = self.plan_launch(&turns[0]).unwrap();
        // Image-only launches store the generated request in prompt. Text-only
        // attachments have neither prompt, so retain their displayed file labels.
        let request = [first.display_prompt.as_deref(), Some(first.prompt.as_str())]
            .into_iter()
            .flatten()
            .find(|text| !text.trim().is_empty())
            .unwrap_or_else(|| selected[0].1.body());
        let input = WorkflowInput {
            target: self.cwd.clone(),
            user_prompt: match &background {
                Some(text) => format!("{}\n\nBackground\n{text}", redact(request)),
                None => redact(request),
            },
            input: None,
            image_attachments: vec![],
        };
        let mut attachments = Vec::new();
        let mut history = Vec::new();
        for (turn, (_, event)) in turns.iter().zip(selected) {
            let generation = turn.turn_generation.context("Missing turn identity")?;
            let key = format!("codex-turn:{generation}");
            ensure!(
                event.item_id() == Some(&key)
                    && markers
                        .iter()
                        .filter(|(_, e)| e.item_id() == Some(&key))
                        .count()
                        == 1,
                "Ambiguous planning transcript"
            );
            let mut refs = Vec::new();
            for launch in self.plan_launch(turn).into_iter().chain(
                turn.steering
                    .iter()
                    .filter(|s| ask.is_none() || s.status == crate::acp::Delivery::Accepted)
                    .map(|s| &s.launch),
            ) {
                for image in &launch.image_attachments {
                    let name = format!("attachment-{}.png", attachments.len() + 1);
                    refs.push(json!({"file":name,"name":redact(&image.name)}));
                    let path = match ask {
                        Some(key) => key.saved_image(base, image)?,
                        None => checked_chat_attachment(base, image)?,
                    };
                    let path = workspace.resolve_existing_file(base, &path, "planning image")?;
                    attachments.push((name, std::fs::read(path)?));
                }
                for file in &launch.text_files {
                    let name = format!("attachment-{}.txt", attachments.len() + 1);
                    refs.push(json!({"file":name,"name":redact(&file.label())}));
                    attachments.push((name, redact(&file.load(base, ask)?).into_bytes()));
                }
            }
            history.push(
                json!({"index":turn.index,"generation":generation,"model":turn.requested_model,
                "requested_effort":turn.requested_effort,"effective_effort":turn.effective_effort,
                "started_at":turn.started_at,"completed_at":turn.completed_at,"usage":turn.usage,
                "request_usage":turn.request_usage,"attachments":refs}),
            );
        }
        ensure!(
            transcript_has_proposal(&events[selected[count - 1].0 + 1..], self.harness, proposal),
            "Incomplete planning transcript"
        );
        let mut events = events.split_off(selected[0].0);
        if self.harness.is_acp() {
            // Older ACP logs saved answers alone, without any sensitivity information.
            // Check the original pairs before replay can insert steering between them.
            let marker = |event: &TranscriptEvent, expected: &str| matches!(event, TranscriptEvent::ToolOutput { method: Some(m), .. } if m == expected);
            ensure!(
                events
                    .windows(2)
                    .all(|pair| !marker(&pair[1], CODEX_SESSION_ANSWER_METHOD)
                        || marker(&pair[0], ACP_PLAN_QUESTION)),
                "Incomplete planning transcript: missing ACP question"
            );
        }
        self.replay_steering(&mut events);
        let conversation = conversation_events(&events, self.harness);
        // A completed interview exchange can be the entire response for a turn.
        for turn in conversation
            .split(|e| native_prompt_text(e).is_some())
            .skip(1)
        {
            ensure!(
                turn.iter().any(|event| {
                    matches!(event, TranscriptEvent::Agent { body } if !body.trim().is_empty())
                        || matches!(event, TranscriptEvent::ToolCall { method, params, .. }
                            if method == crate::user_questions::EXCHANGE && params["answer"].is_string())
                }),
                "Incomplete planning transcript: missing response"
            );
        }
        let mut transcript = String::new();
        if let Some(text) = background {
            transcript.push_str(&encode_transcript_event(&TranscriptEvent::agent(text))?);
            for image in background_images {
                transcript.push_str(&encode_transcript_event(&image)?);
            }
        }
        for mut event in conversation.into_owned() {
            if let TranscriptEvent::ToolCall { method, params, .. } = &mut event
                && method != crate::user_questions::EXCHANGE
            {
                // Keep the readable tool description without raw provider arguments.
                *params = serde_json::Value::Null;
            }
            transcript.push_str(&encode_transcript_event(&event.redacted())?);
        }
        let mut import = crate::task_runner::InteractivePlan {
            plan: redact(proposal),
            transcript,
            attachments,
            source: json!({"session_id":self.id,"provider":self.harness,"turns":history}),
        };
        if let Some(key) = ask {
            import.source["ask"] = json!(key);
        }
        Ok((input, import))
    }

    #[cfg(test)]
    pub(super) fn new(
        harness: InteractiveHarness,
        title: String,
        cwd: Utf8PathBuf,
        transcript_path: Option<Utf8PathBuf>,
        log_paths: Vec<Utf8PathBuf>,
        attachments: Vec<HarnessImageAttachment>,
        live_tab_id: u64,
    ) -> Self {
        let snapshot = crate::prompt_catalog::PromptCatalog::load_from_owner(&cwd)
            .unwrap()
            .snapshot_for_interactive();
        Self::with_snapshot(
            harness,
            title,
            cwd,
            (transcript_path, log_paths),
            attachments,
            live_tab_id,
            Box::new(snapshot),
        )
    }

    pub(super) fn with_snapshot(
        harness: InteractiveHarness,
        title: String,
        cwd: Utf8PathBuf,
        paths: (Option<Utf8PathBuf>, Vec<Utf8PathBuf>),
        attachments: Vec<HarnessImageAttachment>,
        live_tab_id: u64,
        prompt_snapshot: Box<PromptSnapshot>,
    ) -> Self {
        let (transcript_path, log_paths) = paths;
        let now = OffsetDateTime::now_utc();
        Self {
            ask: None,
            acp: harness.is_acp().then_some(true),
            claude_explanations: false,
            empty_review: false,
            suppress_reply: false,
            agent_selection: None,
            opencode_approval: None,
            composer_settings: None,
            linked_session: None,
            pending_handoff: None,
            favorite: false,
            id: Uuid::new_v4(),
            harness,
            title,
            cwd,
            status: InteractiveSessionStatus::Running,
            created_at: now,
            updated_at: now,
            started_at: now,
            completed_at: None,
            transcript_path,
            log_paths,
            attachments,
            live_tab_id: Some(live_tab_id),
            turns: Vec::new(),
            prompt_snapshot,
        }
    }

    pub(super) fn push_pending_turn(
        &mut self,
        requested_model: Option<String>,
        requested_service_tier: Option<String>,
    ) -> u32 {
        self.push_pending_turn_with_implement_from_plan(
            requested_model,
            requested_service_tier,
            false,
        )
    }

    pub(super) fn push_pending_turn_with_implement_from_plan(
        &mut self,
        requested_model: Option<String>,
        requested_service_tier: Option<String>,
        implement_from_plan: bool,
    ) -> u32 {
        let index = self.next_turn_index();
        let mut turn = InteractiveSessionTurnRecord::pending(
            index,
            normalized_optional_value(requested_model.as_deref()),
            normalized_optional_value(requested_service_tier.as_deref()),
        );
        turn.implement_from_plan = implement_from_plan;
        self.turns.push(turn);
        self.updated_at = OffsetDateTime::now_utc();
        index
    }

    #[cfg(test)]
    pub(super) fn push_running_turn(
        &mut self,
        requested_model: Option<String>,
        requested_service_tier: Option<String>,
    ) -> u32 {
        let now = OffsetDateTime::now_utc();
        let index = self.next_turn_index();
        self.turns.push(InteractiveSessionTurnRecord::running(
            index,
            normalized_optional_value(requested_model.as_deref()),
            normalized_optional_value(requested_service_tier.as_deref()),
            now,
        ));
        self.status = InteractiveSessionStatus::Running;
        self.updated_at = now;
        self.completed_at = None;
        index
    }

    pub(super) fn mark_turn_running(&mut self, turn_index: Option<u32>, turn_generation: u64) {
        let now = OffsetDateTime::now_utc();
        if let Some(turn) = self.turn_for_update(turn_index) {
            turn.mark_running(Some(turn_generation), now);
        }
        self.status = InteractiveSessionStatus::Running;
        self.updated_at = now;
        self.completed_at = None;
    }

    #[cfg(test)]
    pub(super) fn mark_turn_terminal(
        &mut self,
        turn_index: Option<u32>,
        status: InteractiveSessionTurnStatus,
    ) {
        let now = OffsetDateTime::now_utc();
        if let Some(turn) = self.turn_for_update(turn_index) {
            turn.mark_terminal(status, now);
            self.updated_at = now;
        }
    }

    pub(super) fn update_turn_usage(
        &mut self,
        turn_index: Option<u32>,
        usage: StepUsageMetrics,
        request_usage: Vec<RequestUsageRecord>,
    ) -> bool {
        if usage.is_empty() && request_usage.is_empty() {
            return false;
        }
        if let Some(turn) = self.turn_for_update(turn_index) {
            turn.usage = usage;
            turn.request_usage = request_usage;
            self.updated_at = OffsetDateTime::now_utc();
            return true;
        }
        false
    }

    pub(super) fn update_turn_service_tiers(
        &mut self,
        turn_index: Option<u32>,
        requested: Option<String>,
        effective: Option<String>,
    ) {
        if let Some(turn) = self.turn_for_update(turn_index) {
            turn.requested_service_tier = normalized_optional_value(requested.as_deref())
                .or_else(|| turn.requested_service_tier.clone());
            if effective.is_some() {
                turn.effective_service_tier = normalized_optional_value(effective.as_deref());
            }
            self.updated_at = OffsetDateTime::now_utc();
        }
    }

    pub(super) fn mark_running(
        &mut self,
        title: Option<String>,
        attachments: Vec<HarnessImageAttachment>,
    ) {
        let now = OffsetDateTime::now_utc();
        self.status = InteractiveSessionStatus::Running;
        self.updated_at = now;
        self.completed_at = None;
        if let Some(title) = title.filter(|title| !title.trim().is_empty()) {
            self.title = title;
        }
        self.extend_attachments(attachments);
    }

    fn discard_pending(&mut self) {
        use crate::acp::Delivery::*;
        for item in self.turns.iter_mut().flat_map(|t| &mut t.steering) {
            if item.fallback_turn.is_some() {
                item.status = match item.status {
                    Queued => NotSent,
                    Dispatched => Unconfirmed,
                    other => other,
                };
            }
        }
        self.turns.retain(|turn| {
            if turn.status.is_pending() {
                if let Some(ask) = &mut self.ask {
                    ask.launches.remove(&turn.index);
                }
                return false;
            }
            true
        });
    }

    pub(super) fn mark_terminal(&mut self, status: InteractiveSessionStatus) {
        debug_assert!(status.is_terminal());
        let now = OffsetDateTime::now_utc();
        if status != InteractiveSessionStatus::Completed
            && !self.turns.iter().any(|t| t.status.is_running())
        {
            self.suppress_reply = true;
        }
        self.status = status;
        self.updated_at = now;
        self.completed_at = Some(now);
        let turn_status = InteractiveSessionTurnStatus::from_terminal_session_status(status);
        for turn in &mut self.turns {
            if turn.status.is_running() {
                turn.interrupt_steering();
                turn.mark_terminal(turn_status, now);
            }
        }
        self.discard_pending();
    }

    pub(super) fn apply_successful_terminal_result(
        &mut self,
        terminal_result: &InteractiveSessionTerminalResult,
        continuation: Option<(u64, String, Vec<HarnessImageAttachment>)>,
    ) -> bool {
        if self.status != InteractiveSessionStatus::Running
            || terminal_result.format_version != INTERACTIVE_SESSION_TERMINAL_RESULT_FORMAT_VERSION
            || terminal_result.session_id != self.id
        {
            return false;
        }
        let Some(position) = self.turns.iter().position(|turn| {
            turn.index == terminal_result.turn_index
                && turn.turn_generation == Some(terminal_result.turn_generation)
                && turn.status == InteractiveSessionTurnStatus::Running
        }) else {
            return false;
        };
        let compact = self
            .plan_launch(&self.turns[position])
            .is_some_and(|l| l.compact);
        let turn = &mut self.turns[position];
        if continuation.is_none() {
            turn.interrupt_steering();
        }
        turn.status = InteractiveSessionTurnStatus::Completed;
        turn.reply.clone_from(&terminal_result.reply);
        if !compact && matches!(turn.reply, Some(ReplyMarker::Message { .. })) {
            self.suppress_reply = false;
        }
        if turn
            .acp_launch
            .as_ref()
            .is_some_and(|launch| !launch.compact && !launch.provider_command)
        {
            self.pending_handoff = None;
        }
        if let Some(launch) = &mut turn.acp_launch
            && launch.submitted == Some(false)
        {
            launch.submitted = Some(true);
        }
        turn.requested_model = terminal_result
            .requested_model
            .clone()
            .or_else(|| turn.requested_model.clone());
        if let Some(requested) = &terminal_result.requested_effort {
            turn.requested_effort = Some(requested.clone());
        }
        turn.effective_effort
            .clone_from(&terminal_result.effective_effort);
        turn.usage = terminal_result.usage;
        turn.request_usage = terminal_result.request_usage.clone();
        if turn.started_at.is_none() {
            turn.started_at = Some(terminal_result.completed_at);
        }
        turn.completed_at = Some(terminal_result.completed_at);

        self.updated_at = terminal_result.completed_at;
        if let Some((tab_id, title, attachments)) = continuation {
            self.status = InteractiveSessionStatus::Running;
            self.completed_at = None;
            self.live_tab_id = Some(tab_id);
            if !title.trim().is_empty() {
                self.title = title;
            }
            self.extend_attachments(attachments);
            if self.ask.is_some()
                && let Some(next) = self.turns.iter_mut().find(|turn| turn.status.is_pending())
            {
                next.mark_running(
                    Some(terminal_result.turn_generation.saturating_add(1)),
                    terminal_result.completed_at,
                );
            }
        } else {
            self.status = InteractiveSessionStatus::Completed;
            self.completed_at = Some(terminal_result.completed_at);
            self.discard_pending();
        }
        true
    }

    pub(super) fn attach_live_tab(&mut self, tab_id: u64) {
        self.live_tab_id = Some(tab_id);
    }

    pub(super) fn detach_live_tab(&mut self) {
        self.live_tab_id = None;
    }

    pub(super) fn needs_transcript_replay(&self) -> bool {
        self.turns.iter().any(|turn| {
            !turn.steering.is_empty()
                || turn
                    .acp_launch
                    .as_ref()
                    .is_some_and(|launch| launch.needs_legacy_marker())
        })
    }

    pub(super) fn last_replay(&self) -> Option<&InteractiveLaunchOptions> {
        self.turns
            .iter()
            .rev()
            .find(|turn| {
                let Some(replay) = &turn.acp_launch else {
                    // A missing launch on a started legacy turn prevents exact replay.
                    return turn.turn_generation.is_some();
                };
                if replay.compact {
                    return false;
                }
                match replay.submitted {
                    // Fallback corrections have no standalone composer selections.
                    Some(sent) => sent && replay.selections.is_some(),
                    // Legacy generations predate dispatch and completed corrections
                    // lose their fallback link. Stop at ambiguous history.
                    None => {
                        turn.turn_generation.is_some()
                            && !self.turns.iter().any(|parent| {
                                parent
                                    .steering
                                    .iter()
                                    .any(|item| item.fallback_turn == Some(turn.index))
                            })
                    }
                }
            })?
            .acp_launch
            .as_ref()
            .filter(|launch| launch.submitted == Some(true))
    }

    fn saved_images(&self) -> impl Iterator<Item = &HarnessImageAttachment> {
        self.turns
            .iter()
            .flat_map(|t| &t.steering)
            .flat_map(|s| &s.launch.image_attachments)
            .chain(self.attachments.iter())
            .chain(
                self.turns
                    .iter()
                    .filter_map(|turn| turn.acp_launch.as_ref())
                    .flat_map(|launch| &launch.image_attachments),
            )
    }

    fn extend_attachments(&mut self, attachments: Vec<HarnessImageAttachment>) {
        if attachments.is_empty() {
            return;
        }
        let mut seen = self
            .attachments
            .iter()
            .map(|attachment| attachment.path.clone())
            .collect::<BTreeSet<_>>();
        for attachment in attachments {
            if seen.insert(attachment.path.clone()) {
                self.attachments.push(attachment);
            }
        }
    }

    fn next_turn_index(&self) -> u32 {
        self.turns
            .iter()
            .map(|turn| turn.index)
            .max()
            .unwrap_or(0)
            .saturating_add(1)
    }

    fn turn_for_update(
        &mut self,
        turn_index: Option<u32>,
    ) -> Option<&mut InteractiveSessionTurnRecord> {
        if let Some(turn_index) = turn_index {
            return self.turns.iter_mut().find(|turn| turn.index == turn_index);
        }
        self.turns
            .iter_mut()
            .rev()
            .find(|turn| turn.status.is_running() || turn.status.is_pending())
    }
}

pub(super) fn interactive_session_usage(
    record: &InteractiveSessionRecord,
    period: PricingPeriod,
) -> projections::TranscriptUsage {
    let mut total = projections::TranscriptUsage::default();
    for turn in record.turns.iter().filter(|turn| !turn.status.is_pending()) {
        let mut usage = if task_cost::token_usage_present(turn.usage) {
            turn.usage
        } else {
            let mut usage = StepUsageMetrics::default();
            for request in &turn.request_usage {
                usage.saturating_add_assign(request.usage());
            }
            usage
        };
        for explanation in &turn.explanation_usage {
            if task_cost::token_usage_present(explanation.usage) {
                usage.saturating_add_assign(explanation.usage);
            } else {
                for request in &explanation.request_usage {
                    usage.saturating_add_assign(request.usage());
                }
            }
        }
        let has_reported_usd = turn
            .request_usage
            .iter()
            .chain(
                turn.explanation_usage
                    .iter()
                    .flat_map(|explanation| &explanation.request_usage),
            )
            .any(|request| {
                request.reported_turn_usd.is_some() || request.reported_turn_usd_partial.is_some()
            });
        if !task_cost::token_usage_present(usage) && !has_reported_usd {
            continue;
        }
        let cost = task_cost::estimate_interactive_turn_cost(record, turn, period);
        total.tokens.saturating_add_assign(usage);
        total.cost.merge_invocation(cost);
    }
    total
}

pub(super) fn interactive_session_title(
    harness: InteractiveHarness,
    options: &InteractiveLaunchOptions,
) -> String {
    let prompt = options.prompt.trim();
    let fallback = match options.preset {
        InteractivePreset::Default => format!("{} session", harness.label()),
        InteractivePreset::Plan => format!("{} plan", harness.label()),
        InteractivePreset::Review => format!("{} review", harness.label()),
    };
    let title = if prompt.is_empty() {
        fallback
    } else {
        prompt.to_owned()
    };
    task_title_display(&title)
}

pub(super) fn interactive_session_metadata_path(base: &Utf8Path, session_id: Uuid) -> Utf8PathBuf {
    interactive_session_dir(base, session_id).join(INTERACTIVE_SESSION_METADATA_FILE)
}

pub(super) fn interactive_session_terminal_result_path(
    base: &Utf8Path,
    session_id: Uuid,
) -> Utf8PathBuf {
    interactive_session_dir(base, session_id).join(INTERACTIVE_SESSION_TERMINAL_RESULT_FILE)
}

pub(super) fn interactive_session_dir(base: &Utf8Path, session_id: Uuid) -> Utf8PathBuf {
    interactive_sessions_dir(base).join(session_id.to_string())
}

pub(super) fn interactive_sessions_dir(base: &Utf8Path) -> Utf8PathBuf {
    interactive_transcript_dir(base).join(INTERACTIVE_SESSIONS_DIR)
}

pub(super) fn read_chat_record(path: &Utf8Path) -> Result<InteractiveSessionRecord> {
    let value: serde_json::Value = read_json(path)?;
    crate::artifacts::validate_claude_references(
        path,
        &value,
        value["harness"] == "claude" && value["acp"] == true,
    )?;
    let record: InteractiveSessionRecord = serde_json::from_value(value)
        .map_err(|error| crate::artifacts::UnsupportedRecord(format!("{path}: {error}")))?;
    if record.acp != record.harness.is_acp().then_some(true) {
        return Err(crate::artifacts::UnsupportedRecord(format!(
            "{path}: invalid acp marker for {}",
            record.harness.id()
        ))
        .into());
    }
    let muse = path.with_file_name("muse.json");
    if record.harness == InteractiveHarness::Muse && muse.try_exists()? {
        crate::muse::Recovery::validate(&muse)?;
    }
    let session = path.with_file_name("acp.json");
    if record.acp == Some(true) && session.try_exists()? {
        let saved = read_json::<crate::acp::Session>(&session)?;
        if (record.harness == InteractiveHarness::Claude
            || saved.provider == Some(HarnessKind::Claude))
            && (saved.provider != Some(record.harness.harness_kind()) || saved.cwd != record.cwd)
        {
            return Err(crate::artifacts::UnsupportedRecord(format!(
                "{session}: Claude Code provider or workspace mismatch"
            ))
            .into());
        }
        let copilot = record.harness == InteractiveHarness::Copilot;
        if (saved.provider().harness_kind() == HarnessKind::Copilot) != copilot
            || copilot != saved.copilot.is_some()
        {
            return Err(crate::artifacts::UnsupportedRecord(format!(
                "{path}: inconsistent ACP provider or posture"
            ))
            .into());
        }
    }
    Ok(record)
}

pub(super) fn read_interactive_session(path: &Utf8Path) -> Result<InteractiveSessionRecord> {
    let record = read_chat_record(path)?;
    if record.ask.is_some()
        || path.parent().and_then(Utf8Path::file_name) != Some(record.id.to_string().as_str())
    {
        return Err(
            crate::artifacts::UnsupportedRecord(format!("{path}: session ID mismatch")).into(),
        );
    }
    Ok(record)
}

pub(super) fn read_terminal_result(
    path: &Utf8Path,
    session_id: Uuid,
    harness: InteractiveHarness,
) -> Result<Option<InteractiveSessionTerminalResult>> {
    if !path.try_exists()? {
        return Ok(None);
    }
    let value: serde_json::Value = read_json(path)?;
    crate::artifacts::validate_claude_references(
        path,
        &value,
        harness == InteractiveHarness::Claude,
    )?;
    let result: InteractiveSessionTerminalResult = serde_json::from_value(value)
        .map_err(|error| crate::artifacts::UnsupportedRecord(format!("{path}: {error}")))?;
    if result.format_version != INTERACTIVE_SESSION_TERMINAL_RESULT_FORMAT_VERSION
        || result.session_id != session_id
    {
        return Err(crate::artifacts::UnsupportedRecord(format!(
            "{path}: incompatible terminal result version or session ID"
        ))
        .into());
    }
    Ok(Some(result))
}

fn scan_interactive_session(path: &Utf8Path) -> Result<Option<InteractiveSessionRecord>> {
    match read_interactive_session(path) {
        Ok(record) => Ok(Some(record)),
        Err(error) if error.is::<crate::artifacts::UnsupportedRecord>() => Ok(None),
        Err(error) => Err(error),
    }
}

fn interactive_session_metadata_paths(base: &Utf8Path) -> Result<Vec<Utf8PathBuf>> {
    let dir = interactive_sessions_dir(base);
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut paths = Vec::new();
    for entry in fs::read_dir(&dir).with_context(|| format!("reading {dir}"))? {
        let entry = entry.with_context(|| format!("reading {dir} entry"))?;
        if !entry
            .file_type()
            .with_context(|| format!("reading file type in {dir}"))?
            .is_dir()
        {
            continue;
        }
        let path = Utf8PathBuf::from_path_buf(entry.path())
            .map_err(|path| anyhow!("interactive session path is not UTF-8: {}", path.display()))?
            .join(INTERACTIVE_SESSION_METADATA_FILE);
        if !path.exists() {
            continue;
        }
        paths.push(path);
    }
    Ok(paths)
}

pub(super) fn load_interactive_sessions(base: &Utf8Path) -> Result<Vec<InteractiveSessionRecord>> {
    let mut sessions = Vec::new();
    let mut skipped = Vec::new();
    for path in interactive_session_metadata_paths(base)? {
        let Some(mut record) = scan_interactive_session(&path)? else {
            skipped.push(path);
            continue;
        };
        record.live_tab_id = None;
        if !record.empty_review {
            sessions.push(record);
        }
    }
    if !skipped.is_empty() {
        tracing::warn!("skipped {} session records: {skipped:?}", skipped.len());
    }
    sessions.sort_by_key(|record| std::cmp::Reverse(record.updated_at));
    Ok(sessions)
}

// Serialize explanation read-modify-writes with foreground session saves.
static SESSION_WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(super) fn save_explanation(
    base: &Utf8Path,
    id: Uuid,
    ask: Option<AskKey>,
    snapshot: &crate::artifacts::ExplanationUsage,
) -> Result<()> {
    let _guard = SESSION_WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut record = match ask {
        Some(key) => key.load(base)?.context("missing Ask session")?,
        None => read_interactive_session(&interactive_session_metadata_path(base, id))?,
    };
    anyhow::ensure!(record.id == id, "session changed");
    record.publish_explanation(snapshot)?;
    write_interactive_session(base, &record)
}

impl InteractiveSessionRecord {
    pub(super) fn publish_explanation(
        &mut self,
        snapshot: &crate::artifacts::ExplanationUsage,
    ) -> Result<()> {
        let turn = self
            .turns
            .iter_mut()
            .find(|t| t.index == snapshot.origin_index)
            .context("missing explanation turn")?;
        snapshot.publish(&mut turn.explanation_usage);
        self.claude_explanations |=
            snapshot.harness == HarnessKind::Claude && self.harness != InteractiveHarness::Claude;
        Ok(())
    }
}

pub(super) fn save_interactive_session(
    base: &Utf8Path,
    record: &InteractiveSessionRecord,
) -> Result<()> {
    let _guard = SESSION_WRITE.lock().unwrap_or_else(|e| e.into_inner());
    write_interactive_session(base, record)
}

pub(super) fn toggle_interactive_session_favorite(
    base: &Utf8Path,
    session_id: Uuid,
) -> Result<InteractiveSessionRecord> {
    let _guard = SESSION_WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut record =
        read_interactive_session(&interactive_session_metadata_path(base, session_id))?;
    anyhow::ensure!(record.id == session_id, "session changed");
    record.favorite = !record.favorite;
    write_interactive_session(base, &record)?;
    Ok(record)
}

fn write_interactive_session(base: &Utf8Path, record: &InteractiveSessionRecord) -> Result<()> {
    if let Some(ask) = &record.ask {
        ask.key.store(base)?;
        let path = ask.key.dir(base).join(INTERACTIVE_SESSION_METADATA_FILE);
        if let Some(saved) = ask.key.load(base)? {
            anyhow::ensure!(saved.id == record.id, "Ask session changed");
        }
        return write_json(path, record);
    }
    let path = interactive_session_metadata_path(base, record.id);
    if path.try_exists()? {
        read_interactive_session(&path)?;
    }
    crate::artifacts::write_json(path, record)
}

pub(super) fn save_interactive_session_terminal_result(
    base: &Utf8Path,
    harness: InteractiveHarness,
    terminal_result: &InteractiveSessionTerminalResult,
) -> Result<()> {
    let path = interactive_session_terminal_result_path(base, terminal_result.session_id);
    read_terminal_result(&path, terminal_result.session_id, harness)?;
    crate::artifacts::write_json(path, terminal_result)
}

pub(super) fn recover_running_interactive_sessions_on_startup(base: &Utf8Path) -> Result<usize> {
    let mut recovered = 0;
    for metadata_path in interactive_session_metadata_paths(base)? {
        let Some(mut record) = scan_interactive_session(&metadata_path)? else {
            continue;
        };
        if record.status != InteractiveSessionStatus::Running {
            continue;
        }
        let result_path = metadata_path.with_file_name(INTERACTIVE_SESSION_TERMINAL_RESULT_FILE);
        let terminal_result = match read_terminal_result(&result_path, record.id, record.harness) {
            Ok(result) => result,
            Err(error) if error.is::<crate::artifacts::UnsupportedRecord>() => {
                tracing::warn!("{error:#}");
                continue;
            }
            Err(_) => None,
        };
        let completed = terminal_result
            .as_ref()
            .is_some_and(|result| record.apply_successful_terminal_result(result, None));
        if !completed {
            record.mark_terminal(InteractiveSessionStatus::Killed);
        }
        record.detach_live_tab();
        save_interactive_session(base, &record)
            .with_context(|| format!("recovering stale interactive session {}", record.id))?;
        recovered += 1;
    }
    Ok(recovered)
}

fn snapshot_paths<'a>(
    base: &'a Utf8Path,
    turns: &'a [InteractiveSessionTurnRecord],
) -> impl Iterator<Item = Utf8PathBuf> + 'a {
    turns
        .iter()
        .flat_map(|t| {
            t.acp_launch
                .iter()
                .chain(t.steering.iter().map(|s| &s.launch))
        })
        .flat_map(|l| &l.text_files)
        .map(|s| s.location(base, None))
}

pub(super) fn cleanup_interactive_session(base: &Utf8Path, session_id: Uuid) -> Result<()> {
    let path = interactive_session_metadata_path(base, session_id);
    let record = read_interactive_session(&path)
        .with_context(|| format!("reading interactive session {session_id}"))?;
    let terminal_result_path = interactive_session_terminal_result_path(base, session_id);
    read_terminal_result(&terminal_result_path, session_id, record.harness)?;
    let artifact_roots = interactive_session_cleanup_artifact_roots(base)?;
    let attachment_roots = interactive_session_cleanup_attachment_roots(base);
    let mut artifact_paths = BTreeSet::new();
    if let Some(path) = &record.transcript_path
        && let Some(path) = contained_existing_artifact_path(
            &artifact_roots,
            base,
            path,
            "interactive session transcript",
        )
    {
        artifact_paths.insert(path);
    }
    for path in &record.log_paths {
        if let Some(path) =
            contained_existing_artifact_path(&artifact_roots, base, path, "interactive session log")
        {
            artifact_paths.insert(path);
        }
    }
    let mut attachment_dirs = BTreeSet::new();
    if let Some(attachment_roots) = &attachment_roots {
        // A retired harness can still own a reference to a shared image.
        #[derive(Deserialize)]
        struct AttachmentReferences {
            #[serde(default)]
            attachments: Vec<HarnessImageAttachment>,
            #[serde(default)]
            turns: Vec<InteractiveSessionTurnRecord>,
        }
        let mut shared = BTreeSet::new();
        for other in interactive_session_metadata_paths(base)? {
            if other == path {
                continue;
            }
            let refs: AttachmentReferences = read_json(other)?;
            shared.extend(snapshot_paths(base, &refs.turns).filter_map(|path| {
                contained_existing_artifact_path(attachment_roots, base, &path, "text attachment")
            }));
            let images = refs.attachments.into_iter().chain(
                refs.turns
                    .into_iter()
                    .flat_map(|turn| {
                        turn.acp_launch
                            .into_iter()
                            .chain(turn.steering.into_iter().map(|s| s.launch))
                    })
                    .flat_map(|launch| launch.image_attachments),
            );
            shared.extend(images.filter_map(|image| {
                contained_existing_artifact_path(
                    attachment_roots,
                    base,
                    &image.path,
                    "interactive session attachment",
                )
            }));
        }
        for file in snapshot_paths(base, &record.turns) {
            if let Some(path) =
                contained_existing_artifact_path(attachment_roots, base, &file, "text attachment")
                && !shared.contains(&path)
            {
                if let Some(parent) = path.parent() {
                    attachment_dirs.insert(parent.to_owned());
                }
                artifact_paths.insert(path);
            }
        }
        for attachment in record.saved_images() {
            let Some(path) = contained_existing_artifact_path(
                attachment_roots,
                base,
                &attachment.path,
                "interactive session attachment",
            ) else {
                continue;
            };
            if shared.contains(&path) {
                continue;
            }
            if let Some(parent) = path.parent() {
                attachment_dirs.insert(parent.to_path_buf());
            }
            artifact_paths.insert(path);
        }
    }
    image_history::cleanup(base, session_id)?;
    for path in artifact_paths {
        crate::artifacts::remove_file_if_exists(&path)
            .with_context(|| format!("removing interactive session artifact {path}"))?;
    }
    for dir in attachment_dirs {
        let _ = fs::remove_dir(&dir);
    }
    crate::artifacts::remove_file_if_exists(&terminal_result_path).with_context(|| {
        format!("removing interactive session terminal result {terminal_result_path}")
    })?;
    crate::artifacts::remove_file_if_exists(&path)
        .with_context(|| format!("removing interactive session metadata {path}"))?;
    let session_dir = interactive_session_dir(base, session_id);
    if record.acp == Some(true) {
        crate::artifacts::remove_file_if_exists(session_dir.join("acp.json"))?;
    }
    match fs::remove_dir(&session_dir) {
        Ok(()) => {}
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
            ) => {}
        Err(error) => {
            return Err(error)
                .with_context(|| format!("removing interactive session directory {session_dir}"));
        }
    }
    Ok(())
}

fn interactive_session_cleanup_artifact_roots(base: &Utf8Path) -> Result<ContainmentRoots> {
    let interactive_root = interactive_transcript_dir(base);
    let codex_root = forgra_root(base).join(super::codex_session::CODEX_SESSION_LOG_DIR);
    let mut roots = Vec::new();
    if interactive_root.exists() {
        roots.push((interactive_root.as_path(), "interactive artifact root"));
    }
    if codex_root.exists() {
        roots.push((codex_root.as_path(), "Codex session artifact root"));
    }
    ContainmentRoots::from_existing_dirs(roots)
}

pub(super) fn interactive_session_cleanup_attachment_roots(
    base: &Utf8Path,
) -> Option<ContainmentRoots> {
    let attachment_root = interactive_transcript_dir(base).join("attachments");
    if !attachment_root.exists() {
        return None;
    }
    ContainmentRoots::from_existing_dirs([(
        attachment_root.as_path(),
        "interactive session attachment root",
    )])
    .ok()
}

pub(super) fn checked_chat_attachment(
    base: &Utf8Path,
    image: &HarnessImageAttachment,
) -> Result<Utf8PathBuf> {
    let roots =
        interactive_session_cleanup_attachment_roots(base).context("Attachment unavailable")?;
    let path = roots
        .resolve_existing_file(base, &image.path, "recovery attachment")
        .context("Attachment unavailable")?;
    anyhow::ensure!(
        image.mime_type == "image/png"
            && image.size_bytes <= COMPOSER_IMAGE_ATTACHMENT_MAX_BYTES as u64
            && fs::metadata(&path)?.len() == image.size_bytes,
        "Attachment unavailable or changed"
    );
    Ok(path)
}

fn contained_existing_artifact_path(
    roots: &ContainmentRoots,
    base: &Utf8Path,
    path: &Utf8Path,
    label: &str,
) -> Option<Utf8PathBuf> {
    roots.resolve_existing_file(base, path, label).ok()
}

pub(super) fn interactive_session_archived(
    record: &InteractiveSessionRecord,
    now: OffsetDateTime,
    dashboard_max_age_hours: usize,
) -> bool {
    if record.favorite
        || dashboard_max_age_hours == 0
        || record.status != InteractiveSessionStatus::Completed
    {
        return false;
    }
    let max_age = time::Duration::hours(dashboard_max_age_hours as i64);
    now > record.updated_at && now - record.updated_at > max_age
}

pub(super) fn is_steering_event(event: &crate::artifacts::TranscriptEvent) -> bool {
    matches!(event, crate::artifacts::TranscriptEvent::ToolOutput {
        method: Some(m), ..
    } if m == "forgra/steer")
}

impl TuiApp {
    pub(super) fn invalidate_session_usage(&mut self, id: Uuid) {
        self.interactive_session_usage_cache
            .retain(|(session, _), _| *session != id);
    }

    pub(super) fn invalidate_interactive_session_usage_cache(&mut self) {
        self.interactive_session_usage_cache.clear();
    }

    pub(super) fn interactive_session_header_usage(
        &mut self,
        session_id: Uuid,
        available: usize,
    ) -> Option<String> {
        let period = PricingPeriod::current();
        let Self {
            interactive_sessions,
            interactive_session_usage_cache,
            ..
        } = self;
        let record = interactive_sessions
            .iter()
            .find(|record| record.id == session_id)?;
        let usage = interactive_session_usage_cache
            .entry((session_id, period))
            .or_insert_with(|| interactive_session_usage(record, period));
        transcript_usage_text(usage.tokens, &usage.cost, available)
    }

    pub(super) fn publish_session_snapshot(&mut self, mut records: Vec<InteractiveSessionRecord>) {
        let owners = self
            .interactive_sessions
            .iter()
            .filter(|r| r.live_tab_id.is_some())
            .map(|r| (r.id, r))
            .collect::<BTreeMap<_, _>>();
        for record in &mut records {
            let owner = owners.get(&record.id);
            record.live_tab_id = owner.and_then(|r| r.live_tab_id);
            // Correction permissions are intentionally absent from disk. A rejected
            // correction may still need them to start its queued follow-up.
            if let Some(previous) =
                owner.and_then(|r| r.turns.iter().find(|t| t.status.is_running()))
                && !previous.steering.is_empty()
                && let Some(turn) = record.turns.iter_mut().find(|t| {
                    t.index == previous.index && t.turn_generation == previous.turn_generation
                })
            {
                for item in &mut turn.steering {
                    if let Some(saved) = previous.steering.iter().find(|s| s.id == item.id) {
                        item.launch
                            .permissions
                            .clone_from(&saved.launch.permissions);
                    }
                }
            }
        }
        // Local reports have no execution row. A newly opened Ask may also
        // still be waiting for its first metadata write.
        for record in &self.interactive_sessions {
            if let Some(ask) = &record.ask
                && record.live_tab_id.is_some()
                && !records
                    .iter()
                    .any(|r| r.ask.as_ref().is_some_and(|a| a.key == ask.key))
            {
                records.push(record.clone());
            }
        }
        for tab in &mut self.tabs {
            if let MainTabKind::File(file) = &mut tab.kind
                && let Some(record) = records
                    .iter()
                    .find(|r| r.transcript_path.as_ref() == Some(&file.path))
                && let Some(view) = self
                    .task_artifact_views
                    .get_mut(&tab.id)
                    .and_then(|views| views.get_mut(&file.path))
            {
                view.folds.turn_ended = record.status.is_terminal();
            }
        }
        self.interactive_sessions = records;
        self.invalidate_interactive_session_usage_cache();
    }

    pub(super) fn add_interactive_session(
        &mut self,
        record: InteractiveSessionRecord,
    ) -> Result<()> {
        save_interactive_session(&self.state_dir, &record)?;
        self.publish_new_interactive_session(record);
        Ok(())
    }

    pub(super) fn publish_new_interactive_session(&mut self, record: InteractiveSessionRecord) {
        self.invalidate_session_usage(record.id);
        self.interactive_sessions.retain(|r| r.id != record.id);
        self.interactive_sessions.push(record);
        self.invalidate_task_dashboard_projection(None);
        self.interactive_session_warning = None;
    }

    pub(super) fn mark_interactive_session_running(
        &mut self,
        session_id: Uuid,
        tab_id: u64,
        title: Option<String>,
        attachments: Vec<HarnessImageAttachment>,
    ) {
        self.update_interactive_session(session_id, |record| {
            record.attach_live_tab(tab_id);
            record.mark_running(title, attachments);
        });
    }

    #[cfg(test)]
    pub(super) fn mark_interactive_session_completed(&mut self, session_id: Uuid) {
        self.update_interactive_session(session_id, |record| {
            if record.status != InteractiveSessionStatus::Killed {
                record.mark_terminal(InteractiveSessionStatus::Completed);
            }
        });
    }

    pub(super) fn mark_interactive_session_failed(&mut self, session_id: Uuid) {
        self.update_interactive_session(session_id, |record| {
            if record.status != InteractiveSessionStatus::Killed {
                record.mark_terminal(InteractiveSessionStatus::Failed);
            }
        });
    }

    pub(super) fn mark_interactive_session_killed(&mut self, session_id: Uuid) {
        self.update_interactive_session(session_id, |record| {
            record.mark_terminal(InteractiveSessionStatus::Killed);
        });
    }

    pub(super) fn add_interactive_session_pending_turn(
        &mut self,
        session_id: Uuid,
        requested_model: Option<String>,
        requested_service_tier: Option<String>,
        requested_effort: Option<String>,
        acp_launch: Option<InteractiveLaunchOptions>,
        implement_from_plan: bool,
    ) -> Option<u32> {
        self.update_interactive_session(session_id, |record| {
            let index = record.push_pending_turn_with_implement_from_plan(
                requested_model,
                requested_service_tier,
                implement_from_plan,
            );
            let turn = record.turns.last_mut().expect("newly appended turn");
            if let Some(launch) = &acp_launch
                && let Some(settings) = &launch.selections
            {
                record.opencode_approval = launch.opencode_approval;
                record.agent_selection.clone_from(&launch.agent_selection);
                record.composer_settings = Some((launch.preset.persistent(), settings.clone()));
            }
            turn.acp_launch = acp_launch;
            turn.requested_effort = requested_effort;
            index
        })
        .and_then(|update| update.persistence.ok().map(|()| update.result))
    }

    pub(super) fn mark_interactive_session_turn_finished(
        &mut self,
        terminal_result: InteractiveSessionTerminalResult,
        continuation: Option<(u64, String, Vec<HarnessImageAttachment>)>,
    ) -> Result<bool> {
        let session_id = terminal_result.session_id;
        let Some(update) = self.update_interactive_session(session_id, |record| {
            record.apply_successful_terminal_result(&terminal_result, continuation)
        }) else {
            return Ok(false);
        };
        update.persistence?;
        Ok(update.result)
    }

    pub(super) fn mark_interactive_session_turn_service_tiers(
        &mut self,
        session_id: Uuid,
        turn_index: Option<u32>,
        requested: Option<String>,
        effective: Option<String>,
    ) {
        self.update_interactive_session(session_id, |record| {
            record.update_turn_service_tiers(turn_index, requested, effective);
        });
    }

    pub(super) fn mark_interactive_session_turn_usage(
        &mut self,
        session_id: Uuid,
        turn_index: Option<u32>,
        usage: StepUsageMetrics,
        request_usage: Vec<RequestUsageRecord>,
    ) -> Result<()> {
        let update = self
            .update_interactive_session(session_id, |record| {
                record.update_turn_usage(turn_index, usage, request_usage)
            })
            .context("usage session is missing")?;
        update.persistence?;
        anyhow::ensure!(update.result, "no matching turn usage to save");
        Ok(())
    }

    pub(super) fn detach_interactive_session_live_tab(&mut self, session_id: Uuid) {
        let local_only = !self.owns_workspace()
            || self.tabs.iter().any(|tab| {
                matches!(&tab.kind, MainTabKind::CodexSession(chat)
                if chat.session_id == session_id
                    && (chat.transcript_only
                        || chat.restoring_history
                        || chat.awaiting_validation()))
            });
        if let Some(record) = self
            .interactive_sessions
            .iter_mut()
            .find(|r| r.id == session_id && (local_only || r.ask.is_some()))
        {
            record.detach_live_tab();
            return;
        }
        self.update_interactive_session(session_id, |record| {
            record.detach_live_tab();
        });
    }

    pub(super) fn cleanup_interactive_session_card(&mut self, session_id: Uuid) {
        if self.return_before(chat_tree::After::Delete(session_id)) {
            return;
        }
        let Some(record) = self
            .interactive_sessions
            .iter()
            .find(|record| record.id == session_id)
        else {
            self.error_message = Some("select a persisted session to clean up".to_owned());
            return;
        };
        if !record.status.is_terminal() {
            self.error_message = Some("abort the running session before cleanup".to_owned());
            return;
        }
        let live_tab_id = record.live_tab_id;
        if let Some(tab_id) = live_tab_id
            && let Some(index) = self.tab_index_by_id(tab_id)
        {
            self.remove_tab_by_index(index);
        }
        match cleanup_interactive_session(&self.state_dir, session_id) {
            Ok(()) => {
                if let Some(draft) = self.failed_chat_drafts.remove(&session_id)
                    && let Some(index) = self.tabs.iter().position(|t| {
                        matches!(&t.kind, MainTabKind::CodexSession(c) if c.is_draft && c.session_id == draft)
                    })
                    && self.pane_tree.pane_for_tab(self.tabs[index].id).is_none()
                {
                    self.remove_tab_by_index(index);
                }
                self.interactive_sessions
                    .retain(|record| record.id != session_id);
                self.invalidate_session_usage(session_id);
                if self.selected_task_card == Some(TaskCardSelection::Session(session_id)) {
                    self.selected_task_card = None;
                }
                if self.archived_task_card == Some(TaskCardSelection::Session(session_id)) {
                    self.archived_task_card = None;
                }
                self.dashboard_frame_cache.clear();
                self.invalidate_task_dashboard_projection(None);
                self.status_message = Some(format!("removed interactive session {session_id}"));
                self.interactive_session_warning = None;
            }
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
            }
        }
    }

    pub(super) fn abort_interactive_session_card(&mut self, session_id: Uuid) {
        let Some(live_tab_id) = self
            .interactive_sessions
            .iter()
            .find(|record| record.id == session_id)
            .and_then(|record| record.live_tab_id)
        else {
            self.error_message = Some("session has no live tab to abort".to_owned());
            return;
        };
        let Some(index) = self.tab_index_by_id(live_tab_id) else {
            self.error_message = Some("session tab is no longer open".to_owned());
            return;
        };
        if matches!(self.tabs[index].kind, MainTabKind::CodexSession(_)) {
            self.stop_codex_session_turn(live_tab_id);
        } else {
            self.error_message = Some("session tab is no longer interactive".to_owned());
        }
    }

    pub(super) fn can_reopen_chat(&self, record: &InteractiveSessionRecord) -> bool {
        let native = record.harness == InteractiveHarness::Codex
            && record.turns.iter().any(|t| {
                t.acp_launch
                    .as_ref()
                    .and_then(|l| l.native_thread.as_deref())
                    .is_some_and(|id| !id.trim().is_empty())
            });
        (record.acp == Some(true)
            || native
            || record.pending_handoff.is_some()
            || (record.harness == InteractiveHarness::Muse
                && crate::muse::Recovery::thread(
                    &interactive_session_dir(&self.state_dir, record.id).join("muse.json"),
                )
                .is_ok()))
            && self.owns_workspace()
            && record.status != InteractiveSessionStatus::Running
            && read_terminal_result(
                &interactive_session_terminal_result_path(&self.state_dir, record.id),
                record.id,
                record.harness,
            )
            .is_ok()
    }

    pub(super) fn release_saved_chat(&mut self, tab_id: u64) {
        if self.pane_tree.pane_for_tab(tab_id).is_some() {
            return;
        }
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return;
        };
        let MainTabKind::CodexSession(chat) = &self.tabs[index].kind else {
            return;
        };
        if !chat.detached_by_clear
            || chat.is_draft
            || chat.ask.is_some()
            || !matches!(chat.status, CodexSessionStatus::Idle)
            || chat.pending_first_send.is_some()
            || chat.pending_question.is_some()
            || !chat.queued_turns.is_empty()
            || self.has_unsent_chat(&self.tabs[index])
        {
            return;
        }
        if self.interactive_sessions.iter().any(|r| {
            r.id == chat.session_id
                && r.live_tab_id == Some(tab_id)
                && r.status.is_terminal()
                && r.transcript_path
                    .as_ref()
                    .is_some_and(|path| path.is_file())
                && self.can_reopen_chat(r)
                && self.read_chat_replay(r).is_ok()
        }) {
            self.cleanup_removed_tab(tab_id, index);
            self.tabs.remove(index);
            self.sync_active_tab_index_from_pane();
        }
    }

    pub(super) fn open_interactive_session_card(&mut self, session_id: Uuid) {
        let Some(record) = self
            .interactive_sessions
            .iter()
            .find(|record| record.id == session_id)
            .cloned()
        else {
            let path = interactive_session_metadata_path(&self.state_dir, session_id);
            if path.exists()
                && let Err(error) = read_interactive_session(&path)
            {
                self.error_message = Some(format!("{error:#}"));
            }
            return;
        };
        if let Some(draft_id) = self.failed_chat_drafts.get(&session_id)
            && let Some(tab) = self.tabs.iter().find(|t| {
                matches!(&t.kind, MainTabKind::CodexSession(c) if c.is_draft && c.session_id == *draft_id)
            })
        {
            self.activate_tab_by_id(tab.id);
            return;
        }
        if let Some(tab_id) = record.live_tab_id
            && self.session_tab_matches(tab_id, session_id)
        {
            if self.pane_tree.pane_for_tab(tab_id).is_none() {
                self.pane_tree.insert_tab(self.active_pane_id, tab_id, None);
            }
            self.activate_tab_by_id(tab_id);
            return;
        }
        if self.can_reopen_chat(&record) {
            if let Err(error) = self.reopen_acp_session(&record) {
                self.error_message = Some(format!("{error:#}"));
            }
            return;
        }
        if let Some(path) = record
            .transcript_path
            .as_ref()
            .filter(|path| path.exists())
            .or_else(|| record.log_paths.iter().find(|path| path.exists()))
        {
            self.open_interactive_session_file(path.clone(), &record);
        } else {
            self.error_message = Some("session transcript is not available".to_owned());
        }
    }

    pub(super) fn open_interactive_session_card_in_background(&mut self, session_id: Uuid) {
        let Some(record) = self
            .interactive_sessions
            .iter()
            .find(|record| record.id == session_id)
            .cloned()
        else {
            let path = interactive_session_metadata_path(&self.state_dir, session_id);
            if path.exists()
                && let Err(error) = read_interactive_session(&path)
            {
                self.error_message = Some(format!("{error:#}"));
            }
            return;
        };
        if let Some(draft_id) = self.failed_chat_drafts.get(&session_id)
            && let Some(tab_id) = self
                .tabs
                .iter()
                .find(|tab| {
                    matches!(&tab.kind, MainTabKind::CodexSession(chat) if chat.is_draft && chat.session_id == *draft_id)
                })
                .map(|tab| tab.id)
        {
            self.reinsert_background_tab(tab_id);
            return;
        }
        if let Some(tab_id) = record.live_tab_id
            && self.session_tab_matches(tab_id, session_id)
        {
            self.reinsert_background_tab(tab_id);
            return;
        }
        if self.can_reopen_chat(&record) {
            if let Err(error) = self.reopen_acp_session_in_background(&record) {
                self.error_message = Some(format!("{error:#}"));
            }
            return;
        }
        if let Some(path) = record
            .transcript_path
            .as_ref()
            .filter(|path| path.exists())
            .or_else(|| record.log_paths.iter().find(|path| path.exists()))
        {
            self.open_interactive_session_file_in_background(path.clone(), &record);
        } else {
            self.error_message = Some("session transcript is not available".to_owned());
        }
    }

    fn reinsert_background_tab(&mut self, tab_id: u64) {
        if self.tab_by_id(tab_id).is_none() || self.pane_tree.pane_for_tab(tab_id).is_some() {
            return;
        }
        if let Some(pane_id) = self.background_tab_pane_id() {
            let _ = self.pane_tree.insert_tab_background(pane_id, tab_id);
        }
    }

    fn open_interactive_session_file_in_background(
        &mut self,
        path: Utf8PathBuf,
        record: &InteractiveSessionRecord,
    ) {
        let id = if let Some(tab_id) = self
            .tabs
            .iter()
            .find(|tab| matches!(&tab.kind, MainTabKind::File(file) if file.path == path))
            .map(|tab| tab.id)
        {
            self.reinsert_background_tab(tab_id);
            tab_id
        } else {
            let tab = read_only_file_tab(&self.state_dir, path.clone(), 0, 0);
            let id = self.next_tab_id;
            self.push_tab_with_id_background(id, MainTabKind::File(tab));
            id
        };
        let Some(MainTab {
            kind: MainTabKind::File(tab),
            ..
        }) = self.tabs.iter_mut().find(|tab| tab.id == id)
        else {
            return;
        };
        if self.runtime_tx.is_some() && record.transcript_path.as_ref() == Some(&path) {
            tab.transcript_max_scroll.get_or_insert(0);
            self.task_artifact_views
                .entry(id)
                .or_default()
                .entry(path)
                .or_default()
                .folds
                .turn_ended = record.status.is_terminal();
            return;
        }
        if record.transcript_path.as_ref() == Some(&path) && record.needs_transcript_replay() {
            Self::restore_file_steering(record, tab);
        }
        tab.session_preview = tasks::ArtifactPreviewSource::session(&path, record);
        self.task_artifact_preview_cache.remove(&id);
        if tab.session_preview.is_some() {
            tab.transcript_max_scroll.get_or_insert(0);
            self.task_artifact_views
                .entry(id)
                .or_default()
                .entry(path)
                .or_default()
                .folds
                .turn_ended = record.status.is_terminal();
        } else {
            tab.transcript_max_scroll = None;
        }
    }

    pub(super) fn update_interactive_session<R>(
        &mut self,
        session_id: Uuid,
        update: impl FnOnce(&mut InteractiveSessionRecord) -> R,
    ) -> Option<InteractiveSessionUpdate<R>> {
        let index = self
            .interactive_sessions
            .iter()
            .position(|record| record.id == session_id)?;
        let mut record = self.interactive_sessions[index].clone();
        let result = update(&mut record);
        let persistence = save_interactive_session(&self.state_dir, &record)
            .with_context(|| format!("saving interactive session {session_id}"));
        match &persistence {
            Ok(()) => {
                let ask = record.ask.is_some();
                if record.status.is_terminal()
                    && let Some(id) = record.live_tab_id
                    && let Some(tab) = self.codex_session_tab_mut_by_id(id)
                {
                    for turn in &record.turns {
                        if !turn.steering.is_empty() {
                            super::codex_session::steering::refresh(tab, &turn.steering);
                        }
                    }
                }
                self.interactive_sessions[index] = record;
                self.invalidate_session_usage(session_id);
                if ask {
                    self.refresh_ask_chart_cache();
                }
                self.interactive_session_warning = None;
                self.invalidate_task_dashboard_projection(None);
            }
            Err(error) => {
                self.interactive_session_warning =
                    Some(format!("Interactive session save failed: {error:#}"));
            }
        }
        Some(InteractiveSessionUpdate {
            result,
            persistence,
        })
    }

    fn session_tab_matches(&self, tab_id: u64, session_id: Uuid) -> bool {
        self.tab_by_id(tab_id).is_some_and(|tab| match &tab.kind {
            MainTabKind::CodexSession(session) => session.session_id == session_id,
            _ => false,
        })
    }

    fn restore_file_steering(record: &InteractiveSessionRecord, tab: &mut FileTab) {
        if let Some(lines) = tab.content.lines()
            && let Some(mut history) =
                crate::artifacts::decode_transcript_events_lossy(&lines.join("\n"))
        {
            history.events.retain(|event| !is_steering_event(event));
            record.replay_steering(&mut history.events);
            if let Ok(text) = history
                .events
                .iter()
                .map(crate::artifacts::encode_transcript_event)
                .collect::<Result<String>>()
            {
                tab.markdown_preview_cache = None;
                *tab.layout = Default::default();
                tab.content = file_content_from_bytes(text.into_bytes());
            }
        }
    }

    fn open_interactive_session_file(
        &mut self,
        path: Utf8PathBuf,
        record: &InteractiveSessionRecord,
    ) {
        let id = if let Some(tab_id) = self.find_tab_in_active_pane(
            |tab| matches!(&tab.kind, MainTabKind::File(file) if file.path == path),
        ) {
            self.activate_tab_by_id(tab_id);
            tab_id
        } else {
            let tab = read_only_file_tab(&self.state_dir, path.clone(), 0, 0);
            let id = self.push_tab(MainTabKind::File(tab));
            self.focus_pane = FocusPane::Main;
            id
        };
        let Some(MainTab {
            kind: MainTabKind::File(tab),
            ..
        }) = self.tabs.iter_mut().find(|t| t.id == id)
        else {
            return;
        };
        if self.runtime_tx.is_some() && record.transcript_path.as_ref() == Some(&path) {
            tab.transcript_max_scroll.get_or_insert(0);
            self.task_artifact_views
                .entry(id)
                .or_default()
                .entry(path)
                .or_default()
                .folds
                .turn_ended = record.status.is_terminal();
            return;
        }
        if record.transcript_path.as_ref() == Some(&path) && record.needs_transcript_replay() {
            Self::restore_file_steering(record, tab);
        }
        tab.session_preview = tasks::ArtifactPreviewSource::session(&path, record);
        self.task_artifact_preview_cache.remove(&id);
        if tab.session_preview.is_some() {
            tab.transcript_max_scroll.get_or_insert(0);
            self.task_artifact_views
                .entry(id)
                .or_default()
                .entry(path)
                .or_default()
                .folds
                .turn_ended = record.status.is_terminal();
        } else {
            tab.transcript_max_scroll = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_terminal_usage_requires_a_matching_chat_on_recovery() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut chat = usage_session(InteractiveHarness::OpenCode, &root);
        let turn = chat.push_running_turn(None, None);
        save_interactive_session(&root, &chat).unwrap();
        let path = interactive_session_metadata_path(&root, chat.id);
        let original = fs::read(&path).unwrap();
        let terminal = interactive_session_terminal_result_path(&root, chat.id);
        let mut result = InteractiveSessionTerminalResult::successful(
            chat.id,
            turn,
            1,
            None,
            chat.created_at,
            StepUsageMetrics::default(),
            vec![RequestUsageRecord {
                provider: Some("claude".into()),
                ..Default::default()
            }],
        );
        write_json(&terminal, &result).unwrap();
        let bytes = fs::read(&terminal).unwrap();
        assert!(read_terminal_result(&terminal, chat.id, InteractiveHarness::Claude).is_ok());
        assert_eq!(
            recover_running_interactive_sessions_on_startup(&root).unwrap(),
            0
        );
        assert!(cleanup_interactive_session(&root, chat.id).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(fs::read(&terminal).unwrap(), bytes);
        result.request_usage[0].provider = Some("fake_claude".into());
        write_json(&terminal, &result).unwrap();
        assert!(read_terminal_result(&terminal, chat.id, InteractiveHarness::Claude).is_err());
    }

    #[test]
    fn claude_explanation_preserves_other_chat_providers_and_rejects_retired_usage() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        for harness in [InteractiveHarness::Codex, InteractiveHarness::OpenCode] {
            let mut chat = usage_session(harness, &root);
            let index = chat.push_running_turn(None, None);
            let mut explanation = crate::tui::explain::sample_usage(index, chat.created_at);
            explanation.harness = HarnessKind::Claude;
            chat.publish_explanation(&explanation).unwrap();
            save_interactive_session(&root, &chat).unwrap();
            let path = interactive_session_metadata_path(&root, chat.id);
            let loaded = read_interactive_session(&path).unwrap();
            assert_eq!(loaded.harness, harness);
            assert_eq!(
                loaded.turns[0].explanation_usage[0].harness,
                HarnessKind::Claude
            );
            let mut mixed = chat.clone();
            mixed.turns[0].request_usage.push(RequestUsageRecord {
                provider: Some("claude".into()),
                ..Default::default()
            });
            write_json(&path, &mixed).unwrap();
            let bytes = fs::read(&path).unwrap();
            assert!(save_interactive_session(&root, &chat).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
            let mut retired = serde_json::to_value(&chat).unwrap();
            retired
                .as_object_mut()
                .unwrap()
                .remove("claude_explanations");
            write_json(&path, &retired).unwrap();
            let bytes = fs::read(&path).unwrap();
            assert!(save_interactive_session(&root, &chat).is_err());
            assert_eq!(fs::read(path).unwrap(), bytes);
        }
    }

    #[test]
    fn interactive_preset_override_is_rendered_from_persisted_launch_snapshot() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let mut catalog = PromptCatalog::load_from_owner(&root).unwrap();
        catalog
            .save_override(
                "tui.interactive.plan",
                "Custom plan preset: {{user_prompt}}".to_owned(),
                Vec::new(),
            )
            .unwrap();
        let (options, snapshot) = super::super::composer::catalog_interactive_launch_options(
            &root,
            InteractiveLaunchOptions {
                opencode_approval: None,
                permissions: None,
                agent_selection: None,
                provider_command: false,
                text_files: vec![],
                review: None,
                compact: false,
                selections: None,
                native_thread: None,
                display_prompt: None,
                submitted: None,
                prompt: "inspect queue safety".to_owned(),
                skill: None,
                preset: InteractivePreset::Plan,
                harness_options: HarnessOptions::default(),
                image_attachments: Vec::new(),
            },
        )
        .unwrap();
        assert_eq!(options.prompt, "Custom plan preset: inspect queue safety");
        assert_eq!(
            snapshot
                .templates
                .get("tui.interactive.plan")
                .unwrap()
                .template,
            "Custom plan preset: {{user_prompt}}"
        );

        let mut record = InteractiveSessionRecord::new(
            InteractiveHarness::Codex,
            "Plan".to_owned(),
            root.clone(),
            None,
            Vec::new(),
            Vec::new(),
            7,
        );
        record.prompt_snapshot = snapshot;
        save_interactive_session(&root, &record).unwrap();
        let loaded: InteractiveSessionRecord =
            read_json(interactive_session_metadata_path(&root, record.id)).unwrap();
        assert!(
            loaded
                .prompt_snapshot
                .templates
                .contains_key("tui.interactive.plan")
        );
    }

    #[test]
    fn unsupported_interactive_inputs_survive_startup_without_recovery() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut record = InteractiveSessionRecord::new(
            InteractiveHarness::Antigravity,
            "chat".into(),
            root.clone(),
            None,
            vec![],
            vec![],
            1,
        );
        record.push_pending_turn(None, None);
        record.turns[0].acp_launch = Some(InteractiveLaunchOptions {
            opencode_approval: None,
            permissions: None,
            agent_selection: None,
            provider_command: false,
            text_files: vec![],
            review: None,
            compact: false,
            selections: None,
            native_thread: None,
            display_prompt: None,
            submitted: None,
            prompt: "test".into(),
            preset: InteractivePreset::Default,
            skill: None,
            harness_options: HarnessOptions::default(),
            image_attachments: vec![],
        });
        let path = interactive_session_metadata_path(&root, record.id);
        let mut missing = serde_json::to_value(&record).unwrap();
        let mut unknown = missing.clone();
        missing.as_object_mut().unwrap().remove("prompt_snapshot");
        unknown["turns"][0]["acp_launch"]["future"] = serde_json::json!(true);
        for value in [missing, unknown] {
            crate::artifacts::write_json(&path, &value).unwrap();
            let bytes = fs::read(&path).unwrap();
            assert_eq!(
                recover_running_interactive_sessions_on_startup(&root).unwrap(),
                0
            );
            assert!(load_interactive_sessions(&root).unwrap().is_empty());
            assert!(save_interactive_session(&root, &record).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }

    #[test]
    fn mixed_workspace_skips_removed_harnesses_and_recovers_supported_records() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut task = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
        task.status = TaskStatus::Running;
        ArtifactStore::create(&root, &task).unwrap();
        let mut legacy = serde_json::to_value(&task).unwrap();
        let id = Uuid::new_v4();
        legacy["task_id"] = serde_json::json!(id);
        let graph = crate::workflows::built_in_registry()
            .unwrap()
            .require("ask")
            .unwrap()
            .graph(&crate::workflows::types::WorkflowInput {
                user_prompt: "Saved question".into(),
                target: root.clone(),
                input: None,
                image_attachments: vec![],
            })
            .unwrap();
        let worktree = root.join(".forgra/worktrees").join(id.to_string());
        fs::create_dir_all(&worktree).unwrap();
        fs::write(worktree.join("draft"), "local changes").unwrap();
        let mut step = crate::artifacts::StepTaskMetadata::pending(&graph.steps()[0]);
        step.mark_running(Some(worktree.clone()));
        legacy["steps"] = serde_json::json!([step]);
        legacy["graph"] = serde_json::json!(graph);
        legacy["graph"]["steps"][0]["harness"] = serde_json::json!("fake_opencode");
        let task_dir = task_root(&root, id);
        let task_path = task_metadata_path(&task_dir);
        crate::artifacts::write_json(&task_path, &legacy).unwrap();
        let task_bytes = fs::read(&task_path).unwrap();
        let corrupt_dir = task_root(&root, Uuid::new_v4());
        let corrupt_path = task_metadata_path(&corrupt_dir);
        let mut corrupt = legacy.clone();
        corrupt.as_object_mut().unwrap().remove("prompt");
        crate::artifacts::write_json(&corrupt_path, &corrupt).unwrap();

        let mut older = task.clone();
        older.id = Uuid::new_v4();
        let older_store = ArtifactStore::create(&root, &older).unwrap();
        let older_bytes = fs::read(older_store.metadata_path()).unwrap();
        let mut manifest = serde_json::json!(
            crate::launch_manifest::TuiLaunchManifest::resume_workflow(TaskOptions::default())
        );
        manifest["options"]["step_harness_overrides"]["ask"] =
            serde_json::json!({"harness":"opencode"});
        let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
        let manifest_path = crate::launch_manifest::tui_launch_manifest_path(older_store.root());
        fs::write(&manifest_path, &manifest_bytes).unwrap();
        let transcripts = interactive_transcript_dir(&root);
        let image_path = transcripts.join("attachments/images/shared.png");
        fs::create_dir_all(image_path.parent().unwrap()).unwrap();
        fs::write(&image_path, b"image").unwrap();
        let attachment = HarnessImageAttachment {
            path: image_path.clone(),
            name: "shared".into(),
            mime_type: "image/png".into(),
            width: 1,
            height: 1,
            size_bytes: 5,
        };
        let transcript = transcripts.join("saved.log");
        fs::write(&transcript, "chat history").unwrap();
        let chat = InteractiveSessionRecord::new(
            InteractiveHarness::Antigravity,
            "supported".into(),
            root.clone(),
            None,
            vec![],
            vec![attachment],
            1,
        );
        save_interactive_session(&root, &chat).unwrap();
        let chat_id = Uuid::new_v4();
        let chat_path = interactive_session_metadata_path(&root, chat_id);
        let mut legacy_chat = serde_json::to_value(&chat).unwrap();
        legacy_chat["harness"] = serde_json::json!("opencode");
        legacy_chat.as_object_mut().unwrap().remove("acp");
        legacy_chat["id"] = serde_json::json!(chat_id);
        legacy_chat["transcript_path"] = serde_json::json!(transcript);
        crate::artifacts::write_json(&chat_path, &legacy_chat).unwrap();
        let chat_bytes = fs::read(&chat_path).unwrap();

        let claude_chat_id = Uuid::new_v4();
        let claude_chat_path = interactive_session_metadata_path(&root, claude_chat_id);
        let mut legacy_claude_chat = serde_json::to_value(&chat).unwrap();
        legacy_claude_chat["harness"] = serde_json::json!("claude");
        legacy_claude_chat.as_object_mut().unwrap().remove("acp");
        legacy_claude_chat["id"] = serde_json::json!(claude_chat_id);
        legacy_claude_chat["transcript_path"] = serde_json::json!(transcript);
        crate::artifacts::write_json(&claude_chat_path, &legacy_claude_chat).unwrap();
        let claude_chat_bytes = fs::read(&claude_chat_path).unwrap();

        assert_eq!(recover_running_tasks_on_startup(&root).unwrap(), 1);
        assert_eq!(
            read_json::<serde_json::Value>(&corrupt_path).unwrap(),
            corrupt
        );
        assert!(!corrupt_dir.join(".corrupt").exists());
        assert!(
            ArtifactStore::open(&root, older.id)
                .unwrap_err()
                .is::<crate::artifacts::UnsupportedRecord>()
        );
        assert_eq!(fs::read(&manifest_path).unwrap(), manifest_bytes);
        assert_eq!(fs::read(older_store.metadata_path()).unwrap(), older_bytes);
        assert_eq!(
            recover_running_interactive_sessions_on_startup(&root).unwrap(),
            1
        );
        let tasks = load_recent_tasks(&root).unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].metadata.id, task.id);
        assert_eq!(tasks[0].metadata.status, TaskStatus::Stopped);
        let chats = load_interactive_sessions(&root).unwrap();
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].id, chat.id);
        assert_eq!(chats[0].status, InteractiveSessionStatus::Killed);
        crate::artifacts::write_json(
            tui_state_path(&root),
            &serde_json::json!({
                "tabs": [
                    {"id": 2, "kind": "task", "task_id": id, "scroll": 0},
                    {"id": 3, "kind": "task", "task_id": task.id, "scroll": 0}
                ]
            }),
        )
        .unwrap();
        let mut app = TuiApp::new(root.clone()).unwrap();
        let restored_tasks: Vec<_> = app
            .tabs
            .iter()
            .filter_map(|tab| match &tab.kind {
                MainTabKind::Task(tab) => Some(tab.task_id),
                _ => None,
            })
            .collect();
        assert_eq!(restored_tasks, [task.id]);
        app.open_task_tab(id);
        assert!(app.error_message.take().unwrap().contains("fake_opencode"));
        app.open_interactive_session_card(chat_id);
        assert!(app.error_message.take().unwrap().contains("opencode"));
        app.open_interactive_session_card(claude_chat_id);
        assert!(app.error_message.take().unwrap().contains("claude"));
        cleanup_interactive_session(&root, chat.id).unwrap();
        assert_eq!(fs::read_to_string(transcript).unwrap(), "chat history");
        assert_eq!(fs::read(image_path).unwrap(), b"image");
        assert_eq!(
            fs::read_to_string(worktree.join("draft")).unwrap(),
            "local changes"
        );
        assert_eq!(fs::read(chat_path).unwrap(), chat_bytes);
        assert_eq!(fs::read(claude_chat_path).unwrap(), claude_chat_bytes);
        assert_eq!(fs::read(task_path).unwrap(), task_bytes);
    }

    #[test]
    fn session_store_create_load_update_archive_and_cleanup() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let transcript = interactive_transcript_dir(&root).join("antigravity.log");
        let attachment_dir = interactive_transcript_dir(&root)
            .join("attachments")
            .join("images");
        let attachment_path = attachment_dir.join("image-01.png");
        fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        fs::create_dir_all(&attachment_dir).unwrap();
        fs::write(&transcript, "transcript").unwrap();
        fs::write(&attachment_path, [1_u8, 2, 3]).unwrap();
        let attachment = HarnessImageAttachment {
            name: "image".to_owned(),
            path: attachment_path.clone(),
            mime_type: "image/png".to_owned(),
            width: 1,
            height: 1,
            size_bytes: 3,
        };
        let mut record = InteractiveSessionRecord::new(
            InteractiveHarness::Antigravity,
            "Investigate parser".to_owned(),
            root.clone(),
            Some(transcript.clone()),
            Vec::new(),
            vec![attachment],
            7,
        );
        let session_id = record.id;
        save_interactive_session(&root, &record).unwrap();

        let loaded = load_interactive_sessions(&root).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, session_id);
        assert_eq!(loaded[0].live_tab_id, None);
        assert_eq!(loaded[0].status, InteractiveSessionStatus::Running);
        assert!(loaded[0].completed_at.is_none());
        let persisted_after_load: InteractiveSessionRecord =
            read_json(interactive_session_metadata_path(&root, session_id)).unwrap();
        assert_eq!(
            persisted_after_load.status,
            InteractiveSessionStatus::Running
        );
        assert_eq!(persisted_after_load.live_tab_id, Some(7));

        record.mark_terminal(InteractiveSessionStatus::Completed);
        record.updated_at = OffsetDateTime::UNIX_EPOCH;
        save_interactive_session(&root, &record).unwrap();
        assert!(interactive_session_archived(
            &record,
            OffsetDateTime::UNIX_EPOCH + time::Duration::hours(25),
            24,
        ));
        assert!(!interactive_session_archived(
            &record,
            OffsetDateTime::UNIX_EPOCH + time::Duration::hours(25),
            0,
        ));
        let terminal_result_path = interactive_session_terminal_result_path(&root, session_id);
        save_interactive_session_terminal_result(
            &root,
            record.harness,
            &InteractiveSessionTerminalResult::successful(
                session_id,
                1,
                1,
                None,
                OffsetDateTime::now_utc(),
                StepUsageMetrics::default(),
                Vec::new(),
            ),
        )
        .unwrap();

        let mut linked = record.clone();
        linked.id = Uuid::new_v4();
        linked.linked_session = Some(session_id);
        linked.transcript_path = None;
        linked.log_paths.clear();
        save_interactive_session(&root, &linked).unwrap();
        cleanup_interactive_session(&root, session_id).unwrap();
        assert!(!transcript.exists());
        assert!(attachment_path.exists());
        cleanup_interactive_session(&root, linked.id).unwrap();
        assert!(!attachment_path.exists());
        assert!(!terminal_result_path.exists());
        assert!(!interactive_session_metadata_path(&root, session_id).exists());
    }

    #[test]
    fn session_favorite_roundtrip_defaults_omits_false_and_preserves_fields() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut record = InteractiveSessionRecord::new(
            InteractiveHarness::OpenCode,
            "Favorite roundtrip".to_owned(),
            root.clone(),
            None,
            Vec::new(),
            Vec::new(),
            9,
        );
        let turn = record.push_running_turn(Some("opencode-go/gpt-6-luna".to_owned()), None);
        record.update_turn_usage(
            Some(turn),
            StepUsageMetrics {
                tokens_read: 120,
                tokens_written: 30,
                ..StepUsageMetrics::default()
            },
            Vec::new(),
        );
        record.mark_terminal(InteractiveSessionStatus::Completed);
        let updated_at = OffsetDateTime::UNIX_EPOCH + time::Duration::hours(2);
        record.updated_at = updated_at;
        save_interactive_session(&root, &record).unwrap();

        let path = interactive_session_metadata_path(&root, record.id);
        let before = serde_json::to_value(&record).unwrap();
        assert!(before.get("favorite").is_none());
        let mut legacy = before.clone();
        legacy.as_object_mut().unwrap().remove("favorite");
        crate::artifacts::write_json(&path, &legacy).unwrap();
        let loaded: InteractiveSessionRecord = read_json(&path).unwrap();
        assert!(!loaded.favorite);

        let toggled = toggle_interactive_session_favorite(&root, record.id).unwrap();
        assert!(toggled.favorite);
        assert_eq!(toggled.updated_at, updated_at);
        assert_eq!(toggled.live_tab_id, Some(9));
        let stored: serde_json::Value = read_json(&path).unwrap();
        assert_eq!(stored["favorite"], serde_json::json!(true));
        let mut stored_without_favorite = stored.clone();
        stored_without_favorite
            .as_object_mut()
            .unwrap()
            .remove("favorite");
        assert_eq!(stored_without_favorite, before);

        let untoggled = toggle_interactive_session_favorite(&root, record.id).unwrap();
        assert!(!untoggled.favorite);
        assert_eq!(untoggled.updated_at, updated_at);
        assert_eq!(untoggled.live_tab_id, Some(9));
        let stored_without_favorite: serde_json::Value = read_json(&path).unwrap();
        assert!(stored_without_favorite.get("favorite").is_none());
        assert_eq!(stored_without_favorite, before);
    }

    #[test]
    fn session_turn_persists_zero_reset_watermark_before_terminal_completion() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut record = InteractiveSessionRecord::new(
            InteractiveHarness::Codex,
            "Reset-only follow-up".to_owned(),
            root.clone(),
            None,
            Vec::new(),
            Vec::new(),
            7,
        );
        let turn_index = record.push_pending_turn(Some("gpt-6-astra".to_owned()), None);
        record.mark_turn_running(Some(turn_index), 42);
        let reset = RequestUsageRecord {
            thread_id: Some("thread-1".to_owned()),
            turn_id: Some("turn-2".to_owned()),
            cache_write_input_tokens: Some(0),
            cumulative_watermark: Some(crate::artifacts::RequestUsageWatermark {
                cache_write_input_tokens: Some(0),
                ..crate::artifacts::RequestUsageWatermark::default()
            }),
            incomplete_reasons: vec!["cumulative_counter_reset".to_owned()],
            ..RequestUsageRecord::default()
        };
        record.update_turn_usage(
            Some(turn_index),
            StepUsageMetrics::default(),
            vec![reset.clone()],
        );
        save_interactive_session(&root, &record).unwrap();
        let loaded: InteractiveSessionRecord =
            read_json(interactive_session_metadata_path(&root, record.id)).unwrap();

        assert_eq!(
            loaded.turns[0].status,
            InteractiveSessionTurnStatus::Running
        );
        assert!(loaded.turns[0].usage.is_empty());
        assert_eq!(loaded.turns[0].request_usage, vec![reset]);
    }

    #[test]
    fn session_turn_records_round_trip() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut record = InteractiveSessionRecord::new(
            InteractiveHarness::Codex,
            "Multi-turn Codex".to_owned(),
            root.clone(),
            None,
            Vec::new(),
            Vec::new(),
            7,
        );
        let turn_index = record.push_pending_turn(Some("gpt-5.3-codex".to_owned()), None);
        record.mark_turn_running(Some(turn_index), 42);
        record.update_turn_usage(
            Some(turn_index),
            StepUsageMetrics {
                tokens_read: 1_000,
                tokens_cached: 100,
                tokens_written: 50,
                ..StepUsageMetrics::default()
            },
            Vec::new(),
        );
        record.mark_turn_terminal(Some(turn_index), InteractiveSessionTurnStatus::Completed);
        record.mark_terminal(InteractiveSessionStatus::Completed);
        let session_id = record.id;

        save_interactive_session(&root, &record).unwrap();
        let loaded: InteractiveSessionRecord =
            read_json(interactive_session_metadata_path(&root, session_id)).unwrap();

        assert_eq!(loaded.turns.len(), 1);
        let turn = &loaded.turns[0];
        assert_eq!(turn.index, 1);
        assert_eq!(turn.status, InteractiveSessionTurnStatus::Completed);
        assert_eq!(turn.turn_generation, Some(42));
        assert_eq!(turn.requested_model.as_deref(), Some("gpt-5.3-codex"));
        assert!(turn.started_at.is_some());
        assert!(turn.completed_at.is_some());
        assert_eq!(turn.usage.tokens_read, 1_000);
        assert_eq!(turn.usage.tokens_cached, 100);
        assert_eq!(turn.usage.tokens_written, 50);

        let mut legacy_value = serde_json::to_value(&loaded).unwrap();
        legacy_value["turns"][0]
            .as_object_mut()
            .unwrap()
            .remove("request_usage");
        let legacy: InteractiveSessionRecord = serde_json::from_value(legacy_value).unwrap();
        assert!(legacy.turns[0].request_usage.is_empty());

        let terminal = InteractiveSessionTerminalResult::successful(
            session_id,
            turn_index,
            42,
            Some("gpt-5.3-codex".to_owned()),
            OffsetDateTime::now_utc(),
            turn.usage,
            Vec::new(),
        );
        let mut legacy_terminal_value = serde_json::to_value(&terminal).unwrap();
        legacy_terminal_value
            .as_object_mut()
            .unwrap()
            .remove("request_usage");
        let legacy_terminal: InteractiveSessionTerminalResult =
            serde_json::from_value(legacy_terminal_value).unwrap();
        assert!(legacy_terminal.request_usage.is_empty());
        assert_eq!(legacy_terminal.effective_effort, None);
        assert_eq!(legacy.turns[0].requested_effort, None);
    }

    #[test]
    fn interrupted_turn_keeps_latest_request_snapshot_without_duplicates() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut record = InteractiveSessionRecord::new(
            InteractiveHarness::Codex,
            "Interrupted".to_owned(),
            root,
            None,
            Vec::new(),
            Vec::new(),
            7,
        );
        let turn_index = record.push_pending_turn(Some("gpt-6-astra".to_owned()), None);
        record.mark_turn_running(Some(turn_index), 1);
        let request_usage = vec![RequestUsageRecord {
            thread_id: Some("thread-1".to_owned()),
            turn_id: Some("turn-1".to_owned()),
            input_tokens: 1_000,
            output_tokens: 100,
            cached_input_tokens: 200,
            cache_write_input_tokens: Some(0),
            model: Some("gpt-6-astra".to_owned()),
            service_tier: Some("standard".to_owned()),
            ..RequestUsageRecord::default()
        }];
        let usage = request_usage[0].usage();

        record.update_turn_usage(Some(turn_index), usage, request_usage.clone());
        record.update_turn_usage(Some(turn_index), usage, request_usage.clone());
        record.mark_terminal(InteractiveSessionStatus::Killed);

        assert_eq!(record.turns[0].usage, usage);
        assert_eq!(record.turns[0].request_usage, request_usage);
    }

    #[test]
    fn copy_reply_marker_is_strict() {
        for value in [
            serde_json::json!({"kind":"empty","body":"invalid"}),
            serde_json::json!({"kind":"message","source":{"type":"agent","path":"invalid"},"boundary":100,"bytes":1,"proposal":false,"digest":vec![0;32]}),
            serde_json::json!({"kind":"message","source":{"type":"agent"},"boundary":100,"bytes":1,"proposal":false,"digest":[1]}),
        ] {
            assert!(serde_json::from_value::<ReplyMarker>(value).is_err());
        }
    }

    #[test]
    fn startup_recovery_applies_only_matching_terminal_results() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let completed_at = OffsetDateTime::UNIX_EPOCH + time::Duration::hours(2);
        let usage = StepUsageMetrics {
            tokens_read: 2_000,
            tokens_cached: 400,
            tokens_written: 250,
            ..StepUsageMetrics::default()
        };
        let request_usage = vec![RequestUsageRecord {
            thread_id: Some("thread-1".to_owned()),
            turn_id: Some("turn-1".to_owned()),
            input_tokens: 2_000,
            output_tokens: 250,
            cached_input_tokens: 400,
            cache_write_input_tokens: Some(0),
            model: Some("gpt-6-astra".to_owned()),
            service_tier: Some("standard".to_owned()),
            ..RequestUsageRecord::default()
        }];

        let mut matching = InteractiveSessionRecord::new(
            InteractiveHarness::Codex,
            "Matching".to_owned(),
            root.clone(),
            None,
            Vec::new(),
            Vec::new(),
            11,
        );
        let matching_turn = matching.push_pending_turn(Some("gpt-5.3-codex".to_owned()), None);
        matching.turns[0].acp_launch = Some(InteractiveLaunchOptions {
            opencode_approval: None,
            permissions: None,
            agent_selection: None,
            provider_command: false,
            text_files: vec![],
            review: None,
            compact: false,
            selections: Some(Default::default()),
            native_thread: Some("thread-1".into()),
            display_prompt: None,
            submitted: Some(false),
            prompt: "latest".into(),
            skill: None,
            preset: Default::default(),
            harness_options: Default::default(),
            image_attachments: vec![],
        });
        matching.mark_turn_running(Some(matching_turn), 7);
        let explanation = crate::tui::explain::sample_usage(matching_turn, completed_at);
        explanation.publish(&mut matching.turns[0].explanation_usage);
        save_interactive_session(&root, &matching).unwrap();
        let mut checkpoint = InteractiveSessionTerminalResult::successful(
            matching.id,
            matching_turn,
            7,
            Some("gpt-5.3-codex".to_owned()),
            completed_at,
            usage,
            request_usage.clone(),
        );
        checkpoint.reply = Some(ReplyMarker::Message {
            boundary: 123,
            source: ReplySource::Assistant {
                key: "opaque".into(),
                revision: 2,
            },
            bytes: 12,
            digest: [4; 32],
            proposal: false,
        });
        checkpoint.requested_effort = Some("medium".into());
        checkpoint.effective_effort = Some("high".into());
        save_interactive_session_terminal_result(&root, matching.harness, &checkpoint).unwrap();

        let mut mismatched = InteractiveSessionRecord::new(
            InteractiveHarness::Codex,
            "Mismatched".to_owned(),
            root.clone(),
            None,
            Vec::new(),
            Vec::new(),
            12,
        );
        let mismatched_turn = mismatched.push_pending_turn(Some("gpt-5.3-codex".to_owned()), None);
        mismatched.mark_turn_running(Some(mismatched_turn), 9);
        save_interactive_session(&root, &mismatched).unwrap();
        save_interactive_session_terminal_result(
            &root,
            mismatched.harness,
            &InteractiveSessionTerminalResult::successful(
                mismatched.id,
                mismatched_turn,
                8,
                Some("gpt-5.3-codex".to_owned()),
                completed_at,
                usage,
                Vec::new(),
            ),
        )
        .unwrap();

        let mut interrupted = InteractiveSessionRecord::new(
            InteractiveHarness::Antigravity,
            "Interrupted".to_owned(),
            root.clone(),
            None,
            Vec::new(),
            Vec::new(),
            13,
        );
        interrupted.push_running_turn(Some("gemini-3.1-pro-high".to_owned()), None);
        save_interactive_session(&root, &interrupted).unwrap();

        let terminal_statuses = [
            InteractiveSessionStatus::Completed,
            InteractiveSessionStatus::Failed,
            InteractiveSessionStatus::Killed,
        ];
        let mut terminal_ids = Vec::new();
        for status in terminal_statuses {
            let mut terminal = InteractiveSessionRecord::new(
                InteractiveHarness::Codex,
                format!("{status:?}"),
                root.clone(),
                None,
                Vec::new(),
                Vec::new(),
                14,
            );
            let turn = terminal.push_pending_turn(Some("gpt-5.3-codex".to_owned()), None);
            terminal.mark_turn_running(Some(turn), 10);
            terminal.mark_terminal(status);
            save_interactive_session(&root, &terminal).unwrap();
            terminal_ids.push((terminal.id, status));
        }

        assert_eq!(
            recover_running_interactive_sessions_on_startup(&root).unwrap(),
            3
        );

        let recovered_matching: InteractiveSessionRecord =
            read_json(interactive_session_metadata_path(&root, matching.id)).unwrap();
        assert_eq!(
            recovered_matching.status,
            InteractiveSessionStatus::Completed
        );
        assert_eq!(recovered_matching.completed_at, Some(completed_at));
        assert_eq!(recovered_matching.live_tab_id, None);
        assert_eq!(
            recovered_matching.turns[0].status,
            InteractiveSessionTurnStatus::Completed
        );
        assert_eq!(recovered_matching.last_replay().unwrap().prompt, "latest");
        assert_eq!(recovered_matching.turns[0].reply, checkpoint.reply);
        assert_eq!(recovered_matching.turns[0].usage, usage);
        assert_eq!(
            recovered_matching.turns[0].requested_effort.as_deref(),
            Some("medium")
        );
        assert_eq!(
            recovered_matching.turns[0].effective_effort.as_deref(),
            Some("high")
        );
        assert_eq!(recovered_matching.turns[0].request_usage, request_usage);
        let explanations = &recovered_matching.turns[0].explanation_usage;
        assert_eq!(explanations.len(), 1);
        assert_eq!(explanations[0].request_id, explanation.request_id);

        for session_id in [mismatched.id, interrupted.id] {
            let recovered: InteractiveSessionRecord =
                read_json(interactive_session_metadata_path(&root, session_id)).unwrap();
            assert_eq!(recovered.status, InteractiveSessionStatus::Killed);
            assert_eq!(recovered.live_tab_id, None);
        }
        for (session_id, status) in terminal_ids {
            let recovered: InteractiveSessionRecord =
                read_json(interactive_session_metadata_path(&root, session_id)).unwrap();
            assert_eq!(recovered.status, status);
        }
    }

    #[test]
    fn unsupported_interactive_records_block_recovery_and_cleanup_in_place() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut record = InteractiveSessionRecord::new(
            InteractiveHarness::Antigravity,
            "Chat".into(),
            root.clone(),
            None,
            vec![],
            vec![],
            1,
        );
        record.acp = Some(true);
        let path = interactive_session_metadata_path(&root, record.id);
        let mut value = serde_json::to_value(&record).unwrap();
        value.as_object_mut().unwrap().remove("acp");
        crate::artifacts::write_json(&path, &value).unwrap();
        let bytes = fs::read(&path).unwrap();
        assert!(load_interactive_sessions(&root).unwrap().is_empty());
        assert_eq!(
            recover_running_interactive_sessions_on_startup(&root).unwrap(),
            0
        );
        assert!(cleanup_interactive_session(&root, record.id).is_err());
        assert!(save_interactive_session(&root, &record).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);

        crate::artifacts::write_json(&path, &record).unwrap();
        let bytes = fs::read(&path).unwrap();
        let result = InteractiveSessionTerminalResult::successful(
            record.id,
            1,
            1,
            None,
            OffsetDateTime::UNIX_EPOCH,
            StepUsageMetrics::default(),
            vec![],
        );
        let terminal = interactive_session_terminal_result_path(&root, record.id);
        let mut value = serde_json::to_value(&result).unwrap();
        value["format_version"] = serde_json::json!(0);
        crate::artifacts::write_json(&terminal, &value).unwrap();
        let original = fs::read(&terminal).unwrap();
        assert_eq!(
            recover_running_interactive_sessions_on_startup(&root).unwrap(),
            0
        );
        assert!(cleanup_interactive_session(&root, record.id).is_err());
        assert!(save_interactive_session_terminal_result(&root, record.harness, &result).is_err());
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.open_interactive_session_card(record.id);
        assert!(app.focused_chat().is_none());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::read(&terminal).unwrap(), original);
    }

    #[test]
    fn passive_tui_startup_does_not_classify_owner_session_as_stale() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let owner = TuiApp::new(root.clone()).unwrap();
        assert!(owner.owns_workspace());

        let transcript = interactive_transcript_dir(&root).join("owner.md");
        fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        fs::write(&transcript, "owned transcript").unwrap();
        let mut record = InteractiveSessionRecord::new(
            InteractiveHarness::Antigravity,
            "Owned live session".to_owned(),
            root.clone(),
            Some(transcript.clone()),
            Vec::new(),
            Vec::new(),
            17,
        );
        record.acp = Some(true);
        let turn_index = record.push_pending_turn(Some("gpt-5.3-codex".to_owned()), None);
        record.mark_turn_running(Some(turn_index), 3);
        save_interactive_session(&root, &record).unwrap();

        let mut passive = TuiApp::new(root.clone()).unwrap();
        assert!(!passive.owns_workspace());
        passive.interactive_sessions = load_interactive_sessions(&root).unwrap();
        passive.open_interactive_session_card(record.id);
        assert!(
            matches!(passive.active_pane_tab().map(|t| &t.kind), Some(MainTabKind::File(tab)) if tab.path == transcript)
        );
        let persisted: InteractiveSessionRecord =
            read_json(interactive_session_metadata_path(&root, record.id)).unwrap();
        assert_eq!(persisted.live_tab_id, Some(17));
        assert_eq!(persisted.status, InteractiveSessionStatus::Running);
    }

    #[test]
    fn acp_reopen_recovers_recent_history_and_keeps_the_launch_that_failed() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        let dir = forgra_root(&root).join(super::super::codex_session::CODEX_SESSION_LOG_DIR);
        fs::create_dir_all(&dir).unwrap();
        let transcript = dir.join("chat.md");
        let encode = |body: &str| {
            crate::artifacts::encode_transcript_event(&crate::artifacts::TranscriptEvent::agent(
                body,
            ))
            .unwrap()
        };
        let history = encode("omitted early turn")
            + &encode(&"x".repeat(tasks::SAVED_TASK_REPLAY_SIZE_LIMIT as usize + 1))
            + &encode("recent answer")
            + "<!-- forgra:transcript-v3 {";
        fs::write(&transcript, history).unwrap();
        let mut record = InteractiveSessionRecord::new(
            InteractiveHarness::Antigravity,
            "saved chat".into(),
            root.clone(),
            Some(transcript),
            vec![dir.join("chat.jsonl")],
            vec![],
            11,
        );
        record.acp = Some(true);
        record.composer_settings = Some((
            InteractivePreset::Default,
            HarnessOptions {
                model: Some("selected".into()),
                effort: Some("high".into()),
                ..Default::default()
            },
        ));
        let launch = InteractiveLaunchOptions {
            opencode_approval: None,
            permissions: None,
            agent_selection: None,
            provider_command: false,
            text_files: vec![],
            review: None,
            compact: false,
            selections: None,
            native_thread: None,
            display_prompt: None,
            submitted: None,
            prompt: "old prompt".into(),
            skill: None,
            preset: Default::default(),
            harness_options: Default::default(),
            image_attachments: vec![],
        };
        let first = record.push_pending_turn(None, None);
        record.turns.last_mut().unwrap().acp_launch = Some(launch.clone());
        record.mark_turn_running(Some(first), 1);
        record.mark_terminal(InteractiveSessionStatus::Completed);
        save_interactive_session(&root, &record).unwrap();
        app.interactive_sessions = load_interactive_sessions(&root).unwrap();
        app.open_interactive_session_card(record.id);
        let tab_id = app.active_pane_tab_id().unwrap();
        let index = app.tab_index_by_id(tab_id).unwrap();
        let MainTabKind::CodexSession(tab) = &mut app.tabs[index].kind else {
            panic!("ACP chat did not reopen");
        };
        assert_eq!(tab.acp_edits.model.as_deref(), Some("selected"));
        assert_eq!(tab.acp_edits.effort.as_deref(), Some("high"));
        assert_eq!(tab.title, "Antigravity");
        assert!(
            tab.semantic_transcript
                .iter()
                .any(|e| e.body().contains("recent answer"))
        );
        assert!(
            !tab.semantic_transcript
                .iter()
                .any(|e| e.body().contains("omitted early turn"))
        );
        let notice = tab.semantic_transcript[0].body();
        assert!(notice.contains("truncated"), "{notice}");
        assert!(
            notice.contains(tasks::TRANSCRIPT_RECORD_OMISSION_WARNING),
            "{notice}"
        );
        tab.active_turn_generation = Some(2);
        tab.active_turn_index = Some(first + 1);
        for prompt in ["failed follow-up", "queued follow-up"] {
            app.add_interactive_session_pending_turn(
                record.id,
                None,
                None,
                None,
                Some(InteractiveLaunchOptions {
                    opencode_approval: None,
                    permissions: None,
                    agent_selection: None,
                    provider_command: false,
                    text_files: vec![],
                    review: None,
                    compact: false,
                    selections: None,
                    native_thread: None,
                    display_prompt: None,
                    submitted: None,
                    prompt: prompt.into(),
                    ..launch.clone()
                }),
                false,
            )
            .unwrap();
        }
        let (persisted, mut receipt) = tokio::sync::oneshot::channel();
        app.handle_codex_session_event(tab_id, CodexSessionEvent::AcpLaunchStarted(persisted));
        receipt.try_recv().unwrap().unwrap();
        let saved =
            read_interactive_session(&interactive_session_metadata_path(&root, record.id)).unwrap();
        assert_eq!(saved.turns[1].turn_generation, Some(2));
        app.handle_codex_session_event(
            tab_id,
            CodexSessionEvent::Failed {
                error: "missing provider session".into(),
            },
        );
        let saved: InteractiveSessionRecord =
            read_json(interactive_session_metadata_path(&root, record.id)).unwrap();
        let failed = saved.turns.last().unwrap();
        assert_eq!(failed.status, InteractiveSessionTurnStatus::Failed);
        assert!(saved.last_replay().is_none());
        let mut ambiguous = saved.clone();
        ambiguous.turns.last_mut().unwrap().status = InteractiveSessionTurnStatus::Completed;
        assert!(ambiguous.last_replay().is_none());
        assert_eq!(
            failed.acp_launch.as_ref().unwrap().prompt,
            "failed follow-up"
        );
    }

    #[test]
    fn stale_dashboard_projection_cannot_replace_terminal_usage() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        let stale_generation = app.task_dashboard_projection.begin_refresh().unwrap();
        assert_eq!(
            stale_generation,
            app.task_dashboard_projection.published_generation()
        );
        let stale_snapshot = TaskDashboardSnapshot::default();
        let mut record = InteractiveSessionRecord::new(
            InteractiveHarness::Codex,
            "Projection race".to_owned(),
            root,
            None,
            Vec::new(),
            Vec::new(),
            21,
        );
        let turn_index = record.push_pending_turn(Some("gpt-5.3-codex".to_owned()), None);
        record.mark_turn_running(Some(turn_index), 5);
        let session_id = record.id;
        app.add_interactive_session(record).unwrap();

        let usage = StepUsageMetrics {
            tokens_read: 4_000,
            tokens_cached: 1_000,
            tokens_written: 500,
            ..StepUsageMetrics::default()
        };
        assert!(
            app.mark_interactive_session_turn_finished(
                InteractiveSessionTerminalResult::successful(
                    session_id,
                    turn_index,
                    5,
                    Some("gpt-5.3-codex".to_owned()),
                    OffsetDateTime::now_utc(),
                    usage,
                    Vec::new(),
                ),
                None,
            )
            .unwrap()
        );
        app.handle_projection_message(
            TuiProjectionMessage::TaskDashboard {
                generation: stale_generation,
                result: Ok(Box::new(stale_snapshot)),
            },
            None,
        );
        let current_generation = app.task_dashboard_projection.begin_refresh().unwrap();
        let fresh_snapshot = TaskDashboardSnapshot {
            interactive_sessions: load_interactive_sessions(&app.state_dir).unwrap(),
            ..TaskDashboardSnapshot::default()
        };
        app.handle_projection_message(
            TuiProjectionMessage::TaskDashboard {
                generation: current_generation,
                result: Ok(Box::new(fresh_snapshot)),
            },
            None,
        );

        let current = app
            .interactive_sessions
            .iter()
            .find(|record| record.id == session_id)
            .unwrap();
        assert_eq!(current.status, InteractiveSessionStatus::Completed);
        assert_eq!(current.turns[0].usage, usage);
        assert_eq!(current.live_tab_id, Some(21));
        let persisted: InteractiveSessionRecord = read_json(interactive_session_metadata_path(
            &app.state_dir,
            session_id,
        ))
        .unwrap();
        assert_eq!(persisted.status, InteractiveSessionStatus::Completed);
        assert_eq!(persisted.turns[0].usage, usage);
    }

    #[test]
    fn non_codex_session_single_turn_closes_with_session() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut record = InteractiveSessionRecord::new(
            InteractiveHarness::Antigravity,
            "Antigravity session".to_owned(),
            root.clone(),
            None,
            Vec::new(),
            Vec::new(),
            7,
        );
        record.push_running_turn(Some("gemini-3.1-pro-high".to_owned()), None);

        record.mark_terminal(InteractiveSessionStatus::Completed);

        assert_eq!(record.turns.len(), 1);
        assert_eq!(record.turns[0].index, 1);
        assert_eq!(
            record.turns[0].status,
            InteractiveSessionTurnStatus::Completed
        );
        assert_eq!(
            record.turns[0].requested_model.as_deref(),
            Some("gemini-3.1-pro-high")
        );
        assert!(record.turns[0].started_at.is_some());
        assert!(record.turns[0].completed_at.is_some());
    }

    #[test]
    fn cleanup_interactive_session_ignores_artifact_paths_outside_allowed_roots() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let outside_transcript = root.join("outside-transcript.log");
        let outside_log = root.join("outside-log.jsonl");
        let outside_attachment = root.join("outside-image.png");
        fs::write(&outside_transcript, "outside transcript").unwrap();
        fs::write(&outside_log, "outside log").unwrap();
        fs::write(&outside_attachment, [9_u8]).unwrap();

        let safe_log = forgra_root(&root)
            .join(super::super::codex_session::CODEX_SESSION_LOG_DIR)
            .join("safe.jsonl");
        let safe_attachment_dir = interactive_transcript_dir(&root)
            .join("attachments")
            .join("safe-session");
        let safe_attachment = safe_attachment_dir.join("image.png");
        fs::create_dir_all(safe_log.parent().unwrap()).unwrap();
        fs::create_dir_all(&safe_attachment_dir).unwrap();
        fs::write(&safe_log, "safe log").unwrap();
        fs::write(&safe_attachment, [1_u8, 2, 3]).unwrap();

        let mut record = InteractiveSessionRecord::new(
            InteractiveHarness::Codex,
            "Clean safely".to_owned(),
            root.clone(),
            Some(outside_transcript.clone()),
            vec![safe_log.clone(), outside_log.clone()],
            vec![
                HarnessImageAttachment {
                    name: "safe".to_owned(),
                    path: safe_attachment.clone(),
                    mime_type: "image/png".to_owned(),
                    width: 1,
                    height: 1,
                    size_bytes: 3,
                },
                HarnessImageAttachment {
                    name: "outside".to_owned(),
                    path: outside_attachment.clone(),
                    mime_type: "image/png".to_owned(),
                    width: 1,
                    height: 1,
                    size_bytes: 1,
                },
            ],
            7,
        );
        record.mark_terminal(InteractiveSessionStatus::Completed);
        let session_id = record.id;
        save_interactive_session(&root, &record).unwrap();

        cleanup_interactive_session(&root, session_id).unwrap();

        assert!(outside_transcript.exists());
        assert!(outside_log.exists());
        assert!(outside_attachment.exists());
        assert!(!safe_log.exists());
        assert!(!safe_attachment.exists());
        assert!(!interactive_session_metadata_path(&root, session_id).exists());
    }

    #[test]
    fn killed_session_status_survives_late_terminal_updates() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.onboarding = None;
        let record = InteractiveSessionRecord::new(
            InteractiveHarness::Antigravity,
            "Killed session".to_owned(),
            root,
            None,
            Vec::new(),
            Vec::new(),
            7,
        );
        let session_id = record.id;
        app.add_interactive_session(record).unwrap();
        app.mark_interactive_session_killed(session_id);

        app.mark_interactive_session_failed(session_id);
        assert_eq!(
            app.interactive_sessions
                .iter()
                .find(|record| record.id == session_id)
                .unwrap()
                .status,
            InteractiveSessionStatus::Killed
        );

        app.mark_interactive_session_completed(session_id);
        assert_eq!(
            app.interactive_sessions
                .iter()
                .find(|record| record.id == session_id)
                .unwrap()
                .status,
            InteractiveSessionStatus::Killed
        );
        let loaded: InteractiveSessionRecord = read_json(interactive_session_metadata_path(
            &app.state_dir,
            session_id,
        ))
        .unwrap();
        assert_eq!(loaded.status, InteractiveSessionStatus::Killed);
    }

    fn usage_session(harness: InteractiveHarness, root: &Utf8PathBuf) -> InteractiveSessionRecord {
        InteractiveSessionRecord::new(
            harness,
            "Session".into(),
            root.clone(),
            None,
            Vec::new(),
            Vec::new(),
            1,
        )
    }

    fn push_usage_turn(
        record: &mut InteractiveSessionRecord,
        status: InteractiveSessionTurnStatus,
        requested_model: Option<&str>,
        requested_service_tier: Option<&str>,
        usage: StepUsageMetrics,
        request_usage: Vec<RequestUsageRecord>,
    ) {
        let index = record.push_pending_turn(
            requested_model.map(str::to_owned),
            requested_service_tier.map(str::to_owned),
        );
        let turn = record
            .turns
            .iter_mut()
            .find(|turn| turn.index == index)
            .unwrap();
        turn.status = status;
        turn.usage = usage;
        turn.request_usage = request_usage;
    }

    fn codex_request(model: &str, tier: &str, input: u64, output: u64) -> RequestUsageRecord {
        RequestUsageRecord {
            provider: Some("openai".into()),
            model: Some(model.into()),
            service_tier: Some(tier.into()),
            input_tokens: input,
            output_tokens: output,
            cache_write_input_tokens: Some(0),
            ..RequestUsageRecord::default()
        }
    }

    fn reported_usd_request(usd: f64) -> RequestUsageRecord {
        RequestUsageRecord {
            provider: Some("openai".into()),
            model: Some("future-model".into()),
            reported_turn_usd: serde_json::Number::from_f64(usd),
            ..RequestUsageRecord::default()
        }
    }

    fn tokens(read: u64, written: u64, cached: u64) -> StepUsageMetrics {
        StepUsageMetrics {
            tokens_read: read,
            tokens_written: written,
            tokens_cached: cached,
            ..StepUsageMetrics::default()
        }
    }

    #[test]
    fn interactive_session_usage_sums_completed_and_running_turns_and_skips_pending() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut record = usage_session(InteractiveHarness::Codex, &root);
        push_usage_turn(
            &mut record,
            InteractiveSessionTurnStatus::Completed,
            Some("gpt-6-astra"),
            Some("standard"),
            tokens(100_000, 0, 0),
            vec![codex_request("gpt-6-astra", "standard", 100_000, 0)],
        );
        push_usage_turn(
            &mut record,
            InteractiveSessionTurnStatus::Running,
            Some("gpt-6.3-astra"),
            Some("priority"),
            tokens(100_000, 0, 0),
            vec![codex_request("gpt-6.3-astra", "priority", 100_000, 0)],
        );
        push_usage_turn(
            &mut record,
            InteractiveSessionTurnStatus::Completed,
            Some("gpt-6-astra"),
            Some("standard"),
            StepUsageMetrics::default(),
            Vec::new(),
        );
        push_usage_turn(
            &mut record,
            InteractiveSessionTurnStatus::Pending,
            Some("gpt-6-astra"),
            Some("standard"),
            tokens(999_000, 100, 200),
            vec![codex_request("gpt-6-astra", "standard", 999_000, 0)],
        );

        let usage = interactive_session_usage(&record, PricingPeriod::Verified);
        assert_eq!(usage.tokens.tokens_read, 200_000);
        assert_eq!(usage.tokens.tokens_written, 0);
        assert_eq!(usage.tokens.tokens_cached, 0);
        let amount = usage.cost.amount().expect("priced session");
        assert!((amount - 2.6).abs() < 0.000_001, "{amount}");
        assert_eq!(usage.cost.text().as_deref(), Some("$2.60"));
        assert!(!usage.cost.is_partial());
        assert!(!usage.cost.is_incomplete());
        assert_eq!(
            crate::tui::task_cost::transcript_usage_text(usage.tokens, &usage.cost, 100).as_deref(),
            Some("$2.60 · 200.0k in")
        );
    }

    #[test]
    fn interactive_session_usage_keeps_failed_stopped_and_request_fallback_markers() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut record = usage_session(InteractiveHarness::Codex, &root);
        push_usage_turn(
            &mut record,
            InteractiveSessionTurnStatus::Killed,
            Some("gpt-6-astra"),
            Some("standard"),
            StepUsageMetrics::default(),
            vec![codex_request("gpt-6-astra", "standard", 100_000, 0)],
        );
        push_usage_turn(
            &mut record,
            InteractiveSessionTurnStatus::Failed,
            Some("gpt-6-astra"),
            Some("standard"),
            StepUsageMetrics::default(),
            vec![
                codex_request("gpt-6-astra", "standard", 100_000, 0),
                codex_request("future-model", "standard", 50_000, 0),
            ],
        );
        push_usage_turn(
            &mut record,
            InteractiveSessionTurnStatus::Failed,
            Some("gpt-6-astra"),
            Some("standard"),
            tokens(100_000, 0, 0),
            Vec::new(),
        );

        let usage = interactive_session_usage(&record, PricingPeriod::Verified);
        assert_eq!(usage.tokens.tokens_read, 350_000);
        assert_eq!(usage.cost.text().as_deref(), Some("~$3.00+"));
        assert!(usage.cost.is_partial());
        assert!(usage.cost.is_incomplete());
        assert_eq!(
            crate::tui::task_cost::transcript_usage_text(usage.tokens, &usage.cost, 100).as_deref(),
            Some("~$3.00+ · 350.0k in")
        );
    }

    #[test]
    fn interactive_session_usage_folds_models_and_explanations() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut record = usage_session(InteractiveHarness::Codex, &root);
        push_usage_turn(
            &mut record,
            InteractiveSessionTurnStatus::Completed,
            Some("gpt-6-astra"),
            Some("standard"),
            tokens(100_000, 0, 0),
            vec![
                codex_request("gpt-6-astra", "standard", 100_000, 0),
                reported_usd_request(0.50),
            ],
        );
        push_usage_turn(
            &mut record,
            InteractiveSessionTurnStatus::Completed,
            Some("gpt-6.3-astra"),
            Some("priority"),
            tokens(100_000, 0, 0),
            vec![codex_request("gpt-6.3-astra", "priority", 100_000, 0)],
        );
        record.turns.last_mut().unwrap().explanation_usage.push(
            crate::artifacts::ExplanationUsage {
                request_id: Uuid::new_v4(),
                evidence: None,
                origin_index: 2,
                provider: Some("openai".into()),
                model_requested: true,
                started_at: OffsetDateTime::UNIX_EPOCH,
                updated_at: OffsetDateTime::UNIX_EPOCH,
                harness: HarnessKind::Codex,
                model: Some("gpt-6-astra".into()),
                service_tier: Some("standard".into()),
                usage: tokens(10_000, 0, 0),
                request_usage: vec![codex_request("gpt-6-astra", "standard", 10_000, 0)],
            },
        );

        let usage = interactive_session_usage(&record, PricingPeriod::Verified);
        assert_eq!(usage.tokens.tokens_read, 210_000);
        let amount = usage.cost.amount().expect("priced session");
        assert!((amount - 3.2).abs() < 0.000_001, "{amount}");
        assert_eq!(usage.cost.text().as_deref(), Some("$3.20"));
        assert!(!usage.cost.catalog_estimated);
        assert!(!usage.cost.text_estimated);
        assert!(!usage.cost.is_partial());
        assert!(!usage.cost.is_incomplete());
        assert_eq!(
            crate::tui::task_cost::transcript_usage_text(usage.tokens, &usage.cost, 100).as_deref(),
            Some("$3.20 · 210.0k in")
        );
    }

    #[test]
    fn interactive_session_usage_covers_ask_unpriced_and_empty_records() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();

        let empty = usage_session(InteractiveHarness::Codex, &root);
        let empty_usage = interactive_session_usage(&empty, PricingPeriod::Verified);
        assert_eq!(empty_usage.tokens.tokens_read, 0);
        assert_eq!(empty_usage.cost.amount(), None);
        assert_eq!(
            crate::tui::task_cost::transcript_usage_text(
                empty_usage.tokens,
                &empty_usage.cost,
                100
            ),
            None
        );

        let mut pending_only = usage_session(InteractiveHarness::Antigravity, &root);
        push_usage_turn(
            &mut pending_only,
            InteractiveSessionTurnStatus::Pending,
            Some("gpt-6-astra"),
            Some("standard"),
            tokens(100, 10, 0),
            Vec::new(),
        );
        let pending_usage = interactive_session_usage(&pending_only, PricingPeriod::Verified);
        assert_eq!(pending_usage.tokens.tokens_read, 0);
        assert_eq!(pending_usage.cost.amount(), None);
        assert_eq!(
            crate::tui::task_cost::transcript_usage_text(
                pending_usage.tokens,
                &pending_usage.cost,
                100
            ),
            None
        );

        let mut unpriced = usage_session(InteractiveHarness::OpenCode, &root);
        push_usage_turn(
            &mut unpriced,
            InteractiveSessionTurnStatus::Completed,
            Some("future-model"),
            Some("standard"),
            tokens(50_000, 0, 0),
            Vec::new(),
        );
        let unpriced_usage = interactive_session_usage(&unpriced, PricingPeriod::Verified);
        assert_eq!(unpriced_usage.tokens.tokens_read, 50_000);
        assert_eq!(unpriced_usage.cost.amount(), None);
        assert_eq!(unpriced_usage.cost.text(), None);
        assert_eq!(
            crate::tui::task_cost::transcript_usage_text(
                unpriced_usage.tokens,
                &unpriced_usage.cost,
                100
            )
            .as_deref(),
            Some("50.0k in")
        );

        let mut ask = usage_session(InteractiveHarness::Codex, &root);
        ask.ask = Some(AskSession {
            key: AskKey {
                task: Uuid::new_v4(),
                sequence: 1,
            },
            settings: HarnessOptions::default(),
            thread_id: Some("thread-ask".into()),
            first_turn: 0,
            launches: BTreeMap::new(),
            notices: BTreeMap::new(),
        });
        push_usage_turn(
            &mut ask,
            InteractiveSessionTurnStatus::Completed,
            Some("gpt-6-astra"),
            Some("standard"),
            tokens(100_000, 0, 0),
            vec![codex_request("gpt-6-astra", "standard", 100_000, 0)],
        );
        let ask_usage = interactive_session_usage(&ask, PricingPeriod::Verified);
        assert_eq!(ask_usage.tokens.tokens_read, 100_000);
        assert_eq!(ask_usage.cost.text().as_deref(), Some("$1.00"));
    }
}
