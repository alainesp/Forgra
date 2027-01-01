//! Standalone background UI-preview jobs, the `/preview-ui-changes`
//! picker, and the `MainTabKind::UiPreview` master-detail tab. Modeled on
//! `explain.rs` (background harness call with cancellation/timeout) and
//! `review.rs` (target picker). Disk and Git work always run on background
//! workers; rendering and typing stay disk-free.
use super::*;
use crate::log_redaction::redact_transcript_text;
use crate::ui_preview_store::{UiPreviewRecord, UiPreviewSourceSpec, UiPreviewUsageSummary};
use crate::ui_preview_types::{UiChangesPreviewResult, validate_ui_changes_preview_result};
use time::OffsetDateTime;

mod picker;
mod view;

pub(super) use picker::{UiPreviewPicker, UiPreviewPickerRow};
#[cfg(test)]
pub(super) use view::{ui_preview_model_candidates, ui_preview_right_candidates};

pub(super) const PREVIEW_TIMEOUT: Duration =
    Duration::from_secs(crate::ui_preview_store::UI_PREVIEW_TIMEOUT_SECS);

pub(super) fn format_timeout_label(secs: u64) -> String {
    if secs >= 3600 && secs.is_multiple_of(3600) {
        let hours = secs / 3600;
        if hours == 1 {
            "1 hour".to_owned()
        } else {
            format!("{hours} hours")
        }
    } else if secs >= 60 && secs.is_multiple_of(60) {
        let minutes = secs / 60;
        if minutes == 1 {
            "1 minute".to_owned()
        } else {
            format!("{minutes} minutes")
        }
    } else if secs == 1 {
        "1 second".to_owned()
    } else {
        format!("{secs} seconds")
    }
}
const PROGRESS_THROTTLE: Duration = Duration::from_millis(250);

pub(super) enum UiPreviewRunOutcome {
    Completed(Box<UiPreviewRecord>),
    Failed(String),
    TimedOut,
    Cancelled,
}

#[allow(dead_code)]
pub(super) struct UiPreviewJobHandle {
    pub(super) token: CancellationToken,
    pub(super) preview_id: Uuid,
    pub(super) tab_id: u64,
    pub(super) started_at: Instant,
    pub(super) source: UiPreviewSourceSpec,
}

impl Drop for UiPreviewJobHandle {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

type UiPreviewRequestParts = (
    HarnessRequest,
    HarnessKind,
    Option<String>,
    Option<String>,
    String,
);

struct UiPreviewRequestDirs<'a> {
    before_dir: &'a Utf8PathBuf,
    after_dir: &'a Utf8PathBuf,
    output_dir: &'a Utf8PathBuf,
    workspace_root: &'a Utf8PathBuf,
    target_label: &'a str,
    changed_files: &'a [String],
    diff_text: &'a str,
}

fn redacted_error(error: &anyhow::Error) -> String {
    let text = redact_transcript_text(&format!("{error:#}"));
    text.chars().take(600).collect()
}

fn send_progress(
    tx: &mpsc::UnboundedSender<TuiMessage>,
    preview_id: Uuid,
    detail: impl Into<String>,
) {
    let _ = tx.send(TuiMessage::UiPreviewProgress {
        preview_id,
        detail: detail.into(),
    });
}

fn event_detail(event: &crate::harness_adapters::HarnessStreamEvent) -> Option<String> {
    use crate::agent_progress::{Status, Update};
    use crate::harness_adapters::HarnessStreamEvent;
    match event {
        HarnessStreamEvent::Progress { update, .. } => match update {
            Update::ProviderNotice(Some(text)) if !text.trim().is_empty() => {
                Some(text.trim().chars().take(180).collect())
            }
            Update::Checklist(entries) => entries
                .iter()
                .find(|entry| entry.status == Status::Active)
                .or_else(|| entries.last())
                .map(|entry| entry.text.trim().chars().take(180).collect()),
            Update::Agents(agents) => agents.last().map(|agent| {
                let text = agent.task.as_deref().unwrap_or(agent.name.as_str()).trim();
                text.chars().take(180).collect()
            }),
            Update::AgentsGroup {
                launch_title: Some(title),
                ..
            } if !title.trim().is_empty() => Some(title.trim().chars().take(180).collect()),
            _ => None,
        },
        HarnessStreamEvent::Stdout { chunk, .. } | HarnessStreamEvent::Stderr { chunk, .. } => {
            let line = chunk.lines().find(|line| !line.trim().is_empty())?;
            Some(line.trim().chars().take(180).collect())
        }
        HarnessStreamEvent::SemanticTranscript {
            event: crate::artifacts::TranscriptEvent::ToolCall { method, .. },
            ..
        } => Some(method.clone()),
        _ => None,
    }
}

