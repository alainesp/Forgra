use super::*;
use crate::artifacts::TranscriptEvent;
use Delivery::*;

pub(in crate::tui) const ACCEPTED_CORRECTION: &str = "AcceptedCorrection";

pub(super) fn codex_delivery(
    turn: &str,
    result: Option<&Value>,
    error: Option<&Value>,
) -> Delivery {
    Delivery::codex(turn, result, error)
}

impl CodexSessionTurnContext<'_> {
    pub(super) async fn delivery(&self, id: Uuid, status: Delivery) -> Result<()> {
        save_delivery(&self.app_tx, self.identity, id, status).await
    }
}

pub(super) async fn save_delivery(
    app_tx: &mpsc::UnboundedSender<TuiMessage>,
    identity: CodexSessionTurnIdentity,
    id: Uuid,
    status: Delivery,
) -> Result<()> {
    let (saved, rx) = tokio::sync::oneshot::channel();
    app_tx
        .send(codex_session_event_message(
            identity,
            CodexSessionEvent::Delivery {
                session: identity.session_id,
                id,
                status,
                saved,
            },
        ))
        .context("session closed")?;
    rx.await.context("steering update dropped")?
}

impl SteeringSubmission {
    pub(in crate::tui) fn label(&self) -> String {
        let status = match self.status {
            Pending | Dispatched => "Steering",
            Accepted => "Accepted",
            Queued => "Queued",
            Unconfirmed => "Unconfirmed",
            NotSent => "Not sent",
        };
        let images = self.launch.image_attachments.len();
        let suffix = if images == 0 {
            String::new()
        } else {
            format!(" [{images} image(s)]")
        };
        format!(
            "{status}{suffix} - {}",
            crate::log_redaction::redact_secrets(&self.original)
        )
    }
    pub(in crate::tui) fn event(&self) -> TranscriptEvent {
        steering_event(
            self.id,
            self.status,
            &self.original,
            self.launch.image_attachments.len(),
        )
    }
}

pub(super) fn steering_event(
    id: Uuid,
    status: Delivery,
    prompt: &str,
    image_count: usize,
) -> TranscriptEvent {
    let prompt = crate::log_redaction::redact_secrets(prompt);
    let content = prompt_with_images(&prompt, image_count);
    let (name, body) = match status {
        Pending | Dispatched => ("Steering", format!("Steering - {content}")),
        Accepted => (ACCEPTED_CORRECTION, content),
        Queued => ("Queued", format!("Queued - {content}")),
        Unconfirmed => ("Unconfirmed", format!("Unconfirmed - {content}")),
        NotSent => ("Not sent", format!("Not sent - {content}")),
    };
    TranscriptEvent::tool_output(Some("forgra/steer".into()), Some(name.into()), body)
        .with_item_id(Some(id.to_string()))
}

pub(in crate::tui) fn refresh(tab: &mut CodexSessionTab, items: &[SteeringSubmission]) {
    for item in items {
        let key = item.id.to_string();
        if let Some(event) = tab
            .semantic_transcript
            .iter_mut()
            .find(|e| matches!(e,TranscriptEvent::ToolOutput{item_id:Some(id),..} if id==&key))
        {
            *event = item.event();
        }
    }
    tab.semantic_transcript_version = tab.semantic_transcript_version.wrapping_add(1);
}

pub(super) fn same_policy(
    launch: &InteractiveLaunchOptions,
    active: &InteractiveLaunchOptions,
) -> bool {
    if let (Some(a), Some(b)) = (&launch.permissions, &active.permissions) {
        return a.same_effective_permissions(b);
    }
    launch.preset == active.preset
        && launch.harness_options.opencode_agent == active.harness_options.opencode_agent
        && codex_session_sandbox_mode(launch) == codex_session_sandbox_mode(active)
        && launch.harness_options.codex_approval_policy()
            == active.harness_options.codex_approval_policy()
}

