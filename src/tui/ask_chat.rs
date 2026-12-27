use super::*;
use crate::artifacts::{
    HarnessInvocationStatus, StepHarnessInvocationSummary, StepStatus, TranscriptEvent,
};
use crate::codex_process_pool::normalize_codex_process_cwd;
use crate::path_containment::ContainmentRoots;

const HISTORY_BUDGET: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AskKey {
    pub task: Uuid,
    pub sequence: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AskSession {
    pub key: AskKey,
    pub settings: HarnessOptions,
    pub thread_id: Option<String>,
    // Zero means that the original Ask and this chat share a provider thread.
    pub first_turn: u32,
    pub launches: BTreeMap<u32, InteractiveLaunchOptions>,
    pub notices: BTreeMap<u32, String>,
}

pub(super) fn ask_execution(metadata: &TaskMetadata) -> Option<AskKey> {
    let step = metadata.step("ask")?;
    let execution = metadata.latest_step_execution("ask")?;
    (metadata.is_user_ask()
        && metadata.status == TaskStatus::Completed
        && metadata.steps.len() == 1
        && step.status == StepStatus::Completed
        && step.mode == StepMode::ReadOnly
        && step.artifact.is_some()
        && execution.completed_at.is_some()
        && execution.attempt == step.attempts)
        .then_some(AskKey {
            task: metadata.id,
            sequence: execution.sequence,
        })
}

// Execution numbers start at one. Reserve zero for a local report written
// before Explain completed, without creating a workflow execution.
fn report_execution(store: &ArtifactStore, metadata: &TaskMetadata) -> Option<AskKey> {
    crate::diagnostic::origin(metadata)?;
    crate::diagnostic::validate_graph(metadata).ok()?;
    if !matches!(
        metadata.status,
        TaskStatus::Failed | TaskStatus::Blocked | TaskStatus::Completed
    ) || !store.root().join(crate::task_runner::fix::REPORT).is_file()
    {
        return None;
    }
    Some(AskKey {
        task: metadata.id,
        sequence: metadata
            .latest_step_execution("ask")
            .filter(|e| e.completed_at.is_some())
            .map_or(0, |e| e.sequence),
    })
}

pub(super) fn ask_executions(metadata: &TaskMetadata) -> impl Iterator<Item = AskKey> + '_ {
    metadata
        .step_executions
        .iter()
        .filter(|e| metadata.is_user_ask() && e.step_id == "ask" && e.completed_at.is_some())
        .map(|e| AskKey {
            task: metadata.id,
            sequence: e.sequence,
        })
}

#[derive(Default)]
pub(super) struct AskImplementation {
    pub background: String,
    pub exchanges: usize,
    pub omitted: usize,
    pub images: Vec<ComposerImageAttachment>,
    pub files: Vec<opencode::Snapshot>,
    pub missing: usize,
}

impl AskImplementation {
    fn add_image(&mut self, image: &HarnessImageAttachment, path: Result<Utf8PathBuf>) {
        let read = || -> Result<_> {
            anyhow::ensure!(
                self.images.len() < COMPOSER_IMAGE_ATTACHMENT_LIMIT
                    && image.size_bytes <= COMPOSER_IMAGE_ATTACHMENT_MAX_BYTES as u64
                    && image.mime_type == "image/png",
                "Unsupported image"
            );
            let path = path?;
            anyhow::ensure!(
                fs::metadata(&path)?.len() == image.size_bytes,
                "Changed image"
            );
            let expected = image
                .path
                .file_stem()
                .and_then(|s| s.split_once("-sha256-"))
                .context("Missing image digest")?
                .1;
            let png_bytes = fs::read(path)?;
            anyhow::ensure!(
                crate::trust_store::sha256_hex(&png_bytes) == expected,
                "Changed image"
            );
            let dimensions = image::ImageReader::with_format(
                std::io::Cursor::new(&png_bytes),
                image::ImageFormat::Png,
            )
            .into_dimensions()?;
            anyhow::ensure!(dimensions == (image.width, image.height), "Changed image");
            Ok(ComposerImageAttachment {
                name: image.name.clone(),
                width: image.width,
                height: image.height,
                size_bytes: image.size_bytes,
                png_bytes,
            })
        };
        match read() {
            Ok(image) => self.images.push(image),
            Err(_) => self.missing += 1,
        }
    }
}

#[cfg(all(test, feature = "tui-harness-tests"))]
#[test]
fn ask_handoff_image_requires_matching_digest_even_for_same_size_png() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let path = root.join("image-01.png");
    let write = |color| {
        image::RgbaImage::from_pixel(1, 1, image::Rgba(color))
            .save(&path)
            .unwrap();
        fs::read(&path).unwrap()
    };
    let original = write([255, 0, 0, 255]);
    let mut image = HarnessImageAttachment {
        name: "image.png".into(),
        path: path.clone(),
        mime_type: "image/png".into(),
        width: 1,
        height: 1,
        size_bytes: original.len() as u64,
    };
    let mut context = AskImplementation::default();
    context.add_image(&image, Ok(path.clone()));
    let digest = crate::trust_store::sha256_hex(&original);
    image.path = format!("image-01-sha256-{digest}.png").into();
    context.add_image(&image, Ok(path.clone()));
    let replacement = write([0, 255, 0, 255]);
    assert_eq!(original.len(), replacement.len());
    context.add_image(&image, Ok(path));
    assert_eq!(context.missing, 2);
    assert_eq!(context.images.len(), 1);
    assert_eq!(context.images[0].png_bytes, original);
}

pub(super) fn conversation_reply(
    turn: &InteractiveSessionTurnRecord,
    events: &[TranscriptEvent],
    harness: InteractiveHarness,
) -> String {
    let mut reply = conversation_events(events, harness).into_owned();
    reply.retain(|e| native_prompt_text(e).is_none());
    turn.insert_steering_with(&mut reply, 0, |item| {
        if item.status != crate::acp::Delivery::Accepted {
            return None;
        }
        codex_session_answer_marker_event(
            turn.turn_generation.unwrap_or_default(),
            &item.launch.prompt,
        )
    });
    reply
        .into_iter()
        .filter_map(|e| match e {
            TranscriptEvent::ToolCall { method, params, .. }
                if method == crate::user_questions::EXCHANGE =>
            {
                let question = params["question"].as_str()?;
                let answer = params["answer"].as_str()?;
                Some(format!("\n\n{question}\n\nUser:\n{answer}\n\nAssistant:\n"))
            }
            TranscriptEvent::Agent { body } => Some(body),
            TranscriptEvent::ToolOutput {
                method: Some(method),
                body,
                ..
            } if method == super::transcript::CODEX_SESSION_ANSWER_METHOD => {
                Some(format!("\n\nUser:\n{body}\n\nAssistant:\n"))
            }
            _ => None,
        })
        .collect::<String>()
}