impl TuiApp {
    pub(super) fn launch_ui_preview(
        &mut self,
        source: UiPreviewSourceSpec,
        destination: Option<Box<ImplementReturn>>,
        force_rerun: bool,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        if !force_rerun {
            let existing_tab_id = self
                .ui_preview_jobs
                .values()
                .find(|job| job.source.canonical() == source.canonical())
                .map(|job| job.tab_id)
                .or_else(|| {
                    self.tabs.iter().find_map(|tab| {
                        let MainTabKind::UiPreview(preview) = &tab.kind else {
                            return None;
                        };
                        (matches!(preview.status, UiPreviewTabStatus::Ready(_))
                            && preview.source.canonical() == source.canonical())
                        .then_some(tab.id)
                    })
                });
            if let Some(tab_id) = existing_tab_id {
                if let Some(dest) = destination
                    && let Some(index) = self.tab_index_by_id(tab_id)
                    && let MainTabKind::UiPreview(preview) = &mut self.tabs[index].kind
                {
                    preview.destination = Some(dest);
                }
                self.activate_tab_by_id(tab_id);
                self.focus_pane = FocusPane::Main;
                return true;
            }
        }
        if !self.ensure_workspace_owner("preview UI changes") {
            return false;
        }
        let preview_id = Uuid::new_v4();
        let profile =
            UiPreviewRunProfile::from_profile(&self.effective_role_profile(HarnessRole::UiPreview));
        let tab = UiPreviewTab::new(preview_id, source.clone(), destination, profile);
        let tab_id = self.push_tab(MainTabKind::UiPreview(Box::new(tab)));
        self.focus_pane = FocusPane::Main;
        self.spawn_ui_preview_job(preview_id, tab_id, source, force_rerun, tx);
        true
    }

