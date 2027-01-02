//! Persistent OpenCode chat hosts: the TUI lease, per-prompt requests,
//! the owned foreground [`Host`], the background sink, and the durable
//! background journal merged into restored transcripts.

use super::*;
use crate::acp::chat_host::{
    BackgroundKind, BackgroundRecord, BackgroundStatus, ChatHostHandle, ChatHostSink,
    HOST_CRASHED_AFTER_ACCEPT, HOST_CRASHED_BEFORE_DISPATCH, HostSnapshotView, LaunchPosture,
    STEERED_INTO_BACKGROUND, SeenBackground, SteerResult, launch_posture,
};
use crate::acp::{self, AcpDialog, Host, PendingAnswer, Session, Steer};
use crate::artifacts::TranscriptEvent;
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

static NEXT_HOST_GENERATION: AtomicU64 = AtomicU64::new(1);
static NEXT_BACKGROUND_DIALOG_KEY: AtomicU64 = AtomicU64::new(1 << 62);

fn next_host_generation() -> u64 {
    NEXT_HOST_GENERATION.fetch_add(1, Ordering::Relaxed)
}

fn next_background_dialog_key() -> u64 {
    NEXT_BACKGROUND_DIALOG_KEY.fetch_add(1, Ordering::Relaxed)
}

fn bg_identity(tab_id: u64, session_id: Uuid) -> CodexSessionTurnIdentity {
    CodexSessionTurnIdentity {
        tab_id,
        session_id,
        turn_index: 0,
        turn_generation: 0,
    }
}

/// Cloneable lease owned by the chat tab. The worker outlives individual
/// turns; dropping the last lease closes the command channel and the
/// worker stops the process tree off the TUI thread.
#[derive(Clone)]
pub(in crate::tui) struct OpenCodeChatHost {
    handle: ChatHostHandle<OpenCodePromptRequest>,
    generation: u64,
    shared: Arc<Mutex<BgShared>>,
    question_auto_answer: Arc<AtomicBool>,
}

impl std::fmt::Debug for OpenCodeChatHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenCodeChatHost")
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl OpenCodeChatHost {
    #[cfg(test)]
    pub(in crate::tui) fn for_test(handle: ChatHostHandle<OpenCodePromptRequest>) -> Self {
        Self {
            generation: handle.generation(),
            handle,
            shared: Arc::new(Mutex::new(BgShared {
                journal_path: Utf8PathBuf::from("test-bg-journal.jsonl"),
                seq: 0,
                token: CancellationToken::new(),
            })),
            question_auto_answer: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(in crate::tui) fn set_question_auto_answer(
        &self,
        mode: crate::harness_config::ModelQuestionMode,
    ) {
        self.question_auto_answer
            .store(mode.auto_answers_recommended(), Ordering::Relaxed);
    }

    pub(in crate::tui) fn generation(&self) -> u64 {
        self.handle.generation()
    }

    pub(in crate::tui) fn snapshot(&self) -> crate::acp::chat_host::HostSnapshot {
        self.handle.snapshot()
    }

    pub(in crate::tui) fn prompt(
        &self,
        request: OpenCodePromptRequest,
    ) -> Result<(
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Receiver<Result<acp::Outcome>>,
    )> {
        self.handle.prompt(request)
    }

    pub(in crate::tui) fn steer(
        &self,
        steer: Steer,
    ) -> Result<tokio::sync::oneshot::Receiver<SteerResult>> {
        self.handle.steer(steer)
    }

    pub(in crate::tui) fn stop_background(&self) -> Result<tokio::sync::oneshot::Receiver<()>> {
        self.handle.stop_background()
    }

    pub(in crate::tui) fn shutdown(&self) -> tokio::sync::oneshot::Receiver<()> {
        self.shared
            .lock()
            .expect("background shared state")
            .token
            .cancel();
        self.handle.shutdown()
    }

    pub(in crate::tui) fn shutdown_async(&self) {
        self.shared
            .lock()
            .expect("background shared state")
            .token
            .cancel();
        self.handle.shutdown_async();
    }
}

#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct OpenCodeBackgroundView {
    pub(in crate::tui) active: bool,
    pub(in crate::tui) tools: usize,
    pub(in crate::tui) labels: Vec<String>,
    pub(in crate::tui) pending_dialog: bool,
    pub(in crate::tui) failed: Option<String>,
    pub(in crate::tui) dialogs: VecDeque<CodexSessionPendingQuestion>,
    pub(in crate::tui) dialog_keys: VecDeque<u64>,
    pub(in crate::tui) seen_messages: BTreeMap<String, String>,
    pub(in crate::tui) steering: Vec<OpenCodeBgSteer>,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct OpenCodeBgSteer {
    pub(super) id: Uuid,
    pub(super) options: InteractiveLaunchOptions,
    pub(super) replay: InteractiveLaunchOptions,
    pub(super) input: Option<FailedChatInput>,
    pub(super) status: crate::acp::Delivery,
}

impl OpenCodeBgSteer {
    pub(in crate::tui) fn unconfirmed_event(&self) -> TranscriptEvent {
        let prompt = self
            .input
            .as_ref()
            .map(|input| input.prompt.as_str())
            .or(self.options.display_prompt.as_deref())
            .unwrap_or(&self.options.prompt);
        super::steering::steering_event(
            self.id,
            crate::acp::Delivery::Unconfirmed,
            prompt,
            self.options.image_attachments.len(),
        )
    }
}

impl OpenCodeBackgroundView {
    pub(in crate::tui) fn has_active(&self) -> bool {
        self.active
            || self.tools > 0
            || !self.dialogs.is_empty()
            || self
                .steering
                .iter()
                .any(|submission| submission.status != crate::acp::Delivery::Unconfirmed)
    }

    pub(in crate::tui) fn summary(&self) -> String {
        let mut parts: Vec<String> = self.labels.clone();
        if parts.is_empty() && self.active {
            parts.push("background work".into());
        }
        if !self.dialogs.is_empty() {
            parts.push(format!("{} question(s) waiting", self.dialogs.len()));
        }
        if parts.is_empty() {
            "background work".into()
        } else {
            parts.join(", ")
        }
    }
}

struct BgShared {
    journal_path: Utf8PathBuf,
    seq: u64,
    token: CancellationToken,
}

/// Stop one tab's OpenCode host without blocking the UI thread. Callers reset
/// the view immediately and record the closed generation so late events from
/// the old host are ignored.
pub(in crate::tui) fn close_opencode_host(tab: &mut CodexSessionTab) {
    if let Some(host) = tab.opencode_host.take() {
        tab.opencode_closed_generation = tab.opencode_closed_generation.max(host.generation());
        host.shutdown_async();
    }
    tab.opencode_background = Default::default();
}

impl TuiApp {
    /// Shut down every OpenCode host for quit and return the completion
    /// receipts the loop waits on before exiting.
    pub(in crate::tui) fn shutdown_all_opencode_hosts(
        &mut self,
    ) -> Vec<tokio::sync::oneshot::Receiver<()>> {
        let mut receipts = Vec::new();
        for main_tab in &mut self.tabs {
            let MainTabKind::CodexSession(chat) = &mut main_tab.kind else {
                continue;
            };
            let Some(host) = chat.opencode_host.take() else {
                continue;
            };
            chat.opencode_closed_generation =
                chat.opencode_closed_generation.max(host.generation());
            if chat.status.is_running() {
                chat.cancellation_token.cancel();
            }
            chat.opencode_background = Default::default();
            receipts.push(host.shutdown());
        }
        receipts
    }
}

pub(in crate::tui) fn background_journal_path(
    state_dir: &Utf8Path,
    session_id: Uuid,
) -> Utf8PathBuf {
    interactive_session_dir(state_dir, session_id).join("background.jsonl")
}

pub(in crate::tui) fn read_background_journal(path: &Utf8Path) -> Vec<BackgroundRecord> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str::<BackgroundRecord>(line).ok())
        .collect()
}

fn append_journal_line(path: &Utf8Path, record: &BackgroundRecord) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(file, "{}", serde_json::to_string(record)?)?;
    Ok(())
}