impl AskKey {
    pub(super) fn implementation_context(
        self,
        base: &Utf8Path,
        session: Uuid,
        generation: u64,
        proposal: &str,
    ) -> Result<AskImplementation> {
        use crate::log_redaction::redact_transcript_text as redact;
        let (store, metadata) = self.validated_task(base)?;
        let record = self.load(base)?.context("Missing Ask conversation")?;
        let ask = record.ask.as_ref().context("Missing Ask identity")?;
        anyhow::ensure!(
            record.id == session
                && record
                    .turns
                    .last()
                    .is_some_and(|t| t.turn_generation == Some(generation)
                        && t.status == InteractiveSessionTurnStatus::Completed
                        && ask
                            .launches
                            .get(&t.index)
                            .is_some_and(|l| l.preset == InteractivePreset::Plan)),
            "Stale Ask proposal"
        );
        let mut context = AskImplementation {
            background: format!(
                "Original Ask question\n{}\n\nOriginal Ask answer\n{}",
                redact(question(&metadata)),
                redact(&self.answer(&store)?)
            ),
            ..Default::default()
        };
        let proposal = redact(proposal);
        let mut history = Vec::new();
        let mut remaining = HISTORY_BUDGET;
        let completed = record
            .turns
            .iter()
            .rev()
            .filter(|t| t.status == InteractiveSessionTurnStatus::Completed);
        let total = completed.clone().count();
        for turn in completed {
            let launch = ask.launches.get(&turn.index).context("Missing Ask input")?;
            let events = self.plan_events(base, turn.index)?;
            let mut text = conversation_reply(turn, &events, record.harness);
            let prompt = launch.display_prompt.as_deref().unwrap_or(&launch.prompt);
            if record.harness != InteractiveHarness::Codex {
                text = text
                    .replace("<proposed_plan>", "")
                    .replace("</proposed_plan>", "");
            }
            let exchange = redact(&format!("\n\nUser\n{prompt}\n\nAssistant\n{text}"))
                .replace(&proposal, "[approved plan above]");
            if exchange.len() > remaining {
                break;
            }
            remaining -= exchange.len();
            history.push(exchange);
            for input in std::iter::once(launch).chain(
                turn.steering
                    .iter()
                    .filter(|s| s.status == crate::acp::Delivery::Accepted)
                    .map(|s| &s.launch),
            ) {
                for image in &input.image_attachments {
                    context.add_image(image, self.saved_image(base, image));
                }
                for file in &input.text_files {
                    if matches!(
                        record.harness,
                        InteractiveHarness::OpenCode | InteractiveHarness::Claude
                    ) && let Ok(copy) = file.copy_from_ask(base, self)
                    {
                        context.files.push(copy);
                        if opencode::validate(&context.files).is_ok() {
                            continue;
                        }
                        context.files.pop();
                    }
                    context.missing += 1;
                }
            }
        }
        if let Some(input) = metadata.input {
            for image in &input.image_attachments {
                context.add_image(
                    image,
                    crate::task_runner::workflow_image_attachment_request_path(&store, &image.path),
                );
            }
        }
        context.exchanges = history.len();
        context.omitted = total - history.len();
        for exchange in history.into_iter().rev() {
            context.background.push_str(&exchange);
        }
        context.background = context
            .background
            .replace(&proposal, "[approved plan above]");
        Ok(context)
    }

    fn answer_path(self, store: &ArtifactStore) -> Result<Utf8PathBuf> {
        if report_execution(store, &store.read_metadata()?) == Some(self) {
            let roots =
                ContainmentRoots::from_existing_dirs([(store.root(), "Fix investigation")])?;
            let path = roots.resolve_existing_relative_file(
                store.root(),
                Utf8Path::new(crate::task_runner::fix::REPORT),
                "Fix report",
            )?;
            return Ok(path);
        }
        let path = store
            .execution(self.sequence)?
            .output_path(StepArtifactFormat::Markdown);
        let roots = ContainmentRoots::from_existing_dirs([(store.root(), "Ask task")])?;
        roots.resolve_existing_file(store.root(), &path, "Ask answer")
    }

    pub(super) fn copy_answer(self, store: &ArtifactStore) -> Result<String> {
        use std::io::Read;
        let file = fs::File::open(self.answer_path(store)?)?;
        let size = file.metadata()?.len();
        anyhow::ensure!(size <= tasks::COPY_LIMIT as u64, "Oversized Ask answer");
        let mut answer = String::new();
        file.take(size + 1).read_to_string(&mut answer)?;
        anyhow::ensure!(
            answer.len() as u64 == size && !answer.trim().is_empty(),
            "Invalid Ask answer"
        );
        Ok(crate::log_redaction::redact_transcript_text(&answer))
    }

    pub(super) fn answer(self, store: &ArtifactStore) -> Result<String> {
        let path = self.answer_path(store)?;
        let answer =
            fs::read_to_string(&path).with_context(|| format!("Reading Ask answer {path}"))?;
        anyhow::ensure!(!answer.trim().is_empty(), "Empty Ask answer in {path}");
        Ok(answer)
    }

    pub fn dir(self, base: &Utf8Path) -> Utf8PathBuf {
        task_root(base, self.task)
            .join("ask-chat")
            .join(self.sequence.to_string())
    }

    pub fn load(self, base: &Utf8Path) -> Result<Option<InteractiveSessionRecord>> {
        let dir = self.dir(base);
        let path = dir.join("session.json");
        if !path.try_exists()? {
            return Ok(None);
        }
        let mut record = super::interactive_sessions::read_chat_record(&path)?;
        anyhow::ensure!(
            record.ask.as_ref().map(|a| a.key) == Some(self),
            "Invalid Ask chat identity in {path}"
        );
        record.live_tab_id = None;
        Ok(Some(record))
    }

    pub fn recover(self, base: &Utf8Path) -> Result<bool> {
        if !self.dir(base).join("session.json").try_exists()? {
            return Ok(false);
        }
        let store = ArtifactStore::open(base, self.task)?;
        let Some(_lock) = store.try_acquire_execution_lock()? else {
            return Ok(false);
        };
        // Re-read under the task lock so a just-finished reply is never marked killed.
        let Some(mut record) = self.load(base)?.filter(|r| r.status.is_running()) else {
            return Ok(false);
        };
        let path = self.dir(base).join("terminal-result.json");
        if !read_terminal_result(&path, record.id, record.harness)?
            .is_some_and(|r| record.apply_successful_terminal_result(&r, None))
        {
            // A restart can be days after the last recorded activity.
            let last_activity = record.updated_at;
            record.mark_terminal(InteractiveSessionStatus::Killed);
            record.completed_at = Some(last_activity);
            record.updated_at = last_activity;
            for turn in &mut record.turns {
                if turn.status == InteractiveSessionTurnStatus::Killed
                    && turn.completed_at.is_some_and(|t| t > last_activity)
                {
                    turn.completed_at = Some(last_activity);
                }
            }
        }
        save_interactive_session(base, &record)?;
        Ok(true)
    }