impl TuiApp {
    pub(in crate::tui) fn can_steer_images(&self, launch: &InteractiveLaunchOptions) -> bool {
        let Some(tab) = self.focused_chat() else {
            return false;
        };
        // Muse and Copilot image follow-ups always queue as the next turn.
        if matches!(
            tab.harness,
            InteractiveHarness::Muse | InteractiveHarness::Copilot
        ) {
            return false;
        }
        let Some(active) = &tab.active_options else {
            return false;
        };
        tab.status.is_running()
            && tab.steer.is_some()
            && tab.pending_first_send.is_none()
            && tab.harness == self.composer.interactive_harness
            && launch.skill.is_none()
            && !launch.prompt.trim_start().starts_with('/')
            && same_policy(launch, active)
            && tab.acp_settings.as_ref().and_then(|session| session.images) != Some(false)
            && self
                .model_catalog
                .validate_image_input(
                    tab.harness.harness_kind(),
                    active
                        .harness_options
                        .model
                        .as_deref()
                        .or_else(|| tab.acp_settings.as_ref()?.current_value("model")),
                )
                .is_ok()
    }

    pub(in crate::tui) fn try_steering(
        &mut self,
        mut launch: InteractiveLaunchOptions,
    ) -> Result<bool> {
        let Some(tab) = self.focused_chat().filter(|t| {
            t.harness != InteractiveHarness::Claude
                && t.status.is_running()
                && !t.active_options.as_ref().is_some_and(|o| o.compact)
                && !t.is_draft
                && t.pending_first_send.is_none()
        }) else {
            return Ok(false);
        };
        if !launch.text_files.is_empty()
            || launch.skill.is_some()
            || launch.prompt.trim_start().starts_with('/')
            || tab.harness != self.composer.interactive_harness
        {
            return Ok(false);
        }
        let (Some(sender), Some(active)) = (tab.steer.clone(), tab.active_options.as_ref()) else {
            return Ok(false);
        };
        anyhow::ensure!(
            self.owns_workspace() && !tab.cancellation_token.is_cancelled(),
            "Session is stopping or read-only"
        );
        let session = tab.session_id;
        if let Some(key) = tab.ask {
            key.checkout(&self.state_dir, &tab.cwd)?;
            anyhow::ensure!(
                tab.ask_lock.is_some()
                    && key
                        .load(&self.state_dir)?
                        .is_some_and(|r| r.id == session && r.status.is_running()),
                "Ask session changed"
            );
            key.apply_approval(&self.state_dir, tab.harness, &mut launch.harness_options)?;
        } else if tab.harness.is_acp() {
            let session = tab.acp_settings.as_ref();
            let (model, effort) = session
                .map(|s| s.current_model_selection())
                .unwrap_or_default();
            let changed = session.is_some_and(|s| s.changes_model(tab.acp_edits.model.as_deref()));
            launch.harness_options.model = tab
                .acp_edits
                .model
                .clone()
                .or(model)
                .or_else(|| active.harness_options.model.clone());
            launch.harness_options.effort = tab.acp_edits.effort.clone().or_else(|| {
                if changed {
                    None
                } else {
                    effort.or_else(|| active.harness_options.effort.clone())
                }
            });
        }
        if !same_policy(&launch, active)
            || (!launch.image_attachments.is_empty() && !self.can_steer_images(&launch))
        {
            return Ok(false);
        }
        let tab_id = self.active_pane_tab_id().unwrap();
        let index = tab.active_turn_index;
        let generation = tab.turn_generation;
        let queued_before = tab.queued_turns.len();
        let id = Uuid::new_v4();
        let request = Steer {
            id,
            prompt: launch.prompt.clone(),
            images: launch.image_attachments.clone(),
        };
        self.drain_codex_session_output_buffer(tab_id);
        let position = self.focused_chat().unwrap().turn_body_bytes;
        let item = SteeringSubmission {
            id,
            status: Pending,
            launch,
            original: self.composer.prompt.clone(),
            position,
            fallback_turn: None,
            queued_before,
        };
        let update = self
            .update_interactive_session(session, |r| {
                if r.turns
                    .iter()
                    .any(|t| Some(t.index) == index && t.status.is_pending())
                {
                    r.mark_turn_running(index, generation);
                }
                let turn = r
                    .turns
                    .iter_mut()
                    .find(|t| t.turn_generation == Some(generation) && t.status.is_running())
                    .context("Missing active turn")?;
                turn.steering.push(item.clone());
                Ok::<_, anyhow::Error>(())
            })
            .context("Missing session")?;
        update.result?;
        update.persistence?;
        let tab = self.codex_session_tab_mut_by_id(tab_id).unwrap();
        append_codex_session_semantic_event(tab, item.event());
        tab.pending_fold_reveal = None;
        tab.follow_tail = true;
        // A closed receiver leaves Pending for the terminal event to resolve.
        let _ = sender.send(request);
        self.status_message = Some("Steering".into());
        Ok(true)
    }