pub(in crate::tui) fn seen_background(records: &[BackgroundRecord]) -> SeenBackground {
    let mut messages: BTreeMap<String, String> = BTreeMap::new();
    let mut usage_items = std::collections::BTreeSet::new();
    let mut turn_keys = std::collections::BTreeSet::new();
    let mut latest_tools: BTreeMap<String, BackgroundStatus> = BTreeMap::new();
    let mut terminal_tools = std::collections::BTreeSet::new();
    let mut turns = std::collections::BTreeSet::new();
    let mut max_ordinal = 0u64;
    for record in records {
        turns.insert(record.provider_turn.clone());
        if let Some(ordinal) = record
            .provider_turn
            .rsplit_once(":turn")
            .and_then(|(_, suffix)| suffix.parse::<u64>().ok())
        {
            max_ordinal = max_ordinal.max(ordinal);
        } else if !record.provider_turn.is_empty() {
            turn_keys.insert(record.provider_turn.clone());
        }
        for request in &record.requests {
            if let Some(id) = request
                .turn_id
                .as_deref()
                .and_then(|id| id.parse::<u64>().ok())
                .filter(|id| *id > u64::MAX / 2)
            {
                max_ordinal = max_ordinal.max(u64::MAX - id);
            }
        }
        if record.item.is_empty() {
            continue;
        }
        match record.kind {
            BackgroundKind::Message if !record.body.is_empty() => {
                messages
                    .entry(record.item.clone())
                    .or_default()
                    .push_str(&record.body);
            }
            BackgroundKind::Image => {
                messages.entry(record.item.clone()).or_default();
            }
            BackgroundKind::Usage => {
                usage_items.insert(record.item.clone());
            }
            BackgroundKind::Tool => {
                latest_tools.insert(record.item.clone(), record.status);
            }
            _ => {}
        }
    }
    for (item, status) in latest_tools {
        if status.is_terminal() {
            terminal_tools.insert(item);
        }
    }
    SeenBackground {
        messages,
        usage_items,
        turn_keys,
        terminal_tools,
        journal_records: records.iter().map(|record| record.seq).max().unwrap_or(0),
        provider_turns: max_ordinal.max(turns.len() as u64),
    }
}

/// Latest background usage records from the journal, keyed like live updates
/// so replay restores session totals after a crash or restart.
pub(in crate::tui) fn journal_background_usage(
    records: &[BackgroundRecord],
) -> Vec<RequestUsageRecord> {
    let mut requests: Vec<RequestUsageRecord> = Vec::new();
    for record in records {
        if record.kind != BackgroundKind::Usage {
            continue;
        }
        for request in &record.requests {
            if let Some(existing) = requests.iter_mut().find(|existing| {
                existing.turn_id == request.turn_id && existing.provider == request.provider
            }) {
                *existing = request.clone();
            } else {
                requests.push(request.clone());
            }
        }
    }
    requests
}

/// Reconcile nonterminal journal records from a previous Forgra process as
/// interrupted. Runs when a saved chat is built, before any host exists.
pub(in crate::tui) fn reconcile_background_journal(state_dir: &Utf8Path, session_id: Uuid) {
    let path = background_journal_path(state_dir, session_id);
    let records = read_background_journal(&path);
    if records.is_empty() {
        return;
    }
    let mut latest: BTreeMap<String, BackgroundRecord> = BTreeMap::new();
    for record in &records {
        if !record.item.is_empty() {
            latest.insert(record.item.clone(), record.clone());
        }
    }
    let mut seq = records.iter().map(|record| record.seq).max().unwrap_or(0);
    for record in latest.values() {
        if record.status.is_terminal() {
            continue;
        }
        seq += 1;
        let mut out = record.clone();
        out.seq = seq;
        out.at = time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_default();
        out.status = BackgroundStatus::Interrupted;
        if out.kind == BackgroundKind::Message {
            // Message chunks concatenate on replay; the terminal revision
            // must not repeat the last chunk or invent replacement text.
            out.body.clear();
        } else if out.body.is_empty() {
            out.body = "Interrupted (Forgra exited).".into();
        }
        let _ = append_journal_line(&path, &out);
    }
}

fn prompt_marker_generation(event: &TranscriptEvent) -> Option<u64> {
    event
        .item_id()
        .and_then(|id| id.strip_prefix("codex-turn:"))
        .and_then(|generation| generation.parse().ok())
}

/// Merge journaled background blocks into saved user-turn events in
/// chronological (anchor turn) order. Tool/usage/image revisions collapse
/// to their latest record per stable item; message chunks concatenate.
pub(in crate::tui) fn merge_background_events(
    events: Vec<TranscriptEvent>,
    records: &[BackgroundRecord],
) -> Vec<TranscriptEvent> {
    merge_background_events_impl(events, None, records).0
}

/// Merge journaled background blocks while keeping parallel file offsets
/// aligned with inserted events.
pub(in crate::tui) fn merge_background_events_with_offsets(
    events: Vec<TranscriptEvent>,
    offsets: Vec<usize>,
    records: &[BackgroundRecord],
) -> (Vec<TranscriptEvent>, Vec<usize>) {
    let (events, offsets) = merge_background_events_impl(events, Some(offsets), records);
    (events, offsets.unwrap_or_default())
}

fn merge_background_events_impl(
    mut events: Vec<TranscriptEvent>,
    mut offsets: Option<Vec<usize>>,
    records: &[BackgroundRecord],
) -> (Vec<TranscriptEvent>, Option<Vec<usize>>) {
    if records.is_empty() {
        return (events, offsets);
    }
    struct Display {
        anchor: u64,
        seq: u64,
        event: TranscriptEvent,
    }
    let mut displays: Vec<Display> = Vec::new();
    let mut message_text: BTreeMap<String, String> = BTreeMap::new();
    let mut message_latest: BTreeMap<String, BackgroundRecord> = BTreeMap::new();
    let mut latest_by_item: BTreeMap<String, BackgroundRecord> = BTreeMap::new();
    let mut first_seq_by_item: BTreeMap<String, u64> = BTreeMap::new();
    let mut orphans = 0u64;
    for record in records {
        if record.item.is_empty() {
            orphans += 1;
            continue;
        }
        first_seq_by_item
            .entry(record.item.clone())
            .or_insert(record.seq);
        match record.kind {
            BackgroundKind::Message => {
                message_latest.insert(record.item.clone(), record.clone());
                if !record.body.is_empty() {
                    message_text
                        .entry(record.item.clone())
                        .or_default()
                        .push_str(&record.body);
                }
            }
            BackgroundKind::Tool | BackgroundKind::Usage | BackgroundKind::Image => {
                latest_by_item.insert(record.item.clone(), record.clone());
            }
            BackgroundKind::Dialog => {
                if record.status.is_terminal() {
                    displays.push(Display {
                        anchor: record.anchor_turn,
                        seq: record.seq,
                        event: record.transcript_event(),
                    });
                }
            }
            BackgroundKind::Injected | BackgroundKind::Notice => {
                displays.push(Display {
                    anchor: record.anchor_turn,
                    seq: record.seq,
                    event: record.transcript_event(),
                });
            }
        }
    }
    for (item, latest) in &message_latest {
        let text = message_text.get(item).cloned().unwrap_or_default();
        if text.is_empty() {
            continue;
        }
        let mut record = latest.clone();
        record.body = text;
        displays.push(Display {
            anchor: record.anchor_turn,
            seq: first_seq_by_item.get(item).copied().unwrap_or(record.seq),
            event: record.transcript_event(),
        });
    }
    for (item, latest) in &latest_by_item {
        displays.push(Display {
            anchor: latest.anchor_turn,
            seq: first_seq_by_item.get(item).copied().unwrap_or(latest.seq),
            event: latest.transcript_event(),
        });
    }
    if orphans > 0 {
        displays.push(Display {
            anchor: 0,
            seq: 0,
            event: TranscriptEvent::tool_output(
                Some("opencode/background".into()),
                Some("Background".into()),
                "Some background history could not be restored.",
            )
            .with_item_id(Some("bg:orphan-notice".into())),
        });
    }
    displays.sort_by_key(|display| (display.anchor, display.seq));
    let mut offset_by_anchor: BTreeMap<u64, usize> = BTreeMap::new();
    for display in displays {
        let inserted = *offset_by_anchor.entry(display.anchor).or_insert_with(|| {
            events
                .iter()
                .position(|event| {
                    prompt_marker_generation(event)
                        .is_some_and(|generation| generation > display.anchor)
                })
                .unwrap_or(events.len())
        });
        let offset = offsets.as_ref().map(|offsets| {
            offsets
                .get(inserted)
                .copied()
                .or_else(|| offsets.last().copied())
                .unwrap_or(0)
        });
        events.insert(inserted, display.event);
        if let (Some(offsets), Some(offset)) = (offsets.as_mut(), offset) {
            offsets.insert(inserted, offset);
        }
        offset_by_anchor.insert(display.anchor, inserted + 1);
    }
    (events, offsets)
}