    pub fn store(self, base: &Utf8Path) -> Result<ArtifactStore> {
        Ok(self.validated_task(base)?.0)
    }

    pub(super) fn validated_task(self, base: &Utf8Path) -> Result<(ArtifactStore, TaskMetadata)> {
        self.check_task(base, ArtifactStore::open(base, self.task)?)
    }

    fn check_task(
        self,
        base: &Utf8Path,
        store: ArtifactStore,
    ) -> Result<(ArtifactStore, TaskMetadata)> {
        let metadata = store.read_metadata()?;
        anyhow::ensure!(
            (ask_execution(&metadata).is_some()
                && ask_executions(&metadata).any(|key| key == self))
                || report_execution(&store, &metadata) == Some(self),
            "Ask execution is no longer available"
        );
        let roots = ContainmentRoots::from_existing_dirs([(store.root(), "Ask task")])?;
        let dir = self.dir(base);
        roots.resolve_relative_or_missing(
            store.root(),
            dir.strip_prefix(store.root())?,
            "Ask chat",
        )?;
        Ok((store, metadata))
    }

    pub(super) fn full_access_scope(
        self,
        base: &Utf8Path,
    ) -> Result<Option<crate::opencode_trust::ask::Scope>> {
        let (_, metadata) = self.validated_task(base)?;
        Self::approval_scope(&metadata)
    }

    fn approval_scope(
        metadata: &TaskMetadata,
    ) -> Result<Option<crate::opencode_trust::ask::Scope>> {
        if metadata
            .runtime_options
            .as_ref()
            .is_some_and(crate::opencode_trust::ask::saved_full_access)
        {
            return crate::opencode_trust::ask::Scope::load(&metadata.target).map(Some);
        }
        Ok(None)
    }

    pub(super) fn apply_approval(
        self,
        base: &Utf8Path,
        harness: InteractiveHarness,
        options: &mut HarnessOptions,
    ) -> Result<()> {
        restrict_ask(options);
        if harness == InteractiveHarness::OpenCode {
            let (_, metadata) = self.validated_task(base)?;
            if crate::diagnostic::origin(&metadata).is_some() {
                options.opencode_agent = None;
                return Ok(());
            }
            let Some(scope) = Self::approval_scope(&metadata)? else {
                return Ok(());
            };
            let instructions = crate::opencode_trust::ask::INSTRUCTIONS;
            anyhow::ensure!(scope.trusted(true).context(instructions)?, "{instructions}");
            options.approval_policy = Some(ApprovalPolicy::FullAccess);
        }
        Ok(())
    }

    pub fn checkout(self, base: &Utf8Path, target: &Utf8Path) -> Result<Utf8PathBuf> {
        let (_, metadata) = self.validated_task(base)?;
        anyhow::ensure!(metadata.target == target, "Ask target checkout has changed");
        let cwd = normalize_codex_process_cwd(target)?;
        let pool = forgra_root(base).join("worktrees");
        anyhow::ensure!(
            !cwd.starts_with(&pool)
                && !cwd
                    .ancestors()
                    .any(|p| p.ends_with(".forgra/worktrees/pool")),
            "Cannot resume Ask in a managed worktree"
        );
        Ok(cwd)
    }

    pub fn invocation(
        self,
        store: &ArtifactStore,
        metadata: &TaskMetadata,
    ) -> Result<Option<StepHarnessInvocationSummary>> {
        if self.sequence == 0 && report_execution(store, metadata) == Some(self) {
            return Ok(None);
        }
        let execution = store.execution(self.sequence)?;
        let path = execution.harness_invocations_path();
        let attempt = metadata
            .execution(self.sequence)
            .context("Missing Ask execution")?
            .attempt;
        let successful = |s: &StepHarnessInvocationSummary| {
            s.step_id == "ask"
                && s.attempt == attempt
                && s.status == HarnessInvocationStatus::Completed
        };
        if path.try_exists()? {
            let audit: Vec<crate::artifacts::HarnessInvocationAudit> = read_json(path)?;
            if let Some(summary) = audit
                .iter()
                .rev()
                .map(StepHarnessInvocationSummary::from)
                .find(successful)
            {
                return Ok(Some(summary));
            }
        }
        Ok(metadata
            .step("ask")
            .and_then(|s| s.latest_harness_invocation.clone())
            .filter(successful))
    }
}

pub(super) fn question(metadata: &TaskMetadata) -> &str {
    metadata
        .input
        .as_ref()
        .map(|i| i.user_prompt.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&metadata.prompt)
}

fn events(path: &Utf8Path) -> Result<Vec<TranscriptEvent>> {
    if !path.try_exists()? {
        return Ok(Vec::new());
    }
    let source = fs::read_to_string(path)?;
    if source.is_empty() {
        return Ok(Vec::new());
    }
    crate::artifacts::decode_transcript_events_lossy(&source)
        .map(|d| d.events)
        .with_context(|| format!("Cannot read transcript {path}"))
}

// Each execution and reply has its own file. Reserve a disjoint offset
// range per file before inserting synthetic prompt and answer messages.
#[cfg(all(test, feature = "tui-harness-tests"))]
pub(super) fn indexed_ask_history(
    base: &Utf8Path,
    record: &InteractiveSessionRecord,
    folds: &TranscriptFoldState,
    copying: bool,
) -> Result<(u64, tasks::SemanticTranscriptSource)> {
    bounded_ask_history(base, record, folds, copying, None)
}