    pub(super) fn spawn_ui_preview_job(
        &mut self,
        preview_id: Uuid,
        tab_id: u64,
        source: UiPreviewSourceSpec,
        force_rerun: bool,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        let token = CancellationToken::new();
        self.ui_preview_jobs.insert(
            preview_id,
            UiPreviewJobHandle {
                token: token.clone(),
                preview_id,
                tab_id,
                started_at: Instant::now(),
                source: source.clone(),
            },
        );
        let mut keep_ids: BTreeSet<Uuid> = self
            .tabs
            .iter()
            .filter_map(|tab| match &tab.kind {
                MainTabKind::UiPreview(preview) => Some(preview.preview_id),
                _ => None,
            })
            .collect();
        keep_ids.insert(preview_id);
        let base = self.state_dir.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            let outcome = run_ui_preview_with_adapters(
                HarnessAdapterMap::real(),
                PREVIEW_TIMEOUT,
                base,
                preview_id,
                source,
                force_rerun,
                keep_ids,
                token,
                tx.clone(),
            )
            .await;
            let _ = tx.send(TuiMessage::UiPreviewFinished {
                preview_id,
                outcome,
            });
        });
    }

    pub(super) fn cancel_ui_preview(&mut self, preview_id: Uuid) {
        if let Some(job) = self.ui_preview_jobs.remove(&preview_id) {
            job.token.cancel();
        }
    }

    pub(super) fn cancel_ui_preview_for_tab(&mut self, tab_id: u64) {
        let preview_id = self.tabs.iter().find_map(|tab| {
            if tab.id != tab_id {
                return None;
            }
            match &tab.kind {
                MainTabKind::UiPreview(preview) => Some(preview.preview_id),
                _ => None,
            }
        });
        if let Some(preview_id) = preview_id {
            self.cancel_ui_preview(preview_id);
        }
    }

    pub(super) fn ui_preview_tab_mut(&mut self, preview_id: Uuid) -> Option<&mut UiPreviewTab> {
        self.tabs.iter_mut().find_map(|tab| match &mut tab.kind {
            MainTabKind::UiPreview(preview) if preview.preview_id == preview_id => {
                Some(&mut **preview)
            }
            _ => None,
        })
    }

    pub(super) fn ui_preview_progress(&mut self, preview_id: Uuid, detail: String) {
        if let Some(tab) = self.ui_preview_tab_mut(preview_id)
            && let UiPreviewTabStatus::Loading { progress, .. } = &mut tab.status
        {
            *progress = redact_transcript_text(&detail);
        }
    }

    pub(super) fn ui_preview_finished(&mut self, preview_id: Uuid, outcome: UiPreviewRunOutcome) {
        self.ui_preview_jobs.remove(&preview_id);
        let Some(tab) = self.ui_preview_tab_mut(preview_id) else {
            return;
        };
        let (profile, elapsed_ms) = match &tab.status {
            UiPreviewTabStatus::Loading {
                started_at,
                profile,
                ..
            } => (
                Some(profile.clone()),
                Some(u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX)),
            ),
            _ => (None, None),
        };
        match outcome {
            UiPreviewRunOutcome::Completed(record) => {
                tab.preview_id = record.id;
                tab.selected_change = 0;
                tab.selected_source = 0;
                tab.detail_scroll = 0;
                tab.status = UiPreviewTabStatus::Ready(std::sync::Arc::new(*record));
            }
            UiPreviewRunOutcome::Failed(message) => {
                tab.status = UiPreviewTabStatus::Failed {
                    message: redact_transcript_text(&message),
                    profile,
                    elapsed_ms,
                };
            }
            UiPreviewRunOutcome::TimedOut => {
                tab.status = UiPreviewTabStatus::Failed {
                    message: format!(
                        "UI preview timed out after {}. Try a narrower target or the Custom instructions picker choice.",
                        format_timeout_label(crate::ui_preview_store::UI_PREVIEW_TIMEOUT_SECS),
                    ),
                    profile,
                    elapsed_ms,
                };
            }
            UiPreviewRunOutcome::Cancelled => {
                tab.status = UiPreviewTabStatus::Cancelled {
                    profile,
                    elapsed_ms,
                };
            }
        }
    }

    pub(super) fn ui_preview_loaded(
        &mut self,
        tab_id: u64,
        preview_id: Uuid,
        result: Result<Box<UiPreviewRecord>, String>,
    ) {
        let Some(tab) = self.tab_mut_by_id(tab_id) else {
            return;
        };
        let MainTabKind::UiPreview(preview) = &mut tab.kind else {
            return;
        };
        if preview.preview_id != preview_id {
            return;
        }
        match result {
            Ok(record) => {
                preview.source = record.source.clone();
                preview.selected_change = preview
                    .selected_change
                    .min(record.changes.len().saturating_sub(1));
                preview.status = UiPreviewTabStatus::Ready(std::sync::Arc::new(*record));
            }
            Err(message) => {
                preview.status = UiPreviewTabStatus::Failed {
                    message: redact_transcript_text(&message),
                    profile: None,
                    elapsed_ms: None,
                };
            }
        }
    }

    /// Startup: prune stale crashed workspaces (owning TUI only) and load
    /// restored `Ready` preview tabs asynchronously off the UI thread.
    pub(super) fn start_restored_ui_previews(&self, tx: &mpsc::UnboundedSender<TuiMessage>) {
        let owns_workspace = self.owns_workspace();
        let active_ids: BTreeSet<Uuid> = self.ui_preview_jobs.keys().copied().collect();
        let jobs: Vec<(u64, Uuid)> = self
            .tabs
            .iter()
            .filter_map(|tab| match &tab.kind {
                MainTabKind::UiPreview(preview)
                    if matches!(preview.status, UiPreviewTabStatus::Restoring) =>
                {
                    Some((tab.id, preview.preview_id))
                }
                _ => None,
            })
            .collect();
        if !owns_workspace && jobs.is_empty() {
            return;
        }
        let base = self.state_dir.clone();
        let tx = tx.clone();
        thread::spawn(move || {
            if owns_workspace {
                let _ = crate::ui_preview_store::cleanup_stale_workspaces(&base, &active_ids);
            }
            for (tab_id, preview_id) in jobs {
                let result = crate::ui_preview_store::load_preview(&base, preview_id)
                    .map(Box::new)
                    .map_err(|error| format!("Saved UI preview is unavailable: {error:#}"));
                let _ = tx.send(TuiMessage::UiPreviewLoaded {
                    tab_id,
                    preview_id,
                    result,
                });
            }
        });
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run_ui_preview_with_adapters(
    adapters: HarnessAdapterMap,
    timeout: Duration,
    base: Utf8PathBuf,
    preview_id: Uuid,
    source: UiPreviewSourceSpec,
    force_rerun: bool,
    keep_ids: BTreeSet<Uuid>,
    token: CancellationToken,
    tx: mpsc::UnboundedSender<TuiMessage>,
) -> UiPreviewRunOutcome {
    let started = Instant::now();
    // Phase 1: resolve cache key (and fill merge-base) without creating worktrees.
    let phase_tx = tx.clone();
    let phase_source = source.clone();
    let phase_base = base.clone();
    let prepared_phase = tokio::task::spawn_blocking(
        move || -> Result<(Option<UiPreviewRecord>, String, UiPreviewSourceSpec), String> {
            let config =
                load_validated_forgra_config(&phase_base).map_err(|e| redacted_error(&e))?;
            let (catalog, _) = crate::harness_catalog::load_tui_model_catalog(&phase_base);
            let profile = effective_profile_for_role(&config, &catalog, HarnessRole::UiPreview);
            let role_fingerprint = format!(
                "{}|{:?}|{:?}",
                profile.harness.harness_id(),
                profile.model,
                profile.effort
            );
            let prompt_catalog =
                PromptCatalog::load_from_owner(&phase_base).map_err(|e| redacted_error(&e))?;
            let prompt_hash = prompt_catalog
                .entry("tui.ui_preview")
                .map(|entry| prompt_content_hash(&entry.effective_template))
                .unwrap_or_default();
            let mut resolved_source = phase_source.clone();
            if let UiPreviewSourceSpec::BaseBranch {
                repo_root,
                ref_name,
                merge_base,
            } = &mut resolved_source
                && merge_base.trim().is_empty()
            {
                let root = crate::ui_preview_store::repo_root_of(repo_root)
                    .map_err(|e| redacted_error(&e))?;
                let tip = git_text_checked(&root, &["show-ref", "--verify", "--hash", ref_name])
                    .map_err(|e| redacted_error(&e))?;
                *merge_base = git_text_checked(&root, &["merge-base", "HEAD", &tip])
                    .map_err(|e| redacted_error(&e))?;
            }
            let digest = crate::ui_preview_store::source_digest(&phase_base, &resolved_source)
                .map_err(|e| redacted_error(&e))?;
            let cache_key = crate::ui_preview_store::compute_cache_key(
                &resolved_source.canonical(),
                &digest.digest,
                &prompt_hash,
                &role_fingerprint,
            );
            let cached = crate::ui_preview_store::find_cached_preview(&phase_base, &cache_key);
            Ok((cached, cache_key, resolved_source))
        },
    )
    .await;
    let (cache_key, source) = match prepared_phase {
        Ok(Ok((Some(cached), _, _))) if !force_rerun => {
            return UiPreviewRunOutcome::Completed(Box::new(cached));
        }
        Ok(Ok((_, cache_key, source))) => (cache_key, source),
        Ok(Err(message)) => return UiPreviewRunOutcome::Failed(message),
        Err(join_error) => {
            return UiPreviewRunOutcome::Failed(redacted_error(&anyhow::anyhow!("{join_error}")));
        }
    };
    if token.is_cancelled() {
        return UiPreviewRunOutcome::Cancelled;
    }
    send_progress(&phase_tx, preview_id, "Preparing isolated worktrees…");

    // Phase 2: prepare worktrees and build the harness request.
    let work_base = base.clone();
    let work_source = source.clone();
    let prepared = match tokio::task::spawn_blocking(move || {
        crate::ui_preview_store::prepare_preview_workspace(&work_base, preview_id, &work_source)
    })
    .await
    {
        Ok(Ok(prepared)) => prepared,
        Ok(Err(error)) => return UiPreviewRunOutcome::Failed(redacted_error(&error)),
        Err(join_error) => {
            return UiPreviewRunOutcome::Failed(redacted_error(&anyhow::anyhow!("{join_error}")));
        }
    };

    send_progress(&phase_tx, preview_id, "Running UI preview…");
    let request_prepared = {
        let base = base.clone();
        let before_dir = prepared.before_dir.clone();
        let after_dir = prepared.after_dir.clone();
        let output_dir = prepared.output_dir.clone();
        let workspace_root = prepared.workspace_root.clone();
        let target_label_owned = prepared.target_label.clone();
        let changed_files_owned = prepared.changed_files.clone();
        let diff_text_owned = prepared.diff_text.clone();
        let source_owned = source.clone();
        let token_owned = token.clone();
        tokio::task::spawn_blocking(move || -> Result<UiPreviewRequestParts> {
            let dirs = UiPreviewRequestDirs {
                before_dir: &before_dir,
                after_dir: &after_dir,
                output_dir: &output_dir,
                workspace_root: &workspace_root,
                target_label: &target_label_owned,
                changed_files: &changed_files_owned,
                diff_text: &diff_text_owned,
            };
            build_ui_preview_request(&base, &source_owned, &dirs, token_owned, timeout)
        })
        .await
    };
    let (mut request, harness, requested_model, requested_effort, target_label) =
        match request_prepared {
            Ok(Ok(parts)) => parts,
            Ok(Err(error)) => {
                prepared.cleanup();
                return UiPreviewRunOutcome::Failed(redacted_error(&error));
            }
            Err(join_error) => {
                prepared.cleanup();
                return UiPreviewRunOutcome::Failed(redacted_error(&anyhow::anyhow!(
                    "{join_error}"
                )));
            }
        };
    let schema = request.output_schema.clone();
    let (sender, mut events) = mpsc::unbounded_channel();
    request.execution.output.event_sender = Some(sender);
    let execute = adapters.execute(request);
    tokio::pin!(execute);
    // Pin the timeout deadline outside the loop so streaming progress events
    // never reset the bounded timeout.
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    let mut last_progress = Instant::now() - PROGRESS_THROTTLE;
    let mut events_open = true;
    enum End {
        Done(Box<Result<crate::harness_adapters::HarnessResponse, anyhow::Error>>),
        TimedOut,
        Cancelled,
    }
    let end = loop {
        tokio::select! {
            biased;
            _ = token.cancelled() => break End::Cancelled,
            _ = &mut deadline => break End::TimedOut,
            response = &mut execute => break End::Done(Box::new(response)),
            maybe_event = events.recv(), if events_open => match maybe_event {
                Some(event) => {
                    if let Some(detail) = event_detail(&event)
                        && last_progress.elapsed() >= PROGRESS_THROTTLE
                    {
                        last_progress = Instant::now();
                        send_progress(&tx, preview_id, detail);
                    }
                }
                None => events_open = false,
            }
        }
    };
    let response = match end {
        End::Cancelled => {
            token.cancel();
            let _ = tokio::time::timeout(Duration::from_secs(5), &mut execute).await;
            prepared.cleanup();
            return UiPreviewRunOutcome::Cancelled;
        }
        End::TimedOut => {
            token.cancel();
            let _ = tokio::time::timeout(Duration::from_secs(5), &mut execute).await;
            prepared.cleanup();
            return UiPreviewRunOutcome::TimedOut;
        }
        End::Done(boxed) => match *boxed {
            Err(error) => {
                prepared.cleanup();
                if token.is_cancelled() {
                    return UiPreviewRunOutcome::Cancelled;
                }
                return UiPreviewRunOutcome::Failed(redacted_error(&error));
            }
            Ok(response) => response,
        },
    };
    if token.is_cancelled() {
        prepared.cleanup();
        return UiPreviewRunOutcome::Cancelled;
    }
    if response.user_question.is_some() {
        prepared.cleanup();
        return UiPreviewRunOutcome::Failed(
            "UI preview run asked an interactive question; it was not answered.".into(),
        );
    }
    let parsed: UiChangesPreviewResult = match crate::structured_output::validate_direct_response(
        &response,
        &schema,
        &|output: &UiChangesPreviewResult| validate_ui_changes_preview_result(output),
    ) {
        Ok(parsed) => parsed,
        Err(error) => {
            prepared.cleanup();
            return UiPreviewRunOutcome::Failed(redacted_error(&error));
        }
    };
    let usage = response.usage;
    let request_usage = response.request_usage.clone();
    let actual = response.actual_invocation.clone();
    let cost_usd = {
        let snapshot = crate::artifacts::ExplanationUsage {
            request_id: preview_id,
            evidence: None,
            origin_index: 0,
            started_at: OffsetDateTime::now_utc(),
            updated_at: OffsetDateTime::now_utc(),
            harness,
            provider: actual.as_ref().and_then(|a| a.provider.clone()),
            model_requested: actual.as_ref().is_none_or(|a| a.model.is_none()),
            model: actual
                .as_ref()
                .and_then(|a| a.model.clone())
                .or_else(|| requested_model.clone()),
            service_tier: actual.as_ref().and_then(|a| a.service_tier.clone()),
            usage,
            request_usage,
        };
        task_cost::explanation_cost(&snapshot, task_cost::PricingPeriod::current())
            .and_then(|cost| cost.amount())
    };
    let usage_summary = UiPreviewUsageSummary {
        harness,
        requested_model,
        confirmed_model: actual.as_ref().and_then(|a| a.model.clone()),
        requested_effort,
        confirmed_effort: actual.as_ref().and_then(|a| a.effort.clone()),
        input_tokens: (usage.tokens_read > 0).then_some(usage.tokens_read),
        output_tokens: (usage.tokens_written > 0).then_some(usage.tokens_written),
        cached_input_tokens: (usage.tokens_cached > 0).then_some(usage.tokens_cached),
        cost_usd,
        elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    };
    send_progress(&tx, preview_id, "Saving preview images…");
    // Phase 4: ingest images, persist, prune, and always clean up worktrees.
    let saved = tokio::task::spawn_blocking(move || -> Result<UiPreviewRecord, String> {
        let changes = crate::ui_preview_store::ingest_images(
            &base,
            preview_id,
            &prepared.output_dir,
            &parsed,
        );
        let record = UiPreviewRecord {
            version: 1,
            id: preview_id,
            created_at: OffsetDateTime::now_utc(),
            cache_key,
            source,
            title: crate::tui::tabs::UI_PREVIEW_TAB_TITLE.into(),
            target_label,
            changed_files: prepared.changed_files.clone(),
            summary: parsed.summary,
            changes,
            usage: usage_summary,
            warnings: Vec::new(),
        };
        let save_result =
            crate::ui_preview_store::save_preview(&base, &record).map_err(|e| redacted_error(&e));
        if save_result.is_ok() {
            let _ = crate::ui_preview_store::prune_old_previews(
                &base,
                &keep_ids,
                crate::ui_preview_store::UI_PREVIEW_MAX_RETAINED,
            );
        }
        prepared.cleanup();
        save_result.map(|()| record)
    })
    .await;
    match saved {
        Ok(Ok(record)) => UiPreviewRunOutcome::Completed(Box::new(record)),
        Ok(Err(message)) => UiPreviewRunOutcome::Failed(message),
        Err(join_error) => {
            UiPreviewRunOutcome::Failed(redacted_error(&anyhow::anyhow!("{join_error}")))
        }
    }
}

fn git_text_checked(dir: &Utf8Path, args: &[&str]) -> Result<String> {
    let output = crate::git::run_git_raw_with_env_at(
        dir,
        args,
        [("GIT_OPTIONAL_LOCKS", "0"), ("GIT_NO_LAZY_FETCH", "1")],
    )?;
    if !output.success {
        bail!(
            "Git unavailable for UI preview targets. {}",
            output.stderr.trim()
        );
    }
    Ok(output.stdout.trim_end().to_owned())
}

fn build_ui_preview_request(
    base: &Utf8Path,
    source: &UiPreviewSourceSpec,
    dirs: &UiPreviewRequestDirs<'_>,
    token: CancellationToken,
    timeout: Duration,
) -> Result<UiPreviewRequestParts> {
    let prompt_catalog = PromptCatalog::load_from_owner(base)?;
    let custom = match source {
        UiPreviewSourceSpec::CurrentChanges {
            custom_instructions,
            ..
        } => custom_instructions.clone().unwrap_or_default(),
        _ => String::new(),
    };
    let preview_target = format!(
        "{} ({})",
        dirs.target_label,
        match source {
            UiPreviewSourceSpec::CurrentChanges { .. } => "current changes",
            UiPreviewSourceSpec::BaseBranch { .. } => "base branch comparison",
            UiPreviewSourceSpec::Commit { .. } => "single commit",
            UiPreviewSourceSpec::TaskStep { .. } => "task step worktree",
        }
    );
    let values = crate::prompt_catalog::PromptValues::new()
        .with("before_dir", dirs.before_dir.as_str())
        .with("after_dir", dirs.after_dir.as_str())
        .with("output_dir", dirs.output_dir.as_str())
        .with("preview_target", preview_target)
        .with("changed_files", dirs.changed_files.join("\n"))
        .with("diff", dirs.diff_text.to_owned())
        .with("custom_instructions", custom);
    let prompt = prompt_catalog.render("tui.ui_preview", None, &values)?;
    let config = load_validated_forgra_config(base)?;
    let (catalog, _) = crate::harness_catalog::load_tui_model_catalog(base);
    let profile = effective_profile_for_role(&config, &catalog, HarnessRole::UiPreview);
    let harness = profile.harness;
    let requested_model = profile.model.clone();
    let requested_effort = profile.effort.clone();
    let options = profile.harness_options();
    let env = crate::project_environment::resolve_project_environment(
        dirs.after_dir,
        &config.project_environment,
    )
    .environment;
    crate::harness_adapters::approval::verify_workspace(dirs.workspace_root, dirs.after_dir)?;
    let owner = if harness == HarnessKind::Codex {
        Some(
            crate::codex_process_pool::CodexProcessPool::new()
                .acquire_owner_with_environment(dirs.after_dir, env.clone())?,
        )
    } else {
        None
    };
    let mut workspace =
        HarnessExecutionWorkspace::new(owner, Some(dirs.workspace_root.clone()), env);
    workspace.catalog_root = Some(base.to_owned());
    workspace.verified_implementation = true;
    workspace.extra_writable_roots = vec![dirs.output_dir.clone(), dirs.before_dir.clone()];
    let execution = HarnessExecution::new(
        HarnessExecutionControl::new(token, 1),
        HarnessExecutionOutput::default(),
        workspace,
    );
    let schema = crate::structured_output::normalize_schema(serde_json::to_value(
        schemars::schema_for!(UiChangesPreviewResult),
    )?)?;
    Ok((
        HarnessRequest {
            harness,
            harness_role: Some(HarnessRole::UiPreview),
            step_id: "tui_ui_preview".into(),
            skill: None,
            skill_source: None,
            prompt,
            image_attachments: Vec::new(),
            cwd: dirs.after_dir.clone(),
            output_schema: schema,
            output_format: StepArtifactFormat::Json,
            timeout,
            mode: StepMode::Mutating,
            permission: PermissionPosture::WorkspaceWrite,
            options,
            execution,
        },
        harness,
        requested_model,
        requested_effort,
        dirs.target_label.to_owned(),
    ))
}