#[allow(clippy::too_many_arguments)]
async fn ask_background_question(
    input: crate::harness_adapters::HarnessUserQuestion,
    tab_id: u64,
    session_id: Uuid,
    generation: u64,
    dialog_key: u64,
    _provider_turn: String,
    token: CancellationToken,
    app_tx: mpsc::UnboundedSender<TuiMessage>,
) -> Result<crate::harness_adapters::HarnessLiveAnswer> {
    let (answer_sender, mut answer_receiver) = mpsc::unbounded_channel();
    app_tx
        .send(codex_session_event_message(
            bg_identity(tab_id, session_id),
            CodexSessionEvent::OpenCodeBackgroundQuestion {
                generation,
                dialog_key,
                restored_indices: input.restored_indices,
                explain: input.explain,
                question: input.question,
                options: input.options,
                kind: input.kind,
                answer_sender,
            },
        ))
        .map_err(|_| anyhow!("OpenCode chat host answer channel closed"))?;
    tokio::select! {
        _ = token.cancelled() => bail!("OpenCode chat host stopped"),
        answer = answer_receiver.recv() => {
            answer.ok_or_else(|| anyhow!("OpenCode background question withdrawn"))
        }
    }
}

pub(super) struct OpenCodeBackgroundSink {
    tab_id: u64,
    session_id: Uuid,
    identity: CodexSessionTurnIdentity,
    generation: u64,
    app_tx: mpsc::UnboundedSender<TuiMessage>,
    state_dir: Utf8PathBuf,
    shared: Arc<Mutex<BgShared>>,
    question_auto_answer: Arc<AtomicBool>,
}

impl ChatHostSink for OpenCodeBackgroundSink {
    fn background(&mut self, mut record: BackgroundRecord) -> Result<()> {
        {
            let mut shared = self.shared.lock().expect("background shared state");
            shared.seq += 1;
            record.seq = shared.seq;
            append_journal_line(&shared.journal_path, &record)?;
        }
        let _ = self.app_tx.send(codex_session_event_message(
            bg_identity(self.tab_id, self.session_id),
            CodexSessionEvent::OpenCodeBackground {
                generation: self.generation,
                record: Box::new(record),
            },
        ));
        Ok(())
    }

    fn dialog(&mut self, dialog: &AcpDialog, provider_turn: &str) -> Result<PendingAnswer> {
        let dialog = dialog.clone();
        let dialog_key = next_background_dialog_key();
        let tab_id = self.tab_id;
        let session_id = self.session_id;
        let generation = self.generation;
        let provider_turn = provider_turn.to_owned();
        let token = self
            .shared
            .lock()
            .expect("background shared state")
            .token
            .clone();
        let tx = self.app_tx.clone();
        let auto_tx = tx.clone();
        let shared = self.shared.clone();
        let question_auto_answer = self.question_auto_answer.load(Ordering::Relaxed);
        Ok(Box::pin(async move {
            dialog
                .interact_with_policy(
                    question_auto_answer,
                    |mut q| {
                        acp::tag_question_request(&mut q.question);
                        ask_background_question(
                            q,
                            tab_id,
                            session_id,
                            generation,
                            dialog_key,
                            provider_turn.clone(),
                            token.clone(),
                            tx.clone(),
                        )
                    },
                    move |q, answer| {
                        let (event, text) =
                            crate::user_questions::auto_answer_exchange(&q, &answer);
                        let mut record = crate::acp::chat_host::background_record(
                            generation,
                            0,
                            String::new(),
                            format!("opencode-auto:{dialog_key}:{}", Uuid::new_v4()),
                            BackgroundKind::Notice,
                            BackgroundStatus::Completed,
                        );
                        record.body = event.body().to_owned();
                        {
                            let mut shared = shared.lock().expect("background shared state");
                            shared.seq += 1;
                            record.seq = shared.seq;
                            append_journal_line(&shared.journal_path, &record)?;
                        }
                        let _ = auto_tx.send(codex_session_event_message(
                            bg_identity(tab_id, session_id),
                            CodexSessionEvent::OpenCodeBackground {
                                generation,
                                record: Box::new(record),
                            },
                        ));
                        let _ = auto_tx.send(codex_session_event_message(
                            bg_identity(tab_id, session_id),
                            CodexSessionEvent::AutoAnsweredQuestion { answer: text },
                        ));
                        Ok(())
                    },
                )
                .await
        }))
    }

    fn state(&mut self, snapshot: HostSnapshotView) -> Result<()> {
        let _ = self.app_tx.send(codex_session_event_message(
            bg_identity(self.tab_id, self.session_id),
            CodexSessionEvent::OpenCodeBackgroundState {
                generation: self.generation,
                active: snapshot.active,
                tools: snapshot.tools,
                labels: snapshot.labels,
                pending_dialog: snapshot.pending_dialog,
                failed: snapshot.failed,
                session: snapshot.session,
            },
        ));
        Ok(())
    }

    fn images(&self) -> Option<image_history::ImageStore> {
        Some(image_history::ImageStore::turn(
            &self.state_dir,
            self.session_id,
            self.identity.turn_index,
            self.identity.turn_generation,
            None,
        ))
    }
}

pub(in crate::tui) struct OpenCodePromptRequest {
    pub(super) identity: CodexSessionTurnIdentity,
    pub(super) app_tx: mpsc::UnboundedSender<TuiMessage>,
    pub(super) cwd: Utf8PathBuf,
    pub(super) state_dir: Utf8PathBuf,
    pub(super) session_file: Utf8PathBuf,
    pub(super) resume: bool,
    pub(super) options: InteractiveLaunchOptions,
    pub(super) approval: crate::harness_adapters::approval::Resolution,
    pub(super) read_only: bool,
    pub(super) plan: bool,
    pub(super) prompt: String,
    pub(super) images: Vec<crate::workflows::types::HarnessImageAttachment>,
    pub(super) environment: crate::project_environment::ProjectCommandEnvironment,
    pub(super) cancellation: CancellationToken,
    pub(super) steer: Option<mpsc::UnboundedReceiver<Steer>>,
    pub(super) fallback: Option<Uuid>,
    pub(super) compact: bool,
    pub(super) output_buffer: SharedCodexSessionOutputBuffer,
    pub(super) log_paths: CodexSessionLogPaths,
    pub(super) live_handle: Option<crate::acp::live_usage::LiveUsageHandle>,
    pub(super) posture: LaunchPosture,
    pub(super) opencode_warning_emitted: bool,
}

impl crate::acp::chat_host::ChatPromptRequest for OpenCodePromptRequest {
    fn cwd(&self) -> &Utf8Path {
        &self.cwd
    }
    fn repo_temp_root(&self) -> Option<&Utf8Path> {
        Some(self.state_dir.as_path())
    }
    fn environment(&self) -> &crate::project_environment::ProjectCommandEnvironment {
        &self.environment
    }
    fn options(&self) -> &crate::harness_adapters::HarnessOptions {
        &self.options.harness_options
    }
    fn read_only(&self) -> bool {
        self.read_only
    }
    fn plan(&self) -> bool {
        self.plan
    }
    fn prompt(&self) -> &str {
        &self.prompt
    }
    fn images(&self) -> &[crate::workflows::types::HarnessImageAttachment] {
        &self.images
    }
    fn resume(&self) -> bool {
        self.resume
    }
    fn session_file(&self) -> Option<&Utf8Path> {
        Some(&self.session_file)
    }
    fn cancellation(&self) -> CancellationToken {
        self.cancellation.clone()
    }
    fn approval(&self) -> &crate::harness_adapters::approval::Resolution {
        &self.approval
    }
    fn role(&self) -> Option<HarnessRole> {
        Some(composer::interactive_preset_role(self.options.preset))
    }
    fn background_steer_eligible(&self) -> bool {
        !self.compact
            && self.fallback.is_none()
            && self.options.skill.is_none()
            && !self.options.provider_command
            && self.options.text_files.is_empty()
            && !self.prompt.trim_start().starts_with('/')
    }
    fn posture(&self) -> &LaunchPosture {
        &self.posture
    }
    fn anchor_turn(&self) -> u64 {
        self.identity.turn_generation
    }
    fn opencode_warning_emitted(&self) -> bool {
        self.opencode_warning_emitted
    }
    fn take_steer(&mut self) -> Option<mpsc::UnboundedReceiver<Steer>> {
        self.steer.take()
    }
}