pub(super) fn bounded_ask_history(
    base: &Utf8Path,
    record: &InteractiveSessionRecord,
    folds: &TranscriptFoldState,
    copying: bool,
    boundary: Option<(u32, u64)>,
) -> Result<(u64, tasks::SemanticTranscriptSource)> {
    let key = record.ask.as_ref().context("Missing Ask link")?.key;
    let (store, metadata) = key.validated_task(base)?;
    let mut combined = tasks::SemanticTranscriptSource::from_replay(Vec::new());
    let mut offset = 1usize;
    // One coordinate space across the original execution and reply logs.
    // Keep small conversations together and page larger ones by log section.
    let mut paths = Vec::new();
    if key.sequence != 0 {
        paths.push((None, store.execution(key.sequence)?.transcript_path()));
    }
    for turn in record.turns.iter().filter(|turn| !turn.status.is_pending()) {
        let mut path = ask_turn_paths(&key.dir(base), turn.index).markdown;
        if !path.try_exists()? {
            path = path.with_extension("partial");
        }
        paths.push((Some(turn.index), path));
    }
    let mut files = BTreeMap::new();
    let mut sections = Vec::new();
    let mut totals = tasks::TranscriptTotals::default();
    for (turn, path) in paths {
        let mut count = 1;
        if path.try_exists()? {
            let file = fs::File::open(&path)?;
            let len = file.metadata()?.len();
            let size = boundary
                .filter(|(id, _)| Some(*id) == turn)
                .map_or(len, |(_, end)| end);
            anyhow::ensure!(size <= len, "Ask transcript was truncated");
            if !copying && size > 0 {
                let index = tasks::IndexedFile::open(&file, &path, size)?;
                count = index.section_count();
                totals.include(index.totals());
                combined.indexes.push(index);
            }
            files.insert(path, (size, offset));
            offset = offset
                .checked_add(usize::try_from(size)? + 1)
                .context("Ask history too large")?;
        }
        sections.extend((0..count).map(|section| (turn, section, count)));
    }
    let mut local = folds.clone();
    let selected = if !copying && (sections.len() > 16 || !totals.fits()) {
        let last = sections.len() - 1;
        let (turn, section, count) = sections[folds.section.unwrap_or(last).min(last)];
        local.section = Some(section);
        combined.page_counts.insert(usize::MAX, sections.len());
        Some((turn, section, count))
    } else {
        None
    };
    let first = selected.is_none_or(|(_, section, _)| section == 0);
    let last = selected.is_none_or(|(_, section, count)| section + 1 == count);
    let paged_original = matches!(selected, Some((None, _, count)) if count > 1)
        .then(|| combined.indexes[0].as_ref());
    let before = std::cell::Cell::new(0);
    let mut remaining = 16 * 1024 * 1024usize;
    let mut tools = Vec::new();
    let lengths = std::cell::RefCell::new(Vec::new());
    let mut read = |path: &Utf8Path| -> Result<Vec<TranscriptEvent>> {
        let Some(&(size, offset)) = files.get(path) else {
            return Ok(Vec::new());
        };
        let mut source = match tasks::indexed_history_at(path, &local, copying, Some(size), offset)?
        {
            Some(source) => source,
            None => {
                let mut source = tasks::SemanticTranscriptSource::from_replay(events(path)?);
                for pos in &mut source.event_offsets {
                    *pos += offset;
                }
                source
            }
        };
        if copying {
            for event in &source.events {
                remaining = remaining
                    .checked_sub(event.body().len() + event.command().map_or(0, str::len))
                    .context("transcript copy exceeds 16 MiB")?;
            }
        }
        combined.answer_part = source.answer_part;
        before.set(source.preceding_bytes);
        *lengths.borrow_mut() = source
            .events
            .iter()
            .zip(source.body_lengths)
            .filter_map(|(e, n)| native_prompt_text(e).is_none().then_some(n))
            .collect();
        tools.extend(
            source
                .events
                .iter()
                .zip(&source.event_offsets)
                .filter_map(|(e, &pos)| (!transcript_message(e)).then_some(pos)),
        );
        source.page_counts.remove(&usize::MAX);
        combined.page_counts.append(&mut source.page_counts);
        if source.warning.is_some() {
            combined.warning = source.warning;
        }
        Ok(source.events)
    };
    let mut original = Vec::new();
    if selected.is_none_or(|s| s.0.is_none()) {
        original = replay_original(
            base,
            key,
            &store,
            &metadata,
            &mut read,
            (first, last),
            paged_original,
        )?;
    }
    if let Some((Some(index), _, _)) = selected {
        let mut selected_record = record.clone();
        selected_record.turns.retain(|t| t.index == index);
        original.extend(replay_replies(
            &selected_record,
            &key.dir(base),
            &mut read,
            &lengths,
            (first, last, &before),
        )?);
    } else if selected.is_none() {
        original.extend(replay_replies(
            record,
            &key.dir(base),
            &mut read,
            &lengths,
            (true, true, &before),
        )?);
    }
    let mut positions = tools.into_iter();
    for event in &original {
        combined.event_offsets.push(if transcript_message(event) {
            0
        } else {
            positions.next().context("Missing Ask tool record")?
        });
    }
    combined.includes_ask_answer = last && selected.is_none_or(|s| s.0.is_none());
    combined.events = original;
    Ok((offset as u64, combined))
}

// A final answer part already contains the streamed tail. Compare just its
// overlap with the saved Markdown, allowing commentary before the answer.
fn matches_answer_tail(path: &Utf8Path, message_bytes: usize, tail: &[u8]) -> Result<bool> {
    use std::io::{Seek, SeekFrom};
    let mut file = fs::File::open(path)?;
    let size = usize::try_from(file.metadata()?.len())?;
    let trimmed = tail.trim_ascii_end();
    let message_bytes = message_bytes - (tail.len() - trimmed.len());
    // Leave room for a final CRLF in an existing Markdown file without
    // reducing the amount of streamed text available for comparison.
    let start = size.saturating_sub(trimmed.len() + 2);
    file.seek(SeekFrom::Start(start as u64))?;
    let mut bytes = vec![0; size - start];
    file.read_exact(&mut bytes)?;
    let saved = bytes.trim_ascii_end();
    let overlap = saved.len().min(trimmed.len());
    if start + saved.len() > message_bytes || overlap == 0 {
        return Ok(false);
    }
    Ok(trimmed.ends_with(&saved[saved.len() - overlap..]))
}

