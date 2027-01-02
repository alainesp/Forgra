//! TUI controller, in-memory session cache, cancellation guards, and startup
//! stale-workspace maintenance for Plan Visual Summaries. All disk and harness
//! operations execute off the UI thread; rendering stays strictly disk-free.
use super::*;
use crate::log_redaction::redact_transcript_text;
use crate::plan_visual_runner::{
    PlanVisualExecutionResult, PlanVisualProgressCallback, PlanVisualRunConfig,
    run_plan_visual_headless,
};
use crate::plan_visual_store::{PLAN_VISUAL_TIMEOUT_SECS, PlanVisualRecord};

pub(in crate::tui) const PLAN_VISUAL_TIMEOUT: Duration =
    Duration::from_secs(PLAN_VISUAL_TIMEOUT_SECS);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(in crate::tui) struct PlanVisualKey {
    pub(in crate::tui) task_id: Uuid,
    pub(in crate::tui) step_id: String,
    pub(in crate::tui) execution: Option<u32>,
    pub(in crate::tui) plan_digest: String,
}

#[derive(Debug)]
pub(in crate::tui) struct PlanVisualJobToken {
    token: CancellationToken,
}

impl PlanVisualJobToken {
    fn new(token: CancellationToken) -> Self {
        Self { token }
    }

    pub(in crate::tui) fn cancel(&self) {
        self.token.cancel();
    }
}

impl Drop for PlanVisualJobToken {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

#[derive(Debug)]
pub(in crate::tui) enum PlanVisualState {
    Loading {
        visual_id: Uuid,
        started_at: Instant,
        #[allow(dead_code)]
        progress: String,
        profile: UiPreviewRunProfile,
        token: PlanVisualJobToken,
    },
    Ready(Arc<PlanVisualRecord>),
    Failed {
        message: String,
        profile: Option<UiPreviewRunProfile>,
        elapsed_ms: Option<u64>,
    },
    TimedOut {
        profile: Option<UiPreviewRunProfile>,
        elapsed_ms: Option<u64>,
    },
    Cancelled {
        profile: Option<UiPreviewRunProfile>,
        elapsed_ms: Option<u64>,
    },
}

impl PlanVisualState {
    pub(in crate::tui) fn is_loading(&self) -> bool {
        matches!(self, Self::Loading { .. })
    }

    pub(in crate::tui) fn visual_id(&self) -> Option<Uuid> {
        match self {
            Self::Loading { visual_id, .. } => Some(*visual_id),
            Self::Ready(record) => Some(record.id),
            Self::Failed { .. } | Self::TimedOut { .. } | Self::Cancelled { .. } => None,
        }
    }
}

pub(in crate::tui) enum PlanVisualRunOutcome {
    Completed(Box<PlanVisualRecord>),
    CacheMissReadOnly,
    Failed(String),
    TimedOut,
    Cancelled,
}

pub(in crate::tui) struct ActivePlanVisualContext {
    pub(in crate::tui) key: PlanVisualKey,
    pub(in crate::tui) plan_markdown: String,
    pub(in crate::tui) config_base: Option<Utf8PathBuf>,
}

pub(in crate::tui) fn plan_visual_key_for_question(
    question: &UserQuestionDialog,
) -> Option<PlanVisualKey> {
    let UserQuestionPresentation::PlanApproval { plan_step } = &question.presentation else {
        return None;
    };
    let Some(CheckpointBody::Plan {
        execution,
        document: Some(doc),
    }) = question.checkpoint_body.as_ref()
    else {
        return None;
    };
    Some(PlanVisualKey {
        task_id: question.task_id,
        step_id: plan_step.clone(),
        execution: *execution,
        plan_digest: doc.markdown_digest.clone(),
    })
}

pub(in crate::tui) fn plan_visual_key_for_completion(
    dialog: &CompletionResultDialog,
) -> Option<PlanVisualKey> {
    let CompletionResult::Plan(doc) = &dialog.result else {
        return None;
    };
    Some(PlanVisualKey {
        task_id: dialog.task_id,
        step_id: dialog.step_id.clone(),
        execution: dialog.execution,
        plan_digest: doc.markdown_digest.clone(),
    })
}

impl TuiApp {
    fn active_plan_visual_context(&self, preview: bool) -> Option<ActivePlanVisualContext> {
        let (key, plan_markdown) = if preview {
            let dialog = self.pending_completion_result_dialog()?;
            let key = plan_visual_key_for_completion(dialog)?;
            let CompletionResult::Plan(doc) = &dialog.result else {
                return None;
            };
            (key, doc.markdown_text().to_owned())
        } else {
            let question = self.pending_user_question_dialog()?;
            let key = plan_visual_key_for_question(&question)?;
            let doc = question.plan()?;
            (key, doc.markdown_text().to_owned())
        };
        let config_base = self
            .recent_task(key.task_id)
            .map(|run| run.metadata.target.clone());
        Some(ActivePlanVisualContext {
            key,
            plan_markdown,
            config_base,
        })
    }