struct OwnedChatHost {
    tools: LiveTools,
    compact: bool,
    fallback: Option<Uuid>,
    identity: CodexSessionTurnIdentity,
    state_dir: Utf8PathBuf,
    options: InteractiveLaunchOptions,
    cancellation_token: CancellationToken,
    output_buffer: SharedCodexSessionOutputBuffer,
    app_tx: mpsc::UnboundedSender<TuiMessage>,
    writer: CodexSessionLogWriter,
    marker: Option<TranscriptEvent>,
    live_usage: Option<crate::acp::live_usage::LiveUsageHandle>,
    opencode_warning_emitted: bool,
}

impl OwnedChatHost {
    fn persist_event(&mut self, event: &TranscriptEvent) -> Result<()> {
        self.writer.write_semantic_event(event)?;
        self.writer.flush()?;
        Ok(())
    }
}

impl Host for OwnedChatHost {
    fn images(&self) -> Option<image_history::ImageStore> {
        Some(image_history::ImageStore::turn(
            &self.state_dir,
            self.identity.session_id,
            self.identity.turn_index,
            self.identity.turn_generation,
            None,
        ))
    }
    fn live_usage(&self) -> Option<crate::acp::live_usage::LiveUsageHandle> {
        self.live_usage.clone()
    }
    fn opencode_writable_warning(&mut self) -> Result<()> {
        if self.opencode_warning_emitted {
            return Ok(());
        }
        let warning = acp::opencode_writable_warning_event();
        if self.marker.is_some() {
            self.persist_event(&warning)?;
        } else {
            self.event(warning)?;
        }
        self.opencode_warning_emitted = true;
        Ok(())
    }
    fn approval(&mut self, approval: &crate::harness_adapters::approval::Resolution) -> Result<()> {
        self.app_tx
            .send(codex_session_event_message(
                self.identity,
                CodexSessionEvent::Approval(approval.clone()),
            ))
            .context("chat approval receiver closed")
    }
    fn interactive(&self) -> bool {
        true
    }
    fn provider(&self) -> crate::acp::provider::Provider {
        crate::acp::provider::Provider::OpenCode
    }
    fn role(&self) -> Option<HarnessRole> {
        Some(composer::interactive_preset_role(self.options.preset))
    }
    fn form_generation(&self) -> Option<u64> {
        Some(self.identity.turn_generation)
    }
    fn resources(&self) -> Result<Vec<serde_json::Value>> {
        opencode::resources(&self.options.text_files, &self.state_dir, None)
    }
    async fn delivery(&mut self, id: Uuid, status: crate::acp::Delivery) -> Result<()> {
        super::steering::save_delivery(&self.app_tx, self.identity, id, status).await
    }
    fn session(&mut self, session: &Session) -> Result<()> {
        if let Err(error) =
            crate::harness_catalog::persist_acp_session_catalog(&self.state_dir, session)
        {
            let _ = self.app_tx.send(TuiMessage::CatalogError(format!(
                "{} catalog save failed: {error:#}",
                session.provider().display_name()
            )));
        }
        self.app_tx
            .send(codex_session_event_message(
                self.identity,
                CodexSessionEvent::AcpOpened {
                    session: session.clone(),
                },
            ))
            .map_err(|_| anyhow!("Forgra session owner closed"))?;
        Ok(())
    }
    fn is_compaction(&self) -> bool {
        self.compact
    }
    async fn before_prompt(&mut self, session: &Session) -> Result<()> {
        anyhow::ensure!(
            !self.compact
                || session
                    .available_commands()
                    .iter()
                    .any(|(name, _)| name == "compact"),
            "The resumed OpenCode session does not advertise /compact"
        );
        if let Some(id) = self.fallback {
            super::steering::save_delivery(
                &self.app_tx,
                self.identity,
                id,
                crate::acp::Delivery::Dispatched,
            )
            .await?;
        }
        Ok(())
    }
    async fn primary_response(&mut self, status: crate::acp::Delivery) -> Result<()> {
        if let Some(id) = self.fallback.take() {
            let outcome = match status {
                crate::acp::Delivery::Accepted => crate::acp::Delivery::Queued,
                crate::acp::Delivery::Queued | crate::acp::Delivery::NotSent => {
                    crate::acp::Delivery::NotSent
                }
                _ => crate::acp::Delivery::Unconfirmed,
            };
            super::steering::save_delivery(&self.app_tx, self.identity, id, outcome).await?;
        }
        Ok(())
    }
    async fn prompt_sent(&mut self) -> Result<()> {
        self.tools = LiveTools::default();
        self.app_tx
            .send(codex_session_event_message(
                self.identity,
                CodexSessionEvent::PromptSent,
            ))
            .map_err(|_| anyhow!("Forgra session owner closed"))?;
        if let Some(marker) = self.marker.take() {
            self.persist_event(&marker)?;
        }
        Ok(())
    }
    fn live_tool(&mut self, update: &serde_json::Value) {
        if let Some(count) = self.tools.acp(update) {
            let _ = self.app_tx.send(codex_session_event_message(
                self.identity,
                CodexSessionEvent::ActiveTools(count),
            ));
        }
    }
    fn progress(&mut self, update: crate::agent_progress::Update) {
        let _ = self.app_tx.send(codex_session_event_message(
            self.identity,
            CodexSessionEvent::Progress(update),
        ));
    }
    async fn usage(
        &mut self,
        usage: StepUsageMetrics,
        records: &[RequestUsageRecord],
    ) -> Result<()> {
        let (persisted, receipt) = tokio::sync::oneshot::channel();
        self.app_tx
            .send(codex_session_event_message(
                self.identity,
                CodexSessionEvent::UsageUpdated {
                    usage,
                    request_usage: records.to_vec(),
                    persisted: Some(persisted),
                },
            ))
            .context("chat usage receiver closed")?;
        receipt.await.context("chat usage was not saved")?
    }
    fn event(&mut self, event: TranscriptEvent) -> Result<()> {
        self.persist_event(&event)?;
        if self.marker.is_some() {
            return self
                .app_tx
                .send(codex_session_event_message(
                    self.identity,
                    CodexSessionEvent::OpenCodeStartupNotice(event),
                ))
                .context("chat startup notice receiver closed");
        }
        push_persisted_event(
            &self.writer.markdown,
            &self.output_buffer,
            self.identity.turn_generation,
            event,
        );
        Ok(())
    }
    fn immediate_answer(&mut self, dialog: &AcpDialog) -> Result<Option<serde_json::Value>> {
        Ok(dialog.automatic.clone())
    }
    fn question(&mut self, dialog: &AcpDialog) -> Result<PendingAnswer> {
        let dialog = dialog.clone();
        let identity = self.identity;
        let tx = self.app_tx.clone();
        let token = self.cancellation_token.clone();
        let auto_answer = self.options.question_auto_answer.auto_answers_recommended();
        Ok(Box::pin(async move {
            let auto_tx = tx.clone();
            dialog
                .interact_with_policy(
                    auto_answer,
                    |mut q| {
                        acp::tag_question_request(&mut q.question);
                        ask_codex_session_question(q, identity, token.clone(), tx.clone())
                    },
                    move |q, answer| {
                        let (event, text) =
                            crate::user_questions::auto_answer_exchange(&q, &answer);
                        let _ = auto_tx.send(codex_session_event_message(
                            identity,
                            CodexSessionEvent::AutoAnsweredTranscript {
                                event: Box::new(event),
                            },
                        ));
                        let _ = auto_tx.send(codex_session_event_message(
                            identity,
                            CodexSessionEvent::AutoAnsweredQuestion { answer: text },
                        ));
                        Ok(())
                    },
                )
                .await
        }))
    }
}