    pub(super) fn record_delivery(
        &mut self,
        tab_id: u64,
        session: Uuid,
        id: Uuid,
        status: Delivery,
    ) -> Result<()> {
        let tab = self
            .codex_session_tab_mut_by_id(tab_id)
            .context("Session closed")?;
        anyhow::ensure!(
            session == tab.session_id && !tab.cancellation_token.is_cancelled(),
            "Session changed"
        );
        let generation = tab.turn_generation;
        let index = tab.active_turn_index;
        let update = self
            .update_interactive_session(session, |r| {
                // The fallback belongs to an earlier turn. Only the generation
                // launching its linked follow-up may acknowledge its dispatch.
                if let Some(item) = r
                    .turns
                    .iter_mut()
                    .flat_map(|t| &mut t.steering)
                    .find(|s| s.id == id && index.is_some() && s.fallback_turn == index)
                {
                    match (item.status, status) {
                        (Queued, Dispatched) => item.status = Dispatched,
                        (Dispatched, Queued | NotSent | Unconfirmed) => {
                            item.status = status;
                            item.fallback_turn = None;
                        }
                        _ => return None,
                    }
                    return Some(item.clone());
                }
                let item = r
                    .turns
                    .iter_mut()
                    .find(|t| t.turn_generation == Some(generation) && t.status.is_running())?
                    .steering
                    .iter_mut()
                    .find(|s| s.id == id)?;
                if !matches!(
                    (item.status, status),
                    (Pending, Dispatched | NotSent | Queued)
                        | (Dispatched, Accepted | Unconfirmed | Queued | NotSent)
                ) {
                    return None;
                }
                item.status = if item.launch.preset == InteractivePreset::Review && status == Queued
                {
                    NotSent
                } else {
                    status
                };
                Some(item.clone())
            })
            .context("Missing session")?;
        update.persistence?;
        let item = update.result.context("Stale steering result")?;
        refresh(self.codex_session_tab_mut_by_id(tab_id).unwrap(), &[item]);
        Ok(())
    }