fn replay_original(
    base: &Utf8Path,
    key: AskKey,
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    read: &mut impl FnMut(&Utf8Path) -> Result<Vec<TranscriptEvent>>,
    (include_prompt, include_answer): (bool, bool),
    paged: Option<&tasks::IndexedFile>,
) -> Result<Vec<TranscriptEvent>> {
    let count = metadata
        .input
        .as_ref()
        .map_or(0, |input| input.image_attachments.len());
    let mut prompt = question(metadata);
    if count > 0 {
        // Older Ask snapshots omitted the fallback. Check the owner's template
        // for those tasks, without making replay depend on a valid catalog.
        let id = "tui.image_only_fallback";
        let snapshot = metadata
            .prompt_snapshot
            .as_deref()
            .filter(|s| s.templates.contains_key(id));
        if let Ok(catalog) = PromptCatalog::load_from_owner(base)
            && let Ok(fallback) =
                catalog.render(id, snapshot, &crate::prompt_catalog::PromptValues::new())
            && prompt.trim() == fallback.trim()
        {
            prompt = "";
        }
    }
    let mut result: Vec<_> =
        codex_session_prompt_marker_event(0, &prompt_with_images(prompt, count))
            .into_iter()
            .collect();
    if !include_prompt {
        result.clear();
    }
    let display_answer = || -> Result<String> {
        let mut answer = key.answer(store)?;
        if crate::diagnostic::origin(metadata).is_some_and(|o| o.item.is_none()) {
            super::fix::hide_legacy_workflow_retry(&mut answer);
        }
        Ok(answer)
    };
    if key.sequence == 0 {
        if include_answer {
            result.push(TranscriptEvent::agent(format!("\n\n{}", display_answer()?)));
        }
        return Ok(result);
    }
    let execution = store.execution(key.sequence)?;
    let mut activity = read(&execution.transcript_path())?;
    let answer = if !include_answer {
        None
    } else if let Some((size, tail)) = paged.and_then(tasks::IndexedFile::final_answer_tail) {
        let path = execution.output_path(StepArtifactFormat::Markdown);
        (!matches_answer_tail(&path, size, tail)?)
            .then(display_answer)
            .transpose()?
    } else {
        let answer = display_answer()?;
        let streamed = if let Some(index) = paged {
            index.streamed_answer(&execution.transcript_path(), &answer)?
        } else {
            false
        };
        (!streamed).then_some(answer)
    };
    let mut keep_streamed_answer = answer.as_ref().is_some_and(|answer| {
        activity
            .iter()
            .rev()
            .find(|event| {
                crate::codex_semantic::assistant_marker(event)
                    && matches!(event, TranscriptEvent::ToolOutput { name: None, .. })
            })
            .is_some_and(|event| event.body().trim() == answer.trim())
    });
    // The last agent message can contain both commentary and the streamed answer.
    if !keep_streamed_answer
        && let Some(answer) = &answer
        && let Some(index) = activity
            .iter()
            .rposition(|event| matches!(event, TranscriptEvent::Agent { .. }))
    {
        let folded = folded_tool_updates(&activity[..index]);
        let first = activity[..index]
            .iter()
            .enumerate()
            .rposition(|(i, e)| {
                !folded[i]
                    && !matches!(e, TranscriptEvent::Agent { .. })
                    && image_history::reference(e).is_none()
                    && context_compaction_notice_body(e).is_none()
            })
            .map_or(0, |i| i + 1);
        let message = &activity[first..=index];
        let tail = message
            .iter()
            .filter(|e| matches!(e, TranscriptEvent::Agent { .. }))
            .map(TranscriptEvent::body)
            .collect::<String>();
        if let Some(commentary) = tail.trim_end().strip_suffix(answer.trim()) {
            // Keep inline notices and folded tool records in their original positions.
            if activity
                .get(index + 1)
                .and_then(image_history::reference)
                .is_some()
                || message
                    .iter()
                    .any(|e| !matches!(e, TranscriptEvent::Agent { .. }))
            {
                keep_streamed_answer = true;
            } else {
                let retained =
                    (!commentary.trim().is_empty()).then(|| TranscriptEvent::agent(commentary));
                activity.splice(first..=index, retained);
            }
        }
    }
    result.extend(
        activity
            .into_iter()
            .filter(|e| native_prompt_text(e).is_none()),
    );
    if let Some(answer) = answer
        && !keep_streamed_answer
    {
        result.push(TranscriptEvent::agent(format!("\n\n{answer}")));
    }
    Ok(result)
}

pub(super) fn ask_turn_paths(dir: &Utf8Path, index: u32) -> CodexSessionLogPaths {
    CodexSessionLogPaths {
        markdown: dir.join(format!("turn-{index}.md")),
        jsonl: dir.join(format!("turn-{index}.jsonl")),
    }
}

fn replay_replies(
    record: &InteractiveSessionRecord,
    dir: &Utf8Path,
    read: &mut impl FnMut(&Utf8Path) -> Result<Vec<TranscriptEvent>>,
    lengths: &std::cell::RefCell<Vec<tasks::SteeringSpan>>,
    (first, last, before): (bool, bool, &std::cell::Cell<usize>),
) -> Result<Vec<TranscriptEvent>> {
    let ask = record.ask.as_ref().context("Missing Ask link")?;
    let mut result = Vec::new();
    for turn in &record.turns {
        if turn.status.is_pending() {
            continue;
        }
        let mut path = ask_turn_paths(dir, turn.index).markdown;
        if !path.try_exists()? {
            path = path.with_extension("partial");
        }
        let mut reply = read(&path)?;
        let dispatched = reply
            .iter()
            .any(|event| native_prompt_text(event).is_some());
        if first
            && let Some(options) = ask.launches.get(&turn.index)
            && (turn.status == InteractiveSessionTurnStatus::Completed
                || dispatched
                || options.submitted != Some(false))
        {
            result.extend(launch_prompt_marker(
                turn.turn_generation.unwrap_or_default(),
                options,
            ));
        }
        if first && let Some(notice) = ask.notices.get(&turn.index) {
            result.push(TranscriptEvent::agent(format!("{notice}\n\n")));
        }
        if first
            && dispatched
            && ask
                .launches
                .get(&turn.index)
                .is_some_and(|o| o.submitted == Some(false))
        {
            result.push(TranscriptEvent::agent(
                "Delivery uncertain. Check the conversation before retrying.\n\n",
            ));
        }
        reply.retain(|e| native_prompt_text(e).is_none());
        turn.section_steering(before.get(), &lengths.borrow(), !last)
            .insert_indexed_steering(&mut reply, 0, &lengths.borrow(), |item| Some(item.event()));
        result.extend(reply);
        if !last {
            continue;
        }
        match turn.status {
            InteractiveSessionTurnStatus::Failed => {
                result.push(TranscriptEvent::agent("\n\nReply failed."))
            }
            InteractiveSessionTurnStatus::Killed => {
                result.push(TranscriptEvent::agent("\n\nReply stopped."))
            }
            _ => {}
        }
    }
    Ok(result)
}