fn persistent_pair(
    request: &OpenCodePromptRequest,
    generation: u64,
    shared: Arc<Mutex<BgShared>>,
    question_auto_answer: Arc<AtomicBool>,
) -> (OwnedChatHost, OpenCodeBackgroundSink) {
    let writer = CodexSessionLogWriter::open(&request.log_paths).expect("OpenCode chat log");
    let host = OwnedChatHost {
        tools: LiveTools::default(),
        compact: request.compact,
        fallback: request.fallback,
        identity: request.identity,
        state_dir: request.state_dir.to_owned(),
        options: request.options.clone(),
        cancellation_token: request.cancellation.clone(),
        output_buffer: request.output_buffer.clone(),
        app_tx: request.app_tx.clone(),
        writer,
        marker: launch_prompt_marker(request.identity.turn_generation, &request.options),
        live_usage: request.live_handle.clone(),
        opencode_warning_emitted: request.opencode_warning_emitted,
    };
    let sink = OpenCodeBackgroundSink {
        tab_id: request.identity.tab_id,
        session_id: request.identity.session_id,
        identity: request.identity,
        generation,
        app_tx: request.app_tx.clone(),
        state_dir: request.state_dir.to_owned(),
        shared,
        question_auto_answer,
    };
    (host, sink)
}

struct RequestParams {
    identity: CodexSessionTurnIdentity,
    app_tx: mpsc::UnboundedSender<TuiMessage>,
    cwd: Utf8PathBuf,
    state_dir: Utf8PathBuf,
    session_file: Utf8PathBuf,
    resume: bool,
    options: InteractiveLaunchOptions,
    approval: crate::harness_adapters::approval::Resolution,
    read_only: bool,
    plan: bool,
    prompt: String,
    environment: crate::project_environment::ProjectCommandEnvironment,
    cancellation: CancellationToken,
    steer: Option<mpsc::UnboundedReceiver<Steer>>,
    fallback: Option<Uuid>,
    output_buffer: SharedCodexSessionOutputBuffer,
    log_paths: CodexSessionLogPaths,
    live_handle: Option<crate::acp::live_usage::LiveUsageHandle>,
    posture: LaunchPosture,
    opencode_warning_emitted: bool,
}

impl RequestParams {
    fn build(&mut self) -> OpenCodePromptRequest {
        OpenCodePromptRequest {
            identity: self.identity,
            app_tx: self.app_tx.clone(),
            cwd: self.cwd.clone(),
            state_dir: self.state_dir.clone(),
            session_file: self.session_file.clone(),
            resume: self.resume,
            options: self.options.clone(),
            approval: self.approval.clone(),
            read_only: self.read_only,
            plan: self.plan,
            prompt: self.prompt.clone(),
            images: self.options.image_attachments.clone(),
            environment: self.environment.clone(),
            cancellation: self.cancellation.clone(),
            steer: self.steer.take(),
            fallback: self.fallback,
            compact: self.options.compact,
            output_buffer: self.output_buffer.clone(),
            log_paths: self.log_paths.clone(),
            live_handle: self.live_handle.clone(),
            posture: self.posture.clone(),
            opencode_warning_emitted: self.opencode_warning_emitted,
        }
    }
}

async fn stop_cancelled_host(
    handle: Option<&OpenCodeChatHost>,
    launch_host: Option<&OpenCodeChatHost>,
) {
    if let Some(host) = handle.or(launch_host) {
        let _ = host.shutdown().await;
    }
}

