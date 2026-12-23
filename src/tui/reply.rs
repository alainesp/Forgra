use super::*;
use crate::path_containment::ContainmentRoots;

#[derive(Clone, Debug)]
pub(super) struct ResolvedReply {
    pub request: Uuid,
    pub session: Uuid,
    pub generation: u64,
    pub ask: Option<AskKey>,
    pub turn: Option<(u32, u64, Option<ReplyMarker>)>,
    pub proposal: bool,
    pub text: Arc<str>,
}

impl InteractiveSessionRecord {
    // None inside Some denotes the original Ask execution.
    fn reply_turn(&self) -> Option<Option<&InteractiveSessionTurnRecord>> {
        if self.status != InteractiveSessionStatus::Completed
            || self.suppress_reply
            || self
                .turns
                .iter()
                .any(|t| t.status.is_running() || t.status.is_pending())
            || self.empty_review
        {
            return None;
        }
        for turn in self.turns.iter().rev() {
            if turn.status != InteractiveSessionTurnStatus::Completed {
                return None;
            }
            if self.plan_launch(turn)?.compact {
                continue;
            }
            if matches!(turn.reply, Some(ReplyMarker::Empty {})) {
                return None;
            }
            let generation = turn.turn_generation?;
            if self
                .turns
                .iter()
                .filter(|t| t.index == turn.index || t.turn_generation == Some(generation))
                .count()
                != 1
            {
                return None;
            }
            return Some(Some(turn));
        }
        self.ask.as_ref().map(|_| None)
    }
}

impl ResolvedReply {
    pub(super) fn load(
        request: Uuid,
        generation: u64,
        base: &Utf8Path,
        path: &Utf8Path,
        record: &InteractiveSessionRecord,
    ) -> Option<Self> {
        let turn = record.reply_turn()?;
        let ask = record.ask.as_ref().map(|a| a.key);
        let (proposal, text) = if let Some(turn) = turn {
            let launch = record.plan_launch(turn)?;
            let path = if let Some(key) = ask {
                key.validated_task(base).ok()?;
                let dir = key.dir(base);
                ContainmentRoots::from_existing_dirs([(&*dir, "Ask conversation")])
                    .ok()?
                    .resolve_existing_file(
                        base,
                        &ask_turn_paths(&dir, turn.index).markdown,
                        "Ask transcript",
                    )
                    .ok()?
            } else {
                let dir = forgra_root(base).join(CODEX_SESSION_LOG_DIR);
                ContainmentRoots::from_existing_dirs([(base, "workspace")])
                    .ok()?
                    .resolve_relative_or_missing(base, dir.strip_prefix(base).ok()?, "Chat logs")
                    .ok()?;
                ContainmentRoots::from_existing_dirs([(&*dir, "Chat logs")])
                    .ok()?
                    .resolve_existing_file(base, path, "Chat transcript")
                    .ok()?
            };
            let plan = launch.preset == InteractivePreset::Plan
                && !launch.provider_command
                && launch.review.is_none();
            tasks::read_reply(
                &path,
                turn.turn_generation?,
                record.harness,
                plan,
                turn.reply.as_ref(),
                (ask.is_some() || record.turns.len() == 1).then_some(launch),
            )
            .ok()?
        } else {
            let key = ask?;
            let (store, _) = key.validated_task(base).ok()?;
            (false, key.copy_answer(&store).ok()?)
        };
        (text.len() <= tasks::COPY_LIMIT).then(|| Self {
            request,
            session: record.id,
            generation,
            ask,
            turn: turn.map(|t| (t.index, t.turn_generation.unwrap(), t.reply.clone())),
            proposal,
            text: text.into(),
        })
    }

    fn matches(&self, tab: &CodexSessionTab, record: &InteractiveSessionRecord) -> bool {
        self.session == tab.session_id
            && self.session == record.id
            && tab.harness == record.harness
            && self.generation == tab.turn_generation
            && record
                .turns
                .last()
                .is_none_or(|t| t.turn_generation == Some(self.generation))
            && self.ask == tab.ask
            && self.ask == record.ask.as_ref().map(|a| a.key)
            && tab.reply_request == Some(self.request)
            && tab.reply_idle()
            && record
                .reply_turn()
                .is_some_and(|turn| match (turn, &self.turn) {
                    (None, None) => true,
                    (Some(t), Some((i, g, m))) => {
                        t.index == *i && t.turn_generation == Some(*g) && &t.reply == m
                    }
                    _ => false,
                })
    }
}

impl CodexSessionTab {
    fn reply_idle(&self) -> bool {
        self.status == CodexSessionStatus::Idle
            && !self.is_draft
            && !self.detached_by_clear
            && !self.restoring_history
            && !self.transcript_only
            && self.active_turn_generation.is_none()
            && self.active_turn_index.is_none()
            && self.pending_first_send.is_none()
            && self.pending_question.is_none()
            && self.queued_turns.is_empty()
            && !self.cancellation_token.is_cancelled()
    }
}

impl TuiApp {
    pub(super) fn current_reply(&self) -> Option<(u64, &ResolvedReply)> {
        let id = self.active_pane_tab_id()?;
        let tab = self.focused_chat()?;
        let reply = tab.reply.as_ref()?;
        let record = self
            .interactive_sessions
            .iter()
            .find(|r| r.id == tab.session_id && r.live_tab_id == Some(id))?;
        reply.matches(tab, record).then_some((id, reply))
    }

    pub(super) fn publish_reply(&mut self, id: u64, reply: ResolvedReply) {
        let Some(MainTabKind::CodexSession(tab)) = self.tab_by_id(id).map(|t| &t.kind) else {
            return;
        };
        if self
            .interactive_sessions
            .iter()
            .any(|r| r.live_tab_id == Some(id) && reply.matches(tab, r))
        {
            self.codex_session_tab_mut_by_id(id).unwrap().reply = Some(reply);
        }
    }

    pub(super) fn request_reply(
        &mut self,
        id: u64,
        tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        let Some(tx) = self.runtime_tx.as_ref().or(tx).cloned() else {
            return;
        };
        let Some(tab) = self.codex_session_tab_mut_by_id(id) else {
            return;
        };
        if !tab.reply_idle() {
            return;
        }
        let request = Uuid::new_v4();
        tab.reply_request = Some(request);
        let generation = tab.turn_generation;
        let session = tab.session_id;
        let base = tab.state_dir.clone();
        let path = tab.markdown_log_path.clone();
        let Some(record) = self
            .interactive_sessions
            .iter()
            .find(|r| r.id == session && r.reply_turn().is_some())
            .cloned()
        else {
            return;
        };
        std::thread::spawn(move || {
            if let Some(reply) = ResolvedReply::load(request, generation, &base, &path, &record) {
                let _ = tx.send(TuiMessage::ChatReply(id, Box::new(reply)));
            }
        });
    }
}