fn initial_settings(
    role: HarnessRole,
    harness: InteractiveHarness,
    summary: Option<&StepHarnessInvocationSummary>,
) -> HarnessOptions {
    let mut options = HarnessOptions::default();
    if let Some(s) = summary {
        options.model = if matches!(
            harness,
            InteractiveHarness::OpenCode | InteractiveHarness::Claude | InteractiveHarness::Copilot
        ) {
            // OpenCode requires exact provider/model identifiers. Prefer the
            // saved request when an older record stored a display label as the
            // observed model.
            s.requested_model.clone().or_else(|| s.actual_model.clone())
        } else {
            s.actual_model.clone().or_else(|| s.requested_model.clone())
        };
        options.effort = if harness == InteractiveHarness::Codex {
            s.requested_effort.clone()
        } else {
            s.actual_effort
                .clone()
                .or_else(|| s.requested_effort.clone())
        };
        if harness == InteractiveHarness::Codex {
            options.codex_service_tier = [
                s.actual_service_tier.as_deref(),
                s.requested_service_tier.as_deref(),
            ]
            .into_iter()
            .flatten()
            .find_map(|tier| match tier {
                "fast" | "priority" => Some(CodexServiceTierOverride::Fast),
                "ultrafast" => Some(CodexServiceTierOverride::UltraFast),
                "standard" | "default" | "codex-default" => {
                    Some(CodexServiceTierOverride::Standard)
                }
                _ => None,
            });
        }
    }
    if harness == InteractiveHarness::Antigravity
        && let Some((model, effort)) = options
            .model
            .as_deref()
            .and_then(crate::harness_catalog::split_antigravity_model_effort)
    {
        options.model = Some(model);
        options.effort = Some(effort);
    }
    if harness == InteractiveHarness::Codex && options.effort.is_none() {
        options.effort = Some(options.codex_effort_for_role(Some(role)).to_owned());
    }
    restrict_ask(&mut options);
    options
}

pub(super) fn restrict_ask(options: &mut HarnessOptions) {
    options.codex_sandbox = Some(CodexSandboxMode::ReadOnly);
    options.approval_policy = Some(ApprovalPolicy::Auto);
}

impl TuiApp {
    pub(super) fn asks_for_task(
        &self,
        task: Uuid,
    ) -> impl Iterator<Item = &InteractiveSessionRecord> {
        self.interactive_sessions
            .iter()
            .filter(move |r| r.ask.as_ref().is_some_and(|a| a.key.task == task))
    }

    pub(super) fn ask_for_task(&self, task: Uuid) -> Option<&InteractiveSessionRecord> {
        let chat = self
            .asks_for_task(task)
            .max_by_key(|r| (r.status.is_running(), r.updated_at))?;
        ask_execution(&self.recent_task(task)?.metadata)?;
        Some(chat)
    }

    pub(super) fn focused_ask(&self) -> Option<AskKey> {
        match &self.active_pane_tab()?.kind {
            MainTabKind::CodexSession(tab) => tab.ask,
            _ => None,
        }
    }

    pub(super) fn sync_chat_composer(&mut self) {
        let next = self.active_pane_tab().and_then(|t| match &t.kind {
            MainTabKind::CodexSession(tab) if !tab.transcript_only => {
                Some((tab.session_id, tab.harness, tab.ask))
            }
            _ => None,
        });
        if next.map(|t| t.0) == self.chat_composer.as_ref().map(|(id, _)| *id) {
            return;
        }
        self.permission_previews.invalidate();
        if let Some((id, global)) = self.chat_composer.take() {
            let draft = std::mem::replace(&mut self.composer, global);
            if self
                .tabs
                .iter()
                .any(|t| matches!(&t.kind, MainTabKind::CodexSession(s) if s.session_id == id))
            {
                self.chat_drafts.insert(id, draft);
            }
        }
        let Some((id, harness, ask)) = next else {
            return;
        };
        let mut draft = self.chat_drafts.remove(&id).unwrap_or_else(|| {
            let mut config = self.composer.config();
            config.mode = ComposerMode::Interactive;
            config.interactive_harness = harness;
            if let Some(record) = self.interactive_sessions.iter().find(|r| r.id == id)
                && let Some(ask) = &record.ask
            {
                config.interactive_preset = record
                    .composer_settings
                    .as_ref()
                    .map(|(preset, _)| preset.persistent())
                    .unwrap_or_default();
                let target = config.targets.entry(harness).or_default();
                target.model.clone_from(&ask.settings.model);
                target.effort.clone_from(&ask.settings.effort);
                target.codex_service_tier = ask.settings.codex_service_tier;
            }
            ComposerState::from_config_with_history(config, Vec::new())
        });
        if ask.is_none() {
            draft
                .prompt_history
                .clone_from(&self.composer.prompt_history);
        }
        self.chat_composer = Some((id, std::mem::replace(&mut self.composer, draft)));
        self.show_recovered_review(id);
    }

    pub(super) fn continue_ask(&mut self, id: Uuid) {
        self.continue_ask_execution(id, None);
    }

    pub(super) fn continue_ask_execution(&mut self, id: Uuid, sequence: Option<u32>) {
        match self.open_ask(id, sequence) {
            Ok(()) => {
                self.focus_pane = FocusPane::Composer;
                self.composer.focus = ComposerFocus::Prompt;
                self.composer.reset_caret_blink();
            }
            Err(error) => self.error_message = Some(format!("Cannot continue Ask: {error:#}")),
        }
    }