pub(super) async fn run_acp_chat_persistent(
    mut launch: CodexSessionTurnLaunch,
    app_tx: mpsc::UnboundedSender<TuiMessage>,
    handoff: bool,
) -> Result<CodexSessionEvent> {
    let writer = CodexSessionLogWriter::open(&launch.log_paths)?;
    let context = CodexSessionTurnContext {
        evidence: None,
        harness: launch.harness,
        ask: None,
        identity: launch.identity,
        base_dir: &launch.cwd,
        state_dir: &launch.state_dir,
        options: &launch.options,
        cancellation_token: launch.cancellation_token.clone(),
        output_buffer: &launch.output_buffer,
        app_tx: app_tx.clone(),
    };
    let path = super::acp_chat::session_file(&launch.state_dir, launch.identity.session_id);
    let live_usage = launch.live_usage_store.as_ref().map(|store| {
        store.register_with_provider(
            super::interactive_turn_live_key(
                launch.identity.session_id,
                launch.identity.turn_index,
            ),
            crate::acp::provider::Provider::OpenCode,
            launch.options.harness_options.model.clone(),
        )
    });
    let live_handle = live_usage
        .as_ref()
        .map(|registration| registration.handle.clone());
    let mut host = super::acp_chat::ChatHost {
        tools: LiveTools::default(),
        compact: launch.options.compact,
        fallback: launch.fallback,
        context,
        writer,
        marker: launch_prompt_marker(launch.identity.turn_generation, &launch.options),
        pending_ask: None,
        opencode_warning_emitted: launch.opencode_warning_emitted,
        live_usage: live_handle.clone(),
    };
    let options = launch.options.clone();
    let (approval, read_only) = launch.options.turn_approval();
    let resume = !handoff && (launch.thread_id.is_some() || path.try_exists()?);
    let proposing = !options.provider_command && is_plan_request(&options);
    let mut prompt = if options.compact {
        "/compact".to_owned()
    } else {
        crate::skills::apply_skill_prompt(
            launch.harness.harness_kind(),
            options.skill.as_deref(),
            &options.prompt,
        )
    };
    if proposing {
        prompt.push_str("\n\nEnclose the complete final proposed plan in <proposed_plan>...</proposed_plan>. Never use these tags for questions, progress updates or ordinary replies.");
    }
    let build_turn = |resume, steer| acp::Turn {
        approval: approval.clone(),
        cwd: &launch.cwd,
        repo_temp_root: Some(launch.state_dir.as_path()),
        environment: &launch.project_environment,
        options: &launch.options.harness_options,
        read_only,
        plan: launch.options.preset == InteractivePreset::Plan,
        prompt: "",
        images: &[],
        resume,
        session_file: Some(&path),
        cancellation: launch.cancellation_token.clone(),
        steer,
    };
    let posture = launch_posture(&build_turn(resume, None), &host)?;
    // Resolve the host lease under the required posture.
    let mut handle: Option<OpenCodeChatHost> = None;
    if let Some(existing) = &launch.opencode_host {
        let snapshot = existing.snapshot();
        let dead = matches!(
            snapshot.status,
            crate::acp::chat_host::HostStatus::Failed | crate::acp::chat_host::HostStatus::Stopped
        );
        if !dead && snapshot.posture.as_ref() == Some(&posture) {
            handle = Some(existing.clone());
        } else if !dead
            && (snapshot.background_active
                || snapshot.pending_dialog
                || snapshot.background_tools > 0)
        {
            let (responder, response) = tokio::sync::oneshot::channel();
            let labels = if snapshot.background_labels.is_empty() {
                "background work".to_owned()
            } else {
                snapshot.background_labels.join(", ")
            };
            app_tx
                .send(codex_session_event_message(
                    launch.identity,
                    CodexSessionEvent::OpenCodePostureSwitch {
                        generation: existing.generation(),
                        summary: format!(
                            "OpenCode background work ({labels}) is running under different launch settings. Stop it and switch, or cancel and keep it running."
                        ),
                        responder,
                    },
                ))
                .context("session owner closed")?;
            match response.await {
                Ok(true) => {
                    let _ = existing.shutdown().await;
                }
                _ => {
                    anyhow::bail!(
                        "Message not sent: OpenCode background work is still running under the previous launch settings. Resend when ready or stop the background work."
                    );
                }
            }
        } else if !dead {
            let _ = existing.shutdown().await;
        }
    }
    let mut params = RequestParams {
        identity: launch.identity,
        app_tx: app_tx.clone(),
        cwd: launch.cwd.clone(),
        state_dir: launch.state_dir.clone(),
        session_file: path.clone(),
        resume,
        options: options.clone(),
        approval: approval.clone(),
        read_only,
        plan: launch.options.preset == InteractivePreset::Plan,
        prompt,
        environment: launch.project_environment.clone(),
        cancellation: launch.cancellation_token.clone(),
        steer: launch.steer.take(),
        fallback: launch.fallback,
        output_buffer: launch.output_buffer.clone(),
        log_paths: launch.log_paths.clone(),
        live_handle,
        posture: posture.clone(),
        opencode_warning_emitted: launch.opencode_warning_emitted,
    };
    let journal_path = background_journal_path(&launch.state_dir, launch.identity.session_id);
    let mut attempt = 0u32;
    let outcome = loop {
        attempt += 1;
        let request = params.build();
        let (mut ack_rx, mut outcome_rx) = match &handle {
            Some(existing) => {
                existing.set_question_auto_answer(options.question_auto_answer);
                match existing.prompt(request) {
                    Ok(pair) => pair,
                    Err(error) => {
                        if attempt >= 2 {
                            return Err(error);
                        }
                        handle = None;
                        continue;
                    }
                }
            }
            None => {
                let generation = next_host_generation();
                let records = read_background_journal(&journal_path);
                let seen = seen_background(&records);
                let shared = Arc::new(Mutex::new(BgShared {
                    journal_path: journal_path.clone(),
                    seq: seen.journal_records,
                    token: CancellationToken::new(),
                }));
                let factory_shared = shared.clone();
                let question_auto_answer = Arc::new(AtomicBool::new(
                    options.question_auto_answer.auto_answers_recommended(),
                ));
                let factory_auto_answer = question_auto_answer.clone();
                let factory = move |req: &OpenCodePromptRequest| {
                    persistent_pair(
                        req,
                        generation,
                        factory_shared.clone(),
                        factory_auto_answer.clone(),
                    )
                };
                let (raw, ack, outcome) = acp::chat_host::spawn_chat_host(
                    factory,
                    request,
                    posture.clone(),
                    generation,
                    seen,
                );
                let wrapped = OpenCodeChatHost {
                    handle: raw,
                    generation,
                    shared,
                    question_auto_answer,
                };
                app_tx
                    .send(codex_session_event_message(
                        launch.identity,
                        CodexSessionEvent::OpenCodeHostStarted {
                            host: wrapped.clone(),
                            generation,
                        },
                    ))
                    .context("session owner closed")?;
                handle = Some(wrapped);
                (ack, outcome)
            }
        };
        let accepted = tokio::select! {
            _ = launch.cancellation_token.cancelled() => {
                stop_cancelled_host(handle.as_ref(), launch.opencode_host.as_ref()).await;
                return Ok(CodexSessionEvent::Stopped);
            }
            accepted = &mut ack_rx => accepted.is_ok(),
        };
        if !accepted {
            let startup_result = tokio::select! {
                _ = launch.cancellation_token.cancelled() => {
                    stop_cancelled_host(handle.as_ref(), launch.opencode_host.as_ref()).await;
                    return Ok(CodexSessionEvent::Stopped);
                }
                result = &mut outcome_rx => result,
            };
            match startup_result {
                Ok(Err(error)) => {
                    if launch.cancellation_token.is_cancelled() {
                        stop_cancelled_host(handle.as_ref(), launch.opencode_host.as_ref()).await;
                        return Ok(CodexSessionEvent::Stopped);
                    }
                    let message = format!("{error:#}");
                    if message.contains(HOST_CRASHED_BEFORE_DISPATCH) && attempt < 2 {
                        handle = None;
                        continue;
                    }
                    return Err(error);
                }
                Ok(Ok(_)) => {
                    anyhow::bail!("OpenCode chat host failed to start");
                }
                Err(_) => {
                    if attempt >= 2 {
                        anyhow::bail!("OpenCode chat host failed to start");
                    }
                    handle = None;
                    continue;
                }
            }
        }
        let result = tokio::select! {
            _ = launch.cancellation_token.cancelled() => {
                stop_cancelled_host(handle.as_ref(), launch.opencode_host.as_ref()).await;
                return Ok(CodexSessionEvent::Stopped);
            }
            result = &mut outcome_rx => result,
        };
        match result {
            Ok(Ok(outcome)) => break outcome,
            Ok(Err(error)) => {
                if launch.cancellation_token.is_cancelled() {
                    stop_cancelled_host(handle.as_ref(), launch.opencode_host.as_ref()).await;
                    return Ok(CodexSessionEvent::Stopped);
                }
                let message = format!("{error:#}");
                if message.contains(HOST_CRASHED_BEFORE_DISPATCH) && attempt < 2 {
                    handle = None;
                    continue;
                }
                if message.contains(STEERED_INTO_BACKGROUND) {
                    return Ok(CodexSessionEvent::SteeredIntoBackground);
                }
                if let Some(rest) = message.strip_prefix(HOST_CRASHED_AFTER_ACCEPT) {
                    let rest = rest.trim_start_matches(": ").trim();
                    anyhow::bail!(
                        "OpenCode chat host crashed; the message may have been sent and was not resent. {rest}"
                    );
                }
                return Err(error);
            }
            Err(_) => {
                if launch.cancellation_token.is_cancelled() {
                    stop_cancelled_host(handle.as_ref(), launch.opencode_host.as_ref()).await;
                    return Ok(CodexSessionEvent::Stopped);
                }
                anyhow::bail!(
                    "OpenCode chat host closed; the message may have been sent and was not resent"
                );
            }
        }
    };
    if launch.cancellation_token.is_cancelled() {
        stop_cancelled_host(handle.as_ref(), launch.opencode_host.as_ref()).await;
        drop(handle);
        drop(live_usage);
        return Ok(CodexSessionEvent::Stopped);
    }
    drop(handle);
    drop(live_usage);
    persist_codex_session_terminal_success(
        &host.context,
        &mut host.writer,
        outcome.usage,
        outcome.request_usage,
        proposing.then(|| proposed_plan(&outcome.text)).flatten(),
        Some(ReplyCandidate::agent(&outcome.text)),
    )
}

fn bg_generation_ok(tab: &CodexSessionTab, generation: u64) -> bool {
    match &tab.opencode_host {
        Some(host) => {
            host.generation() == generation
                || (generation > host.generation()
                    && matches!(
                        host.snapshot().status,
                        crate::acp::chat_host::HostStatus::Failed
                            | crate::acp::chat_host::HostStatus::Stopped
                    ))
        }
        // Before the first OpenCodeHostStarted event arrives, allow only a
        // generation newer than the last host this tab closed.
        None => generation > tab.opencode_closed_generation,
    }
}