    pub(in crate::tui) fn active_plan_visual_key(&self, preview: bool) -> Option<PlanVisualKey> {
        if preview {
            plan_visual_key_for_completion(self.pending_completion_result_dialog()?)
        } else {
            plan_visual_key_for_question(&self.pending_user_question_dialog()?)
        }
    }

    pub(in crate::tui) fn toggle_plan_visual_button(&mut self, preview: bool) {
        let Some(key) = self.active_plan_visual_key(preview) else {
            return;
        };
        let Some(state) = self.plan_visuals.get(&key) else {
            self.trigger_plan_visual_summary(preview, false);
            return;
        };
        let is_ready = matches!(state, PlanVisualState::Ready(_));
        if let Some(reading) = self.plan_reading_mut(preview) {
            if reading.visual_expanded {
                reading.close_visual_summary();
            } else if is_ready {
                reading.open_visual_summary_focused();
            } else {
                reading.open_visual_summary();
            }
            self.clear_dialog_body_selection();
        }
    }

    pub(in crate::tui) fn trigger_plan_visual_summary(&mut self, preview: bool, force_rerun: bool) {
        let Some(ctx) = self.active_plan_visual_context(preview) else {
            return;
        };
        if force_rerun && !self.ensure_workspace_owner("re-run visual plan summary") {
            return;
        }
        if !force_rerun {
            match self.plan_visuals.get(&ctx.key) {
                Some(PlanVisualState::Ready(_)) => {
                    if let Some(reading) = self.plan_reading_mut(preview) {
                        reading.open_visual_summary_focused();
                    }
                    self.clear_dialog_body_selection();
                    return;
                }
                Some(PlanVisualState::Loading { .. }) => {
                    if let Some(reading) = self.plan_reading_mut(preview) {
                        reading.open_visual_summary();
                    }
                    self.clear_dialog_body_selection();
                    return;
                }
                _ => {}
            }
        }
        let Some(tx) = self.runtime_tx.clone() else {
            return;
        };
        if let Some(reading) = self.plan_reading_mut(preview) {
            reading.open_visual_summary();
            if force_rerun {
                reading.reset_visual_reading();
            }
        }
        self.clear_dialog_body_selection();

        let visual_id = Uuid::new_v4();
        let profile =
            UiPreviewRunProfile::from_profile(&self.effective_role_profile(HarnessRole::UiPreview));
        let token = CancellationToken::new();
        let mut keep_ids: BTreeSet<Uuid> = self
            .plan_visuals
            .values()
            .filter_map(PlanVisualState::visual_id)
            .collect();
        keep_ids.insert(visual_id);

        self.plan_visuals.insert(
            ctx.key.clone(),
            PlanVisualState::Loading {
                visual_id,
                started_at: Instant::now(),
                progress: String::new(),
                profile,
                token: PlanVisualJobToken::new(token.clone()),
            },
        );

        let base = self.state_dir.clone();
        let allow_generate = self.owns_workspace();
        #[cfg(test)]
        let adapters = self
            .plan_visual_adapters
            .clone()
            .unwrap_or_else(HarnessAdapterMap::real);
        #[cfg(not(test))]
        let adapters = HarnessAdapterMap::real();
        #[cfg(test)]
        let timeout = self.plan_visual_timeout.unwrap_or(PLAN_VISUAL_TIMEOUT);
        #[cfg(not(test))]
        let timeout = PLAN_VISUAL_TIMEOUT;

        let key_for_task = ctx.key;
        let plan_markdown = ctx.plan_markdown;
        let config_base = ctx.config_base;
        tokio::spawn(async move {
            let outcome = run_plan_visual_with_adapters(
                adapters,
                timeout,
                base,
                config_base,
                key_for_task.clone(),
                visual_id,
                plan_markdown,
                force_rerun,
                allow_generate,
                keep_ids,
                token,
                tx.clone(),
            )
            .await;
            let _ = tx.send(TuiMessage::PlanVisualFinished {
                key: key_for_task,
                visual_id,
                outcome,
            });
        });
    }

    pub(in crate::tui) fn cancel_plan_visual_for_active(&mut self, preview: bool) {
        let Some(key) = self.active_plan_visual_key(preview) else {
            return;
        };
        self.cancel_plan_visual(&key);
    }