    pub(super) fn resolve_steering(&mut self, tab_id: u64, session: Uuid) -> Result<()> {
        let tab = self.codex_session_tab_mut_by_id(tab_id).unwrap();
        let generation = tab.turn_generation;
        let mut queue = tab.queued_turns.clone();
        let Some(record) = self.interactive_sessions.iter().find(|r| r.id == session) else {
            return Ok(());
        };
        let Some(turn) = record
            .turns
            .iter()
            .find(|t| t.turn_generation == Some(generation) && !t.steering.is_empty())
        else {
            return Ok(());
        };
        let mut items = turn.steering.clone();
        let mut inserted = 0;
        for item in &mut items {
            match item.status {
                Dispatched => item.status = Unconfirmed,
                Pending | Queued if item.launch.preset == InteractivePreset::Review => {
                    item.status = NotSent
                }
                Pending | Queued => {
                    if !item.launch.image_attachments.is_empty()
                        && self
                            .model_catalog
                            .validate_image_input(
                                record.harness.harness_kind(),
                                item.launch.harness_options.model.as_deref(),
                            )
                            .is_err()
                    {
                        item.status = NotSent;
                        continue;
                    }
                    let options = catalog_interactive_launch_options_from_snapshot(
                        &record.cwd,
                        item.launch.clone(),
                        record.prompt_snapshot.clone(),
                    )?
                    .0;
                    queue.turns.insert(
                        (item.queued_before + inserted).min(queue.len()),
                        CodexQueuedTurn {
                            fallback: Some(item.id),
                            input: None,
                            options,
                            turn_index: None,
                            muse_intent: crate::muse::PromptIntent::Normal,
                        },
                    );
                    inserted += 1;
                    item.status = Queued;
                }
                _ => {}
            }
        }
        let update = self
            .update_interactive_session(session, |r| {
                let current = r
                    .turns
                    .iter_mut()
                    .find(|t| t.turn_generation == Some(generation))
                    .unwrap();
                if inserted == 0 {
                    current.steering = items.clone();
                    return;
                }
                // Rebuild only unstarted turns so Ask indices and the durable order agree.
                let mut old = std::collections::BTreeMap::new();
                r.turns.retain(|t| {
                    if !t.status.is_pending() {
                        return true;
                    }
                    let raw = match &mut r.ask {
                        Some(ask) => ask.launches.remove(&t.index),
                        None => t.acp_launch.clone(),
                    };
                    old.insert(t.index, (raw, t.implement_from_plan));
                    false
                });
                let mut fallbacks = items.iter_mut().filter(|s| s.status == Queued);
                for entry in &mut queue.turns {
                    let opt = &entry.options;
                    let (stored, implement_from_plan) = entry
                        .turn_index
                        .and_then(|index| old.remove(&index))
                        .unwrap_or((None, false));
                    let index = r.push_pending_turn_with_implement_from_plan(
                        opt.harness_options.model.clone(),
                        (r.harness == InteractiveHarness::Codex)
                            .then(|| codex_requested_service_tier_label(opt).into()),
                        implement_from_plan,
                    );
                    let turn = r.turns.last_mut().unwrap();
                    turn.requested_effort = requested_effort(r.harness, opt);
                    let raw = if entry.turn_index.is_some() {
                        stored
                    } else {
                        fallbacks.next().map(|s| {
                            s.fallback_turn = Some(index);
                            let mut launch = s.launch.clone();
                            launch.submitted = Some(false);
                            launch
                        })
                    };
                    if let Some(ask) = &mut r.ask {
                        ask.launches
                            .insert(index, raw.unwrap_or_else(|| opt.clone()));
                    } else {
                        turn.acp_launch = raw;
                    }
                    entry.turn_index = Some(index);
                }
                r.turns
                    .iter_mut()
                    .find(|t| t.turn_generation == Some(generation))
                    .unwrap()
                    .steering = items.clone();
            })
            .context("Missing session")?;
        update.persistence?;
        let tab = self.codex_session_tab_mut_by_id(tab_id).unwrap();
        refresh(tab, &items);
        tab.queued_turns = queue;
        Ok(())
    }
}

impl InteractiveSessionTurnRecord {
    // Count original body bytes (one unit for empty events) before live trimming.
    // Insert backwards so equal offsets retain their submission order.
    pub(in crate::tui) fn insert_steering_with(
        &self,
        events: &mut Vec<TranscriptEvent>,
        start: usize,
        render: impl Fn(&SteeringSubmission) -> Option<TranscriptEvent>,
    ) {
        self.insert_indexed_steering(events, start, &[], render);
    }

    pub(in crate::tui) fn section_steering(
        &self,
        before: usize,
        lengths: &[tasks::SteeringSpan],
        continues: bool,
    ) -> Self {
        let end = before + lengths.iter().map(|s| s.len).sum::<usize>();
        let mut turn = self.clone();
        turn.steering.retain_mut(|item| {
            if item.position < before || (continues && item.position >= end) {
                return false;
            }
            item.position -= before;
            true
        });
        turn
    }