impl TuiApp {
    pub(super) fn dispatch_next_queued_opencode_turn(
        &mut self,
        tab_id: u64,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        let Some(session_id) = self
            .codex_session_tab_ref_by_id(tab_id)
            .map(|tab| tab.session_id)
        else {
            return;
        };
        let warning_emitted = self
            .interactive_sessions
            .iter()
            .find(|record| record.id == session_id)
            .is_some_and(|record| record.opencode_warning_emitted());
        let live_usage_store = self.live_acp_usage.clone();
        let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) else {
            return;
        };
        if tab.status.is_running() || tab.queued_turns.is_empty() {
            return;
        }
        if let Some(launch) = prepare_next_queued_codex_session_turn_with_store(
            tab_id,
            tab,
            Some(live_usage_store),
            warning_emitted,
        ) {
            spawn_codex_session_turn(launch, app_tx.clone());
        }
    }

    pub(super) fn handle_opencode_background_event(
        &mut self,
        tab_id: u64,
        event: CodexSessionEvent,
    ) {
        match event {
            CodexSessionEvent::OpenCodeHostStarted { host, generation } => {
                if host.generation() == generation
                    && let Some(tab) = self.codex_session_tab_mut_by_id(tab_id)
                    && generation > tab.opencode_closed_generation
                {
                    tab.opencode_host = Some(host);
                    tab.opencode_background.failed = None;
                    tab.opencode_background.dialogs.clear();
                    tab.opencode_background.dialog_keys.clear();
                    tab.opencode_background.pending_dialog = false;
                }
            }
            CodexSessionEvent::OpenCodeBackgroundState {
                generation,
                active,
                tools,
                labels,
                pending_dialog,
                failed,
                session,
            } => {
                let outcome = {
                    let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) else {
                        return;
                    };
                    if !bg_generation_ok(tab, generation) {
                        return;
                    }
                    let prev_active =
                        tab.opencode_background.active || tab.opencode_background.tools > 0;
                    let had_dialogs = !tab.opencode_background.dialogs.is_empty();
                    let was_failed = tab.opencode_background.failed.is_some();
                    tab.opencode_background.active = active;
                    tab.opencode_background.tools = tools;
                    tab.opencode_background.labels = labels;
                    tab.opencode_background.pending_dialog = pending_dialog;
                    tab.opencode_background.failed = failed.clone();
                    if let Some(session) = session {
                        tab.acp_settings = Some(session);
                    }
                    let withdrawn = !pending_dialog && had_dialogs;
                    if withdrawn {
                        tab.opencode_background.dialogs.clear();
                        tab.opencode_background.dialog_keys.clear();
                    }
                    let dispatch = prev_active
                        && !active
                        && tools == 0
                        && failed.is_none()
                        && !tab.status.is_running()
                        && tab.opencode_host.is_some();
                    let recover_queued = failed.is_some() && !was_failed;
                    (withdrawn, dispatch, recover_queued)
                };
                if outcome.2 {
                    self.recover_queued_inputs(tab_id);
                }
                if let Some(failed) = &failed {
                    self.status_message = Some(format!(
                        "OpenCode background host failed: {failed}. Your next message will start a new host."
                    ));
                } else if outcome.0 {
                    self.status_message = Some("OpenCode background question withdrawn".into());
                }
                if outcome.1
                    && let Some(tx) = self.runtime_tx.clone()
                {
                    self.dispatch_next_queued_opencode_turn(tab_id, &tx);
                }
            }
            CodexSessionEvent::OpenCodeBackground { generation, record } => {
                if record.kind == BackgroundKind::Usage
                    && !record.requests.is_empty()
                    && let Some(tab) = self.codex_session_tab_ref_by_id(tab_id)
                    && bg_generation_ok(tab, generation)
                {
                    let session_id = tab.session_id;
                    let requests = record.requests.clone();
                    self.update_interactive_session(session_id, |session| {
                        for request in requests {
                            if let Some(existing) =
                                session.background_usage.iter_mut().find(|existing| {
                                    existing.turn_id == request.turn_id
                                        && existing.provider == request.provider
                                })
                            {
                                *existing = request;
                            } else {
                                session.background_usage.push(request);
                            }
                        }
                    });
                }
                let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) else {
                    return;
                };
                if !bg_generation_ok(tab, generation) {
                    return;
                }
                Self::apply_background_record(tab, &record);
            }
            CodexSessionEvent::OpenCodeBackgroundQuestion {
                generation,
                dialog_key,
                restored_indices,
                explain,
                question,
                options,
                kind,
                answer_sender,
                ..
            } => {
                let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) else {
                    return;
                };
                if !bg_generation_ok(tab, generation) {
                    return;
                }
                tab.opencode_background
                    .dialogs
                    .push_back(CodexSessionPendingQuestion {
                        restored_indices,
                        explain,
                        question,
                        options,
                        kind,
                        answer_sender,
                    });
                tab.opencode_background.dialog_keys.push_back(dialog_key);
                tab.opencode_background.pending_dialog = true;
            }
            CodexSessionEvent::OpenCodeSteerDelivery {
                session,
                id,
                status,
                revoked,
                ..
            } => {
                self.handle_opencode_steer_delivery(tab_id, session, id, status, revoked);
            }
            CodexSessionEvent::OpenCodePostureSwitch {
                generation,
                summary,
                responder,
            } => {
                let stale = self
                    .codex_session_tab_ref_by_id(tab_id)
                    .and_then(|tab| tab.opencode_host.as_ref())
                    .is_none_or(|host| host.generation() != generation);
                if stale {
                    let _ = responder.send(false);
                    return;
                }
                self.pending_opencode_posture_switch = Some((tab_id, responder));
                self.confirmation =
                    Some((summary, ConfirmAction::OpenCodePostureSwitch { tab_id }));
            }
            other => {
                let _ = other;
            }
        }
    }

    fn apply_background_record(tab: &mut CodexSessionTab, record: &BackgroundRecord) {
        match record.kind {
            BackgroundKind::Message => {
                let event = record.transcript_event();
                let event_status = match &event {
                    TranscriptEvent::ToolOutput { status, .. } => status.clone(),
                    _ => None,
                };
                if record.body.is_empty() {
                    tab.opencode_background
                        .seen_messages
                        .entry(record.item.clone())
                        .or_default();
                    if tab.semantic_transcript.update_rev_matching(
                        |event| {
                            matches!(
                                event,
                                TranscriptEvent::ToolOutput {
                                    method: Some(method),
                                    item_id: Some(id),
                                    ..
                                } if method == "opencode/background" && id == &record.item
                            )
                        },
                        |event| {
                            if let TranscriptEvent::ToolOutput {
                                status: existing, ..
                            } = event
                                && *existing != event_status
                            {
                                *existing = event_status.clone();
                                true
                            } else {
                                false
                            }
                        },
                    ) == Some(true)
                    {
                        tab.semantic_transcript_version =
                            tab.semantic_transcript_version.wrapping_add(1);
                    }
                    return;
                }
                tab.opencode_background
                    .seen_messages
                    .entry(record.item.clone())
                    .or_default()
                    .push_str(&record.body);
                let existing = tab.semantic_transcript.iter().rposition(|candidate| {
                    matches!(
                        candidate,
                        TranscriptEvent::ToolOutput {
                            method: Some(method),
                            item_id: Some(id),
                            ..
                        } if method == "opencode/background" && id == &record.item
                    )
                });
                if let Some(index) = existing {
                    tab.semantic_transcript.update_at(index, |event| {
                        if let TranscriptEvent::ToolOutput { body, status, .. } = event {
                            body.push_str(&record.body);
                            *status = event_status;
                        }
                    });
                    tab.semantic_transcript_version =
                        tab.semantic_transcript_version.wrapping_add(1);
                } else {
                    append_codex_session_semantic_event(tab, event);
                }
            }
            BackgroundKind::Tool | BackgroundKind::Usage | BackgroundKind::Image => {
                let event = record.transcript_event();
                if tab
                    .semantic_transcript
                    .update_rev_matching(
                        |e| {
                            e.item_id() == Some(record.item.as_str())
                                && matches!(e, TranscriptEvent::ToolOutput { method: Some(m), .. } if m == "opencode/background")
                        },
                        |existing| {
                            *existing = event.clone();
                            true
                        },
                    )
                    .is_some()
                {
                    tab.semantic_transcript_version =
                        tab.semantic_transcript_version.wrapping_add(1);
                } else {
                    append_codex_session_semantic_event(tab, event);
                }
            }
            BackgroundKind::Dialog => {
                if record.status.is_terminal() {
                    append_codex_session_semantic_event(tab, record.transcript_event());
                }
            }
            BackgroundKind::Injected | BackgroundKind::Notice => {
                if !record.body.is_empty() || record.kind == BackgroundKind::Injected {
                    append_codex_session_semantic_event(tab, record.transcript_event());
                }
            }
        }
    }

    fn handle_opencode_steer_delivery(
        &mut self,
        tab_id: u64,
        session_id: Uuid,
        id: Uuid,
        status: crate::acp::Delivery,
        revoked: bool,
    ) {
        use crate::acp::Delivery::*;
        let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) else {
            return;
        };
        if tab.session_id != session_id {
            return;
        }
        let Some(pos) = tab
            .opencode_background
            .steering
            .iter()
            .position(|submission| submission.id == id)
        else {
            return;
        };
        if revoked {
            let submission = tab.opencode_background.steering.remove(pos);
            if let Some(input) = submission.input {
                if let Some(state) = self.chat_input_mut(session_id) {
                    state.failed_inputs.push(input);
                } else {
                    self.composer.failed_inputs.push(input);
                }
                self.status_message =
                    Some("OpenCode authorization changed; message not sent".into());
                self.error_message = Some(
                    "OpenCode authorization changed. Restore the message with Ctrl+R and resend."
                        .into(),
                );
            }
            return;
        }
        match status {
            Accepted => {
                tab.opencode_background.steering.remove(pos);
            }
            Queued | NotSent => {
                let (submission, session_id, harness) = {
                    let submission = tab.opencode_background.steering.remove(pos);
                    (submission, tab.session_id, tab.harness)
                };
                let turn_index = self.add_interactive_session_pending_turn(
                    session_id,
                    submission.options.harness_options.model.clone(),
                    None,
                    requested_effort(harness, &submission.options),
                    Some(submission.replay.clone()),
                    false,
                );
                let dispatch = {
                    let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) else {
                        return;
                    };
                    match turn_index {
                        Some(turn_index) => {
                            tab.queued_turns
                                .push_back_with_turn_index(submission.options, Some(turn_index))
                                .input = submission.input;
                            !tab.opencode_background.active && !tab.status.is_running()
                        }
                        None => false,
                    }
                };
                if turn_index.is_none() {
                    self.error_message = Some("Could not persist queued OpenCode prompt".into());
                    return;
                }
                self.status_message =
                    Some("queued OpenCode prompt (background work running)".into());
                if dispatch && let Some(tx) = self.runtime_tx.clone() {
                    self.dispatch_next_queued_opencode_turn(tab_id, &tx);
                }
            }
            Unconfirmed => {
                let event = if let Some(submission) = tab.opencode_background.steering.get_mut(pos)
                {
                    submission.status = Unconfirmed;
                    Some(submission.unconfirmed_event())
                } else {
                    None
                };
                if let Some(event) = event {
                    append_codex_session_semantic_event(tab, event);
                }
                self.status_message =
                    Some("OpenCode steering unconfirmed; message not resent".into());
            }
            _ => {}
        }
    }

    /// Attempt to steer a new user message into active OpenCode background
    /// work. Returns true when the message was handed to the host (the
    /// outcome arrives asynchronously, possibly converting to a queued
    /// turn); false when it should queue in the ordinary way.
    pub(super) fn try_opencode_background_steer(
        &mut self,
        tab_id: u64,
        host: &OpenCodeChatHost,
        options: &InteractiveLaunchOptions,
        replay: &InteractiveLaunchOptions,
        mut input: FailedChatInput,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        if options.compact
            || options.provider_command
            || options.skill.is_some()
            || !options.text_files.is_empty()
            || options.prompt.trim_start().starts_with('/')
        {
            return false;
        }
        let snapshot = host.snapshot();
        if !snapshot.steering {
            return false;
        }
        let Some(tab) = self.codex_session_tab_ref_by_id(tab_id) else {
            return false;
        };
        if tab.acp_settings.as_ref().and_then(|session| session.images) == Some(false)
            && !options.image_attachments.is_empty()
        {
            return false;
        }
        let Some(session_id) = self
            .interactive_sessions
            .iter()
            .find(|record| record.id == tab.session_id)
            .and_then(|record| {
                record
                    .turns
                    .iter()
                    .rev()
                    .find_map(|turn| turn.acp_launch.clone())
            })
            .map(|_| tab.session_id)
        else {
            return false;
        };
        let last_launch = self
            .interactive_sessions
            .iter()
            .find(|record| record.id == session_id)
            .and_then(|record| {
                record
                    .turns
                    .iter()
                    .rev()
                    .find_map(|turn| turn.acp_launch.clone())
            });
        let Some(last_launch) = last_launch else {
            return false;
        };
        if !super::steering::same_policy(options, &last_launch)
            || options.preset != last_launch.preset
            || options.harness_options.model != last_launch.harness_options.model
            || options.harness_options.effort != last_launch.harness_options.effort
            || options.harness_options.opencode_agent != last_launch.harness_options.opencode_agent
            || options.harness_options.approval_policy
                != last_launch.harness_options.approval_policy
            || options.harness_options.codex_sandbox != last_launch.harness_options.codex_sandbox
        {
            return false;
        }
        input.remember_turn(options);
        let submission = OpenCodeBgSteer {
            id: Uuid::new_v4(),
            options: options.clone(),
            replay: replay.clone(),
            input: Some(input),
            status: crate::acp::Delivery::Pending,
        };
        let submission_id = submission.id;
        let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) else {
            return false;
        };
        tab.opencode_background.steering.push(submission);
        let steer = Steer {
            id: submission_id,
            prompt: options.prompt.clone(),
            images: options.image_attachments.clone(),
        };
        match host.steer(steer) {
            Ok(receiver) => {
                let tx = app_tx.clone();
                std::thread::spawn(move || {
                    let result = receiver
                        .blocking_recv()
                        .unwrap_or(SteerResult::Delivery(crate::acp::Delivery::Unconfirmed));
                    let (status, revoked) = match result {
                        SteerResult::Delivery(status) => (status, false),
                    };
                    let _ = tx.send(codex_session_event_message(
                        bg_identity(tab_id, session_id),
                        CodexSessionEvent::OpenCodeSteerDelivery {
                            session: session_id,
                            id: submission_id,
                            status,
                            revoked,
                        },
                    ));
                });
                true
            }
            Err(_) => {
                if let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) {
                    tab.opencode_background
                        .steering
                        .retain(|submission| submission.id != submission_id);
                }
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steer(status: crate::acp::Delivery) -> OpenCodeBgSteer {
        OpenCodeBgSteer {
            id: Uuid::new_v4(),
            options: InteractiveLaunchOptions {
                question_auto_answer: crate::harness_config::ModelQuestionMode::WaitForUser,
                skill_source: None,
                permissions: None,
                agent_selection: None,
                provider_command: false,
                text_files: vec![],
                review: None,
                compact: false,
                selections: None,
                native_thread: None,
                display_prompt: None,
                prompt: "steer".into(),
                skill: None,
                preset: InteractivePreset::Default,
                harness_options: Default::default(),
                image_attachments: vec![],
                submitted: None,
            },
            replay: InteractiveLaunchOptions {
                question_auto_answer: crate::harness_config::ModelQuestionMode::WaitForUser,
                skill_source: None,
                permissions: None,
                agent_selection: None,
                provider_command: false,
                text_files: vec![],
                review: None,
                compact: false,
                selections: None,
                native_thread: None,
                display_prompt: None,
                prompt: "steer".into(),
                skill: None,
                preset: InteractivePreset::Default,
                harness_options: Default::default(),
                image_attachments: vec![],
                submitted: None,
            },
            input: None,
            status,
        }
    }

    #[test]
    fn unconfirmed_steering_does_not_count_as_active_background_work() {
        let mut view = OpenCodeBackgroundView::default();
        view.steering.push(steer(crate::acp::Delivery::Unconfirmed));
        assert!(!view.has_active());
        view.steering.push(steer(crate::acp::Delivery::Pending));
        assert!(view.has_active());
    }

    #[test]
    fn unconfirmed_steer_event_uses_unified_status_and_image_placement() {
        use crate::tui::config::ThemePalette;
        use crate::tui::transcript::render_semantic_transcript;
        use crate::workflows::types::HarnessImageAttachment;

        let mut submission = steer(crate::acp::Delivery::Unconfirmed);
        let event = submission.unconfirmed_event();
        let TranscriptEvent::ToolOutput {
            method, name, body, ..
        } = &event
        else {
            panic!("expected steering event");
        };
        assert_eq!(method.as_deref(), Some("forgra/steer"));
        assert_eq!(name.as_deref(), Some("Unconfirmed"));
        assert_eq!(body, "Unconfirmed - steer");

        let image = HarnessImageAttachment {
            name: "one.png".into(),
            path: "one.png".into(),
            mime_type: "image/png".into(),
            width: 1,
            height: 1,
            size_bytes: 4,
        };
        submission.options.image_attachments = vec![image.clone(), image];
        assert_eq!(
            submission.unconfirmed_event().body(),
            "Unconfirmed - steer [2 image(s)]"
        );
        submission.options.prompt = "rendered template".into();
        submission.options.display_prompt = Some("steer".into());
        assert_eq!(
            submission.unconfirmed_event().body(),
            "Unconfirmed - steer [2 image(s)]"
        );
        submission.options.display_prompt = None;
        submission.options.prompt.clear();
        assert_eq!(
            submission.unconfirmed_event().body(),
            "Unconfirmed - [2 image(s)]"
        );

        let palette = ThemePalette::default();
        let render = render_semantic_transcript(
            std::slice::from_ref(&submission.unconfirmed_event()),
            &Default::default(),
            palette,
        );
        let line = &render.text.lines[0];
        assert_eq!(line.spans[0].content, "↪ ");
        assert_eq!(line.spans[0].style.fg, Some(palette.warning));
        assert_eq!(line.spans[1].content, "Unconfirmed - ");
        assert_eq!(line.spans[1].style.fg, Some(palette.warning));
        assert_eq!(line.spans[2].content, "[2 image(s)]");
        assert_eq!(line.spans[2].style.fg, Some(palette.text));
    }
}