    pub(in crate::tui) fn cancel_plan_visual(&mut self, key: &PlanVisualKey) {
        let Some(existing) = self.plan_visuals.get(key) else {
            return;
        };
        let PlanVisualState::Loading {
            started_at,
            profile,
            token,
            ..
        } = existing
        else {
            return;
        };
        token.cancel();
        let elapsed_ms = Some(u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX));
        let profile = Some(profile.clone());
        self.plan_visuals.insert(
            key.clone(),
            PlanVisualState::Cancelled {
                profile,
                elapsed_ms,
            },
        );
    }

    /// Cancel any in-flight `Loading` job matching the closed dialog (leaving
    /// `Ready` entries in memory for fast reopen within the session).
    pub(in crate::tui) fn cancel_plan_visual_for_dialog_close(
        &mut self,
        task_id: Uuid,
        step_id: &str,
        execution: Option<u32>,
    ) {
        self.plan_visuals.retain(|key, state| {
            let matches = key.task_id == task_id
                && key.step_id == step_id
                && (execution.is_none() || key.execution == execution);
            !(matches && state.is_loading())
        });
    }

    pub(in crate::tui) fn cancel_plan_visual_for_question(
        &mut self,
        question: &UserQuestionDialog,
    ) {
        if let UserQuestionPresentation::PlanApproval { plan_step } = &question.presentation {
            let execution = match question.checkpoint_body.as_ref() {
                Some(CheckpointBody::Plan { execution, .. }) => *execution,
                _ => None,
            };
            self.cancel_plan_visual_for_dialog_close(question.task_id, plan_step, execution);
        }
    }

    /// In-memory maintenance called on render/refresh (zero disk I/O): cancel
    /// any `Loading` visual summary whose Plan dialog is no longer open, and
    /// drop cached entries for tasks that are no longer present in memory.
    pub(in crate::tui) fn prune_stale_plan_visuals(&mut self) {
        if self.plan_visuals.is_empty() {
            return;
        }
        let mut open_keys: std::collections::HashSet<PlanVisualKey> =
            std::collections::HashSet::new();
        if let Some(question) = self.pending_user_question_dialog()
            && let Some(key) = plan_visual_key_for_question(&question)
        {
            open_keys.insert(key);
        }
        for dialog in &self.completion_result_dialogs {
            if let Some(key) = plan_visual_key_for_completion(dialog) {
                open_keys.insert(key);
            }
        }
        self.plan_visuals.retain(|key, state| {
            if state.is_loading() {
                return open_keys.contains(key);
            }
            open_keys.contains(key)
                || self
                    .recent_tasks
                    .iter()
                    .any(|t| t.metadata.id == key.task_id)
                || self
                    .active_tasks
                    .values()
                    .any(|t| t.task_id == Some(key.task_id))
        });
    }

    pub(super) fn plan_visual_progress(
        &mut self,
        key: PlanVisualKey,
        visual_id: Uuid,
        detail: String,
    ) {
        if let Some(PlanVisualState::Loading {
            visual_id: active_id,
            progress,
            ..
        }) = self.plan_visuals.get_mut(&key)
            && *active_id == visual_id
        {
            *progress = redact_transcript_text(&detail);
        }
    }