    pub(in crate::tui) fn insert_indexed_steering(
        &self,
        events: &mut Vec<TranscriptEvent>,
        start: usize,
        lengths: &[tasks::SteeringSpan],
        render: impl Fn(&SteeringSubmission) -> Option<TranscriptEvent>,
    ) {
        // Resolve every offset against the original events. Splitting a body
        // for a later correction would invalidate its span for earlier ones.
        let mut insertions = Vec::new();
        for item in self.steering.iter().rev() {
            let Some(event) = render(item) else {
                continue;
            };
            let mut at = start;
            let mut cut = None;
            let mut remaining = item.position;
            while remaining > 0 && at < events.len() && native_prompt_text(&events[at]).is_none() {
                let span = lengths.get(at);
                let len = span.map_or_else(|| events[at].body().len().max(1), |s| s.len);
                if remaining < len {
                    let split = span.map_or(remaining, |s| s.text_offset(remaining));
                    let visible = span.map_or(len, |s| s.text_offset(len));
                    if visible != events[at].body().len() || split == visible {
                        at += 1;
                    } else if split != 0 && events[at].body().is_char_boundary(split) {
                        cut = Some(split);
                    }
                    break;
                }
                remaining -= len;
                at += 1;
            }
            insertions.push((at, cut, event));
        }
        for (mut at, cut, event) in insertions {
            if let Some(split) = cut {
                if split < events[at].body().len() {
                    let mut tail = events[at].clone();
                    *tail.body_mut() = events[at].body_mut().split_off(split);
                    events.insert(at + 1, tail);
                }
                at += 1;
            }
            events.insert(at, event);
        }
    }
}

impl InteractiveSessionRecord {
    pub(in crate::tui) fn replay_steering(&self, events: &mut Vec<TranscriptEvent>) {
        self.replay_indexed_steering(events, &[], None, 0, false);
    }

    pub(in crate::tui) fn replay_indexed_steering(
        &self,
        events: &mut Vec<TranscriptEvent>,
        lengths: &[tasks::SteeringSpan],
        preceding_prompt: Option<&str>,
        preceding_bytes: usize,
        continues: bool,
    ) {
        // Legacy markers may include generated prompts or omit images. New logs already contain the display text.
        for turn in self.turns.iter().rev() {
            let legacy = turn
                .acp_launch
                .as_ref()
                .filter(|launch| launch.needs_legacy_marker());
            if turn.steering.is_empty() && legacy.is_none() {
                continue;
            }
            let Some(generation) = turn.turn_generation else {
                continue;
            };
            let key = format!("codex-turn:{generation}");
            if let Some(prompt) = events
                .iter()
                .position(|e| native_prompt_text(e).is_some() && e.item_id() == Some(key.as_str()))
            {
                if let Some(launch) = legacy
                    && let Some(marker) = launch_prompt_marker(generation, launch)
                {
                    events[prompt] = marker;
                }
                let start = prompt + 1;
                let more = continues
                    && !events[start..]
                        .iter()
                        .any(|e| native_prompt_text(e).is_some());
                turn.section_steering(0, lengths.get(start..).unwrap_or_default(), more)
                    .insert_indexed_steering(events, start, lengths, |item| Some(item.event()));
            } else if preceding_prompt == Some(key.as_str()) {
                let more = continues && !events.iter().any(|e| native_prompt_text(e).is_some());
                turn.section_steering(preceding_bytes, lengths, more)
                    .insert_indexed_steering(events, 0, lengths, |item| Some(item.event()));
            }
        }
    }
}

enum Recovery<'a> {
    Draft(usize),
    Correction(&'a SteeringSubmission),
}

impl TuiApp {
    pub(in crate::tui) fn correction_count(&self, session: Uuid) -> usize {
        self.interactive_sessions
            .iter()
            .find(|r| r.id == session)
            .into_iter()
            .flat_map(|r| &r.turns)
            .map(|turn| turn.steering.len())
            .sum()
    }