    fn open_ask(&mut self, id: Uuid, sequence: Option<u32>) -> Result<()> {
        let base = &self.state_dir;
        let store = if self.runtime_tx.is_some() {
            ArtifactStore::preview_task(base, id)?
        } else {
            ArtifactStore::open(base, id)?
        };
        let metadata = store.read_metadata()?;
        let report = report_execution(&store, &metadata);
        let latest = ask_execution(&metadata)
            .or(report)
            .context("No completed Ask result")?;
        let key = match sequence {
            None => latest,
            Some(sequence) if report.is_some() && latest.sequence == sequence => latest,
            Some(sequence) => ask_executions(&metadata)
                .find(|k| k.sequence == sequence)
                .context("No completed Ask execution")?,
        };
        if let Some(tab_id) = self
            .tabs
            .iter()
            .find(|t| matches!(&t.kind,MainTabKind::CodexSession(tab) if tab.ask==Some(key)))
            .map(|t| t.id)
        {
            if self.pane_tree.pane_for_tab(tab_id).is_none() {
                self.pane_tree.insert_tab(self.active_pane_id, tab_id, None);
            }
            self.activate_tab_by_id(tab_id);
            if let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) {
                tab.pending_fold_reveal = None;
                tab.follow_tail = true;
            }
            return Ok(());
        }
        let background = self.runtime_tx.is_some();
        let tab_id = self.next_tab_id;
        let tab = self.build_ask_tab(key, tab_id, store, metadata, background, false)?;
        self.invalidate_task_dashboard_projection(None);
        self.push_tab_with_id_dashboard_pane(tab_id, MainTabKind::CodexSession(Box::new(tab)));
        if background {
            self.request_chat_history(tab_id, true);
        }
        Ok(())
    }

    pub(super) fn restore_ask_tab(&mut self, key: AskKey, id: u64) -> Result<CodexSessionTab> {
        let preview = ArtifactStore::preview_task(&self.state_dir, key.task)?;
        let (store, metadata) = key.check_task(&self.state_dir, preview)?;
        self.build_ask_tab(key, id, store, metadata, true, true)
    }

    fn build_ask_tab(
        &mut self,
        key: AskKey,
        tab_id: u64,
        store: ArtifactStore,
        metadata: TaskMetadata,
        background: bool,
        restoring: bool,
    ) -> Result<CodexSessionTab> {
        let base = &self.state_dir;
        let report = report_execution(&store, &metadata);
        let original = if background {
            Vec::new()
        } else {
            replay_original(
                base,
                key,
                &store,
                &metadata,
                &mut events,
                (true, true),
                None,
            )?
        };
        let role = if crate::diagnostic::origin(&metadata).is_some() {
            HarnessRole::Explain
        } else {
            HarnessRole::WorkflowAsk
        };
        let saved = key.load(base)?;
        let summary = key.invocation(&store, &metadata)?;
        let harness = match summary
            .as_ref()
            .map(|s| s.harness)
            .or_else(|| saved.as_ref().map(|record| record.harness.harness_kind()))
            .or_else(|| metadata.step("ask")?.harness)
            .unwrap_or_default()
            .real_kind()
        {
            HarnessKind::Antigravity => InteractiveHarness::Antigravity,
            HarnessKind::OpenCode => InteractiveHarness::OpenCode,
            HarnessKind::Claude => InteractiveHarness::Claude,
            HarnessKind::Copilot => InteractiveHarness::Copilot,
            HarnessKind::Muse => InteractiveHarness::Muse,
            _ => InteractiveHarness::Codex,
        };
        let cwd = metadata.target.clone();
        let dir = key.dir(base);
        let paths = ask_turn_paths(&dir, 1);
        let mut record = if let Some(saved) = saved {
            anyhow::ensure!(
                saved.harness == harness && saved.cwd == cwd,
                "Ask target or harness changed"
            );
            saved
        } else {
            let mut r = InteractiveSessionRecord::with_snapshot(
                harness,
                metadata.title.clone(),
                cwd.clone(),
                (None, vec![]),
                vec![],
                tab_id,
                Box::new(PromptCatalog::load_from_owner(base)?.snapshot_for_interactive()),
            );
            r.ask = Some(AskSession {
                key,
                settings: initial_settings(role, harness, summary.as_ref()),
                thread_id: summary
                    .filter(|_| report != Some(key))
                    .and_then(|s| s.actual_thread_id),
                first_turn: 0,
                launches: BTreeMap::new(),
                notices: BTreeMap::new(),
            });
            r.status = InteractiveSessionStatus::Completed;
            r.completed_at = Some(r.created_at);
            if !background && self.owns_workspace() {
                let _lock = key.store(base)?.acquire_execution_lock()?;
                save_interactive_session(base, &r)?;
            }
            r
        };
        record.attach_live_tab(tab_id);
        let replies = if background {
            Vec::new()
        } else {
            replay_replies(
                &record,
                &dir,
                &mut events,
                &Default::default(),
                (true, true, &Default::default()),
            )?
        };
        let buffer = shared_codex_session_output_buffer(
            tab_id,
            paths.markdown.clone(),
            mpsc::unbounded_channel().0,
        );
        let state_dir = base.clone();
        let environment = self.project_environment_for_new_session(&cwd);
        let mut tab = CodexSessionTab::new(
            harness,
            record.id,
            "Ask (read-only)".into(),
            cwd,
            state_dir,
            environment,
            buffer,
            paths.markdown,
            paths.jsonl,
            None,
        );
        tab.ask = Some(key);
        tab.ask_role = role;
        tab.saved_ask_turns = record.turns.len();
        tab.thread_id = record.ask.as_ref().and_then(|a| a.thread_id.clone());
        if harness.is_acp() {
            tab.acp_settings = if restoring {
                key.resume_session(&self.state_dir, &record.cwd, &record)
                    .ok()
                    .flatten()
            } else {
                read_json(dir.join("acp.json")).ok()
            };
        }
        if harness == InteractiveHarness::OpenCode
            && let Some(context) = tab
                .acp_settings
                .as_ref()
                .and_then(crate::acp::Session::opencode_progress_context)
        {
            tab.progress.context = Some(context);
        }
        tab.turn_generation = record
            .turns
            .iter()
            .filter_map(|t| t.turn_generation)
            .max()
            .unwrap_or_default();
        for event in original.into_iter().chain(replies) {
            append_codex_session_semantic_event(&mut tab, event);
        }
        self.interactive_sessions
            .retain(|r| r.ask.as_ref().is_none_or(|a| a.key != key));
        self.invalidate_session_usage(record.id);
        let can_continue = match harness {
            // Even without a resumable session, /fresh can use saved Ask context.
            InteractiveHarness::Claude => true,
            _ if harness.is_acp() => tab.acp_settings.is_some(),
            _ => tab
                .thread_id
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()),
        };
        tab.transcript_only = restoring && (!self.owns_workspace() || !can_continue);
        self.interactive_sessions.push(record);
        Ok(tab)
    }
}

impl AskKey {
    pub fn prior_usage(self, base: &Utf8Path) -> Result<Vec<RequestUsageRecord>> {
        let record = self.load(base)?.context("Missing Ask session")?;
        let first = record.ask.as_ref().context("Missing Ask link")?.first_turn;
        let mut records = Vec::new();
        if first == 0 {
            let (store, metadata) = self.validated_task(base)?;
            if let Some(invocation) = self.invocation(&store, &metadata)? {
                records = invocation.request_usage;
                // Older runs may have only the invocation totals. These are a
                // baseline for a resumed thread, never new billable requests.
                if let Some(thread_id) = invocation.actual_thread_id
                    && !records.iter().any(|r| {
                        r.thread_id.as_ref() == Some(&thread_id) && r.cumulative_watermark.is_some()
                    })
                    && !invocation.usage.is_empty()
                {
                    let usage = invocation.usage;
                    records.push(RequestUsageRecord {
                        thread_id: Some(thread_id),
                        cumulative_watermark: Some(crate::artifacts::RequestUsageWatermark {
                            input_tokens: usage.tokens_read,
                            output_tokens: usage.tokens_written,
                            cached_input_tokens: usage.tokens_cached,
                            cache_write_input_tokens: Some(usage.tokens_cache_written),
                        }),
                        ..Default::default()
                    });
                }
            }
            if records.is_empty()
                && ask_execution(&metadata) == Some(self)
                && let Some(step) = metadata.step("ask")
            {
                records.clone_from(&step.request_usage);
            }
        }
        records.extend(
            record
                .turns
                .into_iter()
                .filter(|t| t.index >= first)
                .flat_map(|t| t.request_usage),
        );
        Ok(records)
    }