    pub(super) fn plan_visual_finished(
        &mut self,
        key: PlanVisualKey,
        visual_id: Uuid,
        outcome: PlanVisualRunOutcome,
    ) {
        let (matches_active, profile, elapsed_ms) = match self.plan_visuals.get(&key) {
            Some(PlanVisualState::Loading {
                visual_id: active_id,
                started_at,
                profile,
                ..
            }) if *active_id == visual_id => (
                true,
                Some(profile.clone()),
                Some(u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX)),
            ),
            _ => (false, None, None),
        };
        if !matches_active {
            return;
        }
        match outcome {
            PlanVisualRunOutcome::Completed(record) => {
                self.plan_visuals
                    .insert(key.clone(), PlanVisualState::Ready(Arc::from(*record)));
                self.sync_visual_expand_on_finish(&key, true);
            }
            PlanVisualRunOutcome::CacheMissReadOnly => {
                self.plan_visuals.remove(&key);
                self.collapse_visual_for_key(&key);
                self.status_message =
                    Some("Workspace is read-only; cached visual summary unavailable.".to_owned());
            }
            PlanVisualRunOutcome::Failed(message) => {
                self.plan_visuals.insert(
                    key.clone(),
                    PlanVisualState::Failed {
                        message: redact_transcript_text(&message),
                        profile,
                        elapsed_ms,
                    },
                );
                self.sync_visual_expand_on_finish(&key, false);
            }
            PlanVisualRunOutcome::TimedOut => {
                self.plan_visuals.insert(
                    key.clone(),
                    PlanVisualState::TimedOut {
                        profile,
                        elapsed_ms,
                    },
                );
                self.sync_visual_expand_on_finish(&key, false);
            }
            PlanVisualRunOutcome::Cancelled => {
                self.plan_visuals.insert(
                    key.clone(),
                    PlanVisualState::Cancelled {
                        profile,
                        elapsed_ms,
                    },
                );
            }
        }
    }

    fn sync_visual_expand_on_finish(&mut self, key: &PlanVisualKey, ready: bool) {
        let mut changed = false;
        if self.active_plan_visual_key(false).as_ref() == Some(key)
            && let Some(state) = self.user_question_state.as_mut()
        {
            if ready && self.plan_approval_feedback.is_some() {
                // Keep Plan expanded while the user is composing Reject feedback;
                // leave the ready summary available in its 1-row bar.
                state.plan_reading.close_visual_summary();
                changed = true;
            } else if !state.plan_reading.visual_user_collapsed {
                if ready {
                    state.plan_reading.open_visual_summary_focused();
                } else {
                    state.plan_reading.open_visual_summary();
                }
                changed = true;
            }
        }
        if self.active_plan_visual_key(true).as_ref() == Some(key)
            && let Some(dialog) = self.pending_completion_result_dialog_mut()
            && !dialog.plan_reading.visual_user_collapsed
        {
            if ready {
                dialog.plan_reading.open_visual_summary_focused();
            } else {
                dialog.plan_reading.open_visual_summary();
            }
            changed = true;
        }
        if changed {
            self.clear_dialog_body_selection();
        }
    }

    fn collapse_visual_for_key(&mut self, key: &PlanVisualKey) {
        if self.active_plan_visual_key(false).as_ref() == Some(key)
            && let Some(state) = self.user_question_state.as_mut()
        {
            state.plan_reading.close_visual_summary();
        }
        if self.active_plan_visual_key(true).as_ref() == Some(key)
            && let Some(dialog) = self.pending_completion_result_dialog_mut()
        {
            dialog.plan_reading.close_visual_summary();
        }
    }

    /// Startup sweep (owning TUI only): remove stale `workspace/` directories
    /// left under `.forgra/plan-visuals/` by crashed runs.
    pub(super) fn start_plan_visual_maintenance(&self) {
        if !self.owns_workspace() {
            return;
        }
        let active_ids: BTreeSet<Uuid> = self
            .plan_visuals
            .values()
            .filter_map(PlanVisualState::visual_id)
            .collect();
        let base = self.state_dir.clone();
        thread::spawn(move || {
            let _ = crate::plan_visual_store::cleanup_stale_workspaces(&base, &active_ids);
        });
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run_plan_visual_with_adapters(
    adapters: HarnessAdapterMap,
    timeout: Duration,
    base: Utf8PathBuf,
    config_base: Option<Utf8PathBuf>,
    key: PlanVisualKey,
    visual_id: Uuid,
    plan_markdown: String,
    force_rerun: bool,
    allow_generate: bool,
    keep_ids: BTreeSet<Uuid>,
    token: CancellationToken,
    tx: mpsc::UnboundedSender<TuiMessage>,
) -> PlanVisualRunOutcome {
    let progress_tx = tx.clone();
    let progress_key = key.clone();
    let progress: PlanVisualProgressCallback = Arc::new(move |detail| {
        let _ = progress_tx.send(TuiMessage::PlanVisualProgress {
            key: progress_key.clone(),
            visual_id,
            detail,
        });
    });
    let config = PlanVisualRunConfig {
        base,
        config_base,
        visual_id,
        plan_markdown,
        timeout,
        keep_ids,
        token,
        force_rerun,
        allow_generate,
        progress_callback: Some(progress),
    };
    match run_plan_visual_headless(adapters, config).await {
        PlanVisualExecutionResult::Completed { record, cache_hit } => {
            tracing::debug!(
                visual_id = %record.id,
                cache_hit,
                "Plan visual summary completed"
            );
            PlanVisualRunOutcome::Completed(record)
        }
        PlanVisualExecutionResult::CacheMissReadOnly => PlanVisualRunOutcome::CacheMissReadOnly,
        PlanVisualExecutionResult::Failed { message } => PlanVisualRunOutcome::Failed(message),
        PlanVisualExecutionResult::TimedOut => PlanVisualRunOutcome::TimedOut,
        PlanVisualExecutionResult::Cancelled => PlanVisualRunOutcome::Cancelled,
    }
}