    // Place each draft between the corrections that preceded and followed it.
    // Queue failure order can differ from the user's submission order.
    fn recovery_items<'a>(
        &self,
        record: Option<&'a InteractiveSessionRecord>,
    ) -> Vec<Recovery<'a>> {
        let mut items = self
            .composer
            .failed_inputs
            .iter()
            .enumerate()
            .map(|(i, draft)| {
                (
                    (draft.corrections_before, Some(draft.submitted_at)),
                    Recovery::Draft(i),
                )
            })
            .collect::<Vec<_>>();
        for (i, item) in record
            .into_iter()
            .flat_map(|r| &r.turns)
            .flat_map(|t| &t.steering)
            .enumerate()
        {
            if matches!(item.status, NotSent | Unconfirmed) {
                items.push(((i + 1, None), Recovery::Correction(item)));
            }
        }
        items.sort_by_key(|(order, _)| *order);
        items.into_iter().rev().map(|(_, item)| item).collect()
    }

    fn recovery_record(&self) -> Option<&InteractiveSessionRecord> {
        let tab = &self.active_pane_tab()?.kind;
        self.interactive_sessions.iter().find(|r| match tab {
            MainTabKind::CodexSession(t) => t.session_id == r.id,
            MainTabKind::File(t) => {
                r.ask.is_none()
                    && r.harness == InteractiveHarness::Codex
                    && r.status.is_terminal()
                    && r.transcript_path.as_ref() == Some(&t.path)
            }
            _ => false,
        })
    }
    pub(in crate::tui) fn handle_recovery_key(&mut self, key: KeyEvent) -> bool {
        let picker = self.recovery_picker.take();
        if picker.is_none()
            && !(key.code == KeyCode::Char('r') && key.modifiers == KeyModifiers::CONTROL)
        {
            return false;
        }
        let record = self.recovery_record();
        let Some(session) = record
            .map(|r| r.id)
            .or_else(|| self.focused_chat().map(|t| t.session_id))
        else {
            return false;
        };
        if !self.owns_workspace() {
            self.error_message = Some("Passive session is read-only".into());
            return true;
        }
        let list = self.recovery_items(record);
        let count = list.len();
        if count == 0 {
            self.status_message = Some("No messages to recover".into());
            return true;
        }
        let Some((id, index)) = picker else {
            self.recovery_picker = Some((session, 0));
            return true;
        };
        if id != session {
            return true;
        }
        let index = index.min(count - 1);
        match key.code {
            KeyCode::Esc => {}
            KeyCode::Enter => {
                let item = match list[index] {
                    Recovery::Correction(item) => item.clone(),
                    Recovery::Draft(i) => {
                        if self.composer.has_chat_input() {
                            self.error_message =
                                Some("Clear the draft before restoring a message".into());
                        } else {
                            let input = self.composer.failed_inputs.remove(i);
                            self.composer.restore_input(input);
                            self.show_recovered_review(session);
                            self.focus_pane = FocusPane::Composer;
                        }
                        return true;
                    }
                };
                let Some(record) = record else { return true };
                let cwd = record.cwd.clone();
                let ask = record.ask.as_ref().map(|a| a.key);
                if let Err(e) = self.restore_steer(&item, record.harness, &cwd, ask) {
                    self.error_message = Some(format!("{e:#}"));
                }
            }
            _ => {
                let next = match key.code {
                    KeyCode::Up => index.saturating_sub(1),
                    KeyCode::Down => (index + 1).min(count - 1),
                    _ => index,
                };
                self.recovery_picker = Some((id, next));
            }
        }
        true
    }
    pub(in crate::tui) fn render_recovery_picker(&self, frame: &mut Frame<'_>, area: Rect) {
        let Some((id, index)) = self.recovery_picker else {
            return;
        };
        let record = self.recovery_record();
        if record
            .map(|r| r.id)
            .or_else(|| self.focused_chat().map(|t| t.session_id))
            != Some(id)
        {
            return;
        };
        let items = self
            .recovery_items(record)
            .into_iter()
            .map(|item| match item {
                Recovery::Correction(item) => item.label(),
                Recovery::Draft(i) => {
                    let input = &self.composer.failed_inputs[i];
                    format!(
                        "Not sent [{} image(s)] - {}",
                        input.images.len(),
                        crate::log_redaction::redact_secrets(
                            &input
                                .review
                                .as_ref()
                                .map(ReviewTarget::description)
                                .unwrap_or_else(|| input.prompt.clone())
                        )
                    )
                }
            });
        let height = area.height.min(9);
        let rect = Rect {
            y: area.bottom() - height,
            height,
            ..area
        };
        let lines = items
            .enumerate()
            .skip(index.saturating_sub(usize::from(height.saturating_sub(3))))
            .map(|(i, s)| {
                Line::styled(
                    s.replace(['\n', '\r'], " "),
                    if i == index {
                        Style::default().add_modifier(Modifier::REVERSED)
                    } else {
                        Style::default()
                    },
                )
            })
            .collect::<Vec<_>>();
        frame.render_widget(ratatui::widgets::Clear, rect);
        frame.render_widget(
            Paragraph::new(lines).block(
                ratatui::widgets::Block::bordered()
                    .title("Recover message  Up/Down  Enter restore  Esc cancel"),
            ),
            rect,
        );
    }
    pub(in crate::tui) fn running_review(&self) -> bool {
        self.focused_chat().is_some_and(|tab| {
            tab.status.is_running()
                && tab
                    .active_options
                    .as_ref()
                    .is_some_and(|o| o.preset == InteractivePreset::Review)
        })
    }

    fn restore_steer(
        &mut self,
        item: &SteeringSubmission,
        harness: InteractiveHarness,
        cwd: &Utf8Path,
        ask: Option<AskKey>,
    ) -> Result<()> {
        if let Some(key) = ask {
            anyhow::ensure!(
                self.focused_chat()
                    .is_some_and(|tab| tab.ask == Some(key) && !tab.transcript_only),
                "Close this transcript, choose Continue on the original Ask, then press Ctrl+R"
            );
        }
        anyhow::ensure!(
            !self.composer.has_chat_input(),
            "Clear the draft before restoring a message"
        );
        anyhow::ensure!(
            item.launch.image_attachments.len() <= COMPOSER_IMAGE_ATTACHMENT_LIMIT,
            "Too many attachments"
        );
        let mut images = vec![];
        for image in &item.launch.image_attachments {
            let path = if let Some(key) = ask {
                key.store(&self.state_dir)?;
                key.saved_image(&self.state_dir, image)
                    .context("Attachment unavailable")?
            } else {
                checked_chat_attachment(&self.state_dir, image)?
            };
            images.push(ComposerImageAttachment {
                name: image.name.clone(),
                width: image.width,
                height: image.height,
                size_bytes: image.size_bytes,
                png_bytes: fs::read(path)?,
            });
        }
        if self.focused_chat().is_none_or(|tab| tab.transcript_only) {
            anyhow::ensure!(cwd.is_dir(), "Original working directory unavailable");
            let target = std::mem::replace(&mut self.target_input, cwd.to_string());
            self.open_chat_draft(harness, item.launch.preset, 0);
            self.target_input = target;
            anyhow::ensure!(
                self.focused_chat()
                    .is_some_and(|tab| tab.is_draft && tab.harness == harness && tab.cwd == cwd)
                    && !self.composer.has_chat_input(),
                "Cannot open empty draft"
            );
            self.status_message = Some(format!(
                "New {} draft without previous conversation context",
                harness.label()
            ));
        }
        // Plain text can still steer a live Review. Remember its mode in case
        // the turn ends before Enter.
        if ask.is_none() && item.launch.preset == InteractivePreset::Review {
            if self.running_review() {
                self.composer.set_prompt(item.original.clone());
                self.composer.recovered_command = Some(RecoveredCommand::ReviewClarification);
            } else {
                self.composer
                    .set_prompt(format!("/review {}", item.original));
            }
        } else {
            if ask.is_none() {
                self.composer.interactive_preset = item.launch.preset;
            }
            self.composer.set_prompt(item.original.clone());
        }
        self.composer.image_attachments = images;
        self.composer.focus = ComposerFocus::Prompt;
        self.focus_pane = FocusPane::Composer;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steering_retries_only_definitive_rejections() {
        let late = json!({"code":-32600,"message":"no active turn to steer"});
        assert_eq!(codex_delivery("active", None, Some(&late)), Queued);
        for result in [json!({}), json!({"turnId":"other"})] {
            assert_eq!(codex_delivery("active", Some(&result), None), Unconfirmed);
        }
        assert_eq!(
            codex_delivery("active", None, Some(&json!({"code":-32601}))),
            Queued
        );
        assert_eq!(
            codex_delivery(
                "active",
                None,
                Some(
                    &json!({"code":-32603,"message":"could not determine whether the prompt was rejected"})
                )
            ),
            Unconfirmed
        );
    }
}