    pub(super) fn plan_events(self, base: &Utf8Path, index: u32) -> Result<Vec<TranscriptEvent>> {
        let dir = self.dir(base);
        let roots = ContainmentRoots::from_existing_dirs([(&*dir, "Ask conversation")])?;
        let path = roots.resolve_existing_file(
            base,
            &ask_turn_paths(&dir, index).markdown,
            "Ask transcript",
        )?;
        crate::artifacts::decode_transcript_events(&fs::read_to_string(path)?)?
            .context("Missing Ask transcript")
    }

    pub fn saved_image(
        self,
        base: &Utf8Path,
        image: &HarnessImageAttachment,
    ) -> Result<Utf8PathBuf> {
        let root = self.dir(base).join("attachments");
        let roots = ContainmentRoots::from_existing_dirs([(root.as_path(), "Ask attachments")])?;
        let path = roots.resolve_existing_file(base, &image.path, "Ask attachment")?;
        anyhow::ensure!(
            image.mime_type == "image/png"
                && image.size_bytes <= COMPOSER_IMAGE_ATTACHMENT_MAX_BYTES as u64
                && fs::metadata(&path)?.len() == image.size_bytes,
            "Attachment unavailable or changed"
        );
        if let Some((_, expected)) = path.file_stem().and_then(|s| s.split_once("-sha256-")) {
            anyhow::ensure!(
                crate::trust_store::sha256_hex(&fs::read(&path)?) == expected,
                "Ask attachment changed"
            );
        }
        Ok(path)
    }

    pub fn saved_context(
        self,
        base: &Utf8Path,
        options: &mut InteractiveLaunchOptions,
    ) -> Result<String> {
        let (store, metadata) = self.validated_task(base)?;
        let answer = self.answer(&store)?;
        let record = self.load(base)?.context("Missing Ask session")?;
        let ask = record.ask.as_ref().context("Missing Ask link")?;
        let mut history = Vec::new();
        let mut remaining = HISTORY_BUDGET;
        let mut correction_images = Vec::new();
        let mut notice = String::from("Using saved Ask context in a new provider session.");
        for turn in record
            .turns
            .iter()
            .rev()
            .filter(|t| t.status == InteractiveSessionTurnStatus::Completed)
        {
            let prompt = ask
                .launches
                .get(&turn.index)
                .context("Missing saved Ask prompt")?
                .prompt
                .trim();
            let events = events(&ask_turn_paths(&self.dir(base), turn.index).markdown)?;
            let reply = conversation_reply(turn, &events, record.harness);
            let exchange = format!("\n\nUser:\n{prompt}\n\nAssistant:\n{reply}");
            if reply.trim().is_empty() || exchange.len() > remaining {
                notice.push_str(" Some earlier exchanges were omitted.");
                break;
            }
            remaining -= exchange.len();
            history.push(exchange);
            correction_images.push(
                turn.steering
                    .iter()
                    .filter(|s| s.status == crate::acp::Delivery::Accepted)
                    .flat_map(|s| s.launch.image_attachments.iter()),
            );
        }
        let mut prompt = format!(
            "Previous read-only conversation:\n\nUser:\n{}\n\nAssistant:\n{answer}",
            question(&metadata)
        );
        for exchange in history.into_iter().rev() {
            prompt.push_str(&exchange);
        }
        options.prompt = format!("{prompt}\n\nCurrent question:\n{}", options.prompt);
        let mut missing = 0;
        let mut images = Vec::new();
        if let Some(input) = metadata.input {
            for mut image in input.image_attachments {
                match crate::task_runner::workflow_image_attachment_request_path(
                    &store,
                    &image.path,
                ) {
                    Ok(path) if fs::File::open(&path).is_ok() => {
                        image.path = path;
                        images.push(image);
                    }
                    _ => missing += 1,
                }
            }
        }
        for image in correction_images.into_iter().rev().flatten() {
            match self.saved_image(base, image) {
                Ok(path) => images.push(HarnessImageAttachment {
                    path,
                    ..image.clone()
                }),
                Err(_) => missing += 1,
            }
        }
        if missing > 0 {
            notice.push_str(&format!(" Original images unavailable: {missing}."));
        }
        images.append(&mut options.image_attachments);
        options.image_attachments = images;
        Ok(notice)
    }

    pub fn acp_resume(self, base: &Utf8Path, cwd: &Utf8Path) -> Result<bool> {
        let record = self.load(base)?.context("Missing Ask session")?;
        let path = self.dir(base).join("acp.json");
        // Check even before the first thread ID is committed. A failed write
        // after dispatch must not turn into an automatic saved-context retry.
        if record.harness == InteractiveHarness::Copilot && path.try_exists()? {
            read_json::<crate::acp::Session>(&path)?.ensure_settled()?;
        }
        let Some(session) = self.resume_session(base, cwd, &record)? else {
            anyhow::ensure!(
                record.harness != InteractiveHarness::Claude
                    || record
                        .ask
                        .as_ref()
                        .is_some_and(|ask| ask.first_turn == 0 && ask.thread_id.is_none()),
                "Claude Code continuation unavailable. Use /fresh <question> to continue with saved read-only context."
            );
            return Ok(false);
        };
        session.ensure_settled()?;
        let ask = record.ask.context("Missing Ask link")?;
        if ask.thread_id.is_none() || !path.try_exists()? {
            if record.harness == InteractiveHarness::Claude {
                crate::acp::claude::receipt(&path, &session, true)?;
            }
            write_json(path, &session)?;
        }
        Ok(true)
    }

    fn resume_session(
        self,
        base: &Utf8Path,
        cwd: &Utf8Path,
        record: &InteractiveSessionRecord,
    ) -> Result<Option<crate::acp::Session>> {
        let path = self.dir(base).join("acp.json");
        let harness = record.harness;
        let ask = record.ask.as_ref().context("Missing Ask link")?;
        // A prepared ACP session can exist before its first prompt is sent.
        // Only the committed identity may authorize resuming that local file.
        let prior = if path.try_exists()? && ask.thread_id.is_some() {
            Some(read_json::<crate::acp::Session>(&path)?)
        } else if ask.first_turn != 0 {
            return Ok(None);
        } else {
            let (store, metadata) = self.validated_task(base)?;
            if report_execution(&store, &metadata) == Some(self)
                || ask_execution(&metadata) != Some(self)
            {
                return Ok(None);
            }
            let saved = crate::harness_adapters::AcpRecovery::path(&store, "ask")
                .with_extension("session.json");
            let prior = read_json::<crate::acp::Session>(&saved).ok();
            if harness == InteractiveHarness::Claude
                && let Some(session) = &prior
            {
                crate::acp::claude::receipt(&saved, session, false)?;
            }
            prior
        };
        Ok(prior.filter(|s| {
            !s.session_id.trim().is_empty()
                && s.cwd == cwd
                && s.provider().harness_kind() == harness.harness_kind()
                && ask.thread_id.as_ref().is_none_or(|id| id == &s.session_id)
        }))
    }
}
